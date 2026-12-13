//! Firefox and its forks (LibreWolf, Zen, Floorp, Waterfox, Developer Edition).
//! Without a Mozilla-signed XPI only Arch's Firefox takes the extension.
//!
//! Each browser reads one `policies.json`: `/etc/<name>/policies/policies.json` when it exists,
//! otherwise the one in its own `distribution` folder. So Hauler writes the `/etc` file, starting
//! from the browser's own distribution policies when there is no `/etc` file yet (LibreWolf keeps
//! its privacy settings there), and only adds its own entries to an `/etc` file someone else made.
//!
//! How the extension gets in depends on what the browser accepts:
//! - A Mozilla-signed `hauler.xpi` (shipped in `/usr/share/hauler/browser/`): every browser
//!   force-installs it by policy, with its signature checks left on.
//! - Unsigned, Arch's own Firefox: it loads unsigned add-ons from its app folder
//!   (`--with-unsigned-addon-scopes=app`), so the XPI goes in `browser/extensions/` and a policy
//!   locks it on.
//! - Unsigned, the forks: they refuse unsigned add-ons (unless their signature check is turned
//!   off, which the owner chose not to do), so they are skipped and `install` says so.
//!
//! The native helper goes in `/usr/lib/mozilla/native-messaging-hosts`, which every one of them reads.

use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{HOST, Paths, crx, write};

pub const ID: &str = "hauler@asafelobotomy.github.io";
const HOST_DIR: &str = "/usr/lib/mozilla/native-messaging-hosts";

/// Each browser's name under `/etc` (its app name) and the folders it may be installed in.
pub const BROWSERS: [(&str, &[&str]); 6] = [
    ("firefox", &["/usr/lib/firefox"]),
    ("firefox-developer-edition", &["/usr/lib/firefox-developer-edition"]),
    ("librewolf", &["/usr/lib/librewolf", "/opt/librewolf"]),
    ("zen", &["/opt/zen-browser-bin", "/opt/zen-browser", "/opt/zen"]),
    ("floorp", &["/usr/lib/floorp", "/opt/floorp"]),
    ("waterfox", &["/usr/lib/waterfox", "/opt/waterfox"]),
];

/// What `install` did, so `remove` undoes exactly that (`/var/lib/hauler/browser/firefox.json`).
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct State {
    /// Per browser name.
    pub browsers: std::collections::BTreeMap<String, Done>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Done {
    /// The `/etc` policies file is Hauler's own (made from the distribution one).
    pub own_policy: bool,
    /// Where the XPI was put in the browser's app folder (Arch Firefox, unsigned).
    pub app_xpi: Option<PathBuf>,
}

fn state_file(paths: &Paths) -> PathBuf {
    paths.state().join("firefox.json")
}

pub fn load(paths: &Paths) -> State {
    std::fs::read(state_file(paths)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Packs (or copies the signed) XPI and sets up every Firefox-family browser that is installed.
/// Returns a line per browser for the user.
pub fn install(paths: &Paths, real: &dyn Fn(&Path) -> PathBuf) -> anyhow::Result<Vec<String>> {
    let old = load(paths);
    let signed = paths.at("/usr/share/hauler/browser/hauler.xpi");
    // A new name for each version: Firefox installs a forced add-on again when its URL changes.
    let xpi = paths.state().join(format!("hauler-{}.xpi", env!("CARGO_PKG_VERSION")));
    for old in std::fs::read_dir(paths.state())?.filter_map(Result::ok) {
        let name = old.file_name().to_string_lossy().into_owned();
        if name.starts_with("hauler-") && name.ends_with(".xpi") {
            let _ = std::fs::remove_file(old.path());
        }
    }
    if signed.exists() {
        std::fs::copy(&signed, &xpi).with_context(|| format!("can't copy {}", signed.display()))?;
        std::fs::set_permissions(&xpi, std::os::unix::fs::PermissionsExt::from_mode(0o644))?;
    } else {
        write(&xpi, &pack(paths)?)?;
    }
    let xpi_url = format!("file://{}", real(&xpi).display());

    let mut state = State::default();
    let mut lines = Vec::new();
    for (name, homes) in BROWSERS {
        let Some(home) = homes.iter().map(|h| paths.at(h)).find(|h| h.is_dir()) else { continue };
        let before = old.browsers.get(name);
        let arch_firefox = name == "firefox" && is_arch_build(&home);
        let mut done = Done::default();
        let mut add = Map::default();
        if signed.exists() {
            add.force = Some(xpi_url.clone());
        } else if arch_firefox {
            let target = home.join("browser/extensions").join(format!("{ID}.xpi"));
            std::fs::create_dir_all(target.parent().unwrap_or(&home))?;
            std::fs::copy(&xpi, &target)?;
            std::fs::set_permissions(&target, std::os::unix::fs::PermissionsExt::from_mode(0o644))?;
            add.lock = true;
            done.app_xpi = Some(target);
        } else {
            lines.push(format!("{name}: skipped, it only takes a Mozilla-signed extension"));
            continue;
        }
        done.own_policy = write_policy(paths, name, &home, &add, before.is_some_and(|b| b.own_policy))?;
        lines.push(format!("{name}: set up"));
        state.browsers.insert(name.to_owned(), done);
    }
    // A browser set up before but gone now (uninstalled): take Hauler's entries back out.
    for (name, done) in &old.browsers {
        if !state.browsers.contains_key(name) {
            undo(paths, name, done);
        }
    }
    let host_dir = paths.at(HOST_DIR);
    std::fs::create_dir_all(&host_dir)?;
    write(&host_dir.join(format!("{HOST}.json")), &host_manifest())?;
    write(&state_file(paths), &serde_json::to_vec_pretty(&state)?)?;
    Ok(lines)
}

/// Takes Hauler's extension out of every Firefox-family browser it set up.
pub fn remove(paths: &Paths) {
    for (name, done) in &load(paths).browsers {
        undo(paths, name, done);
    }
    let _ = std::fs::remove_file(paths.at(HOST_DIR).join(format!("{HOST}.json")));
}

fn undo(paths: &Paths, name: &str, done: &Done) {
    if let Some(xpi) = &done.app_xpi {
        let _ = std::fs::remove_file(xpi);
    }
    let file = policy_file(paths, name);
    if done.own_policy {
        let _ = std::fs::remove_file(&file);
        let _ = std::fs::remove_dir(file.parent().unwrap_or(&file));
        return;
    }
    let Ok(mut policies) = read_json(&file) else { return };
    strip(&mut policies);
    let _ = serde_json::to_vec_pretty(&policies).map(|b| write(&file, &b));
}

/// The Firefox add-on: the shared extension files with Firefox's own manifest.
pub fn pack(paths: &Paths) -> anyhow::Result<Vec<u8>> {
    let manifest = std::fs::read(paths.source_of("firefox").join("manifest.json"))
        .context("the Firefox manifest is missing (/usr/share/hauler/browser/firefox)")?;
    let mut files: Vec<_> =
        crx::dir_files(&paths.source())?.into_iter().filter(|(n, _)| n != "manifest.json").collect();
    files.insert(0, ("manifest.json".to_owned(), manifest));
    Ok(crx::zip(&files))
}

/// The native messaging host manifest for the Firefox add-on.
fn host_manifest() -> Vec<u8> {
    serde_json::to_vec_pretty(&json!({
        "name": HOST,
        "description": "Hauler, uQ's download manager",
        "path": "/usr/lib/hauler/native-host",
        "type": "stdio",
        "allowed_extensions": [ID],
    }))
    .unwrap_or_default()
}

/// Arch's Firefox package loads unsigned add-ons from its app folder.
fn is_arch_build(home: &Path) -> bool {
    std::fs::read_to_string(home.join("distribution/distribution.ini")).is_ok_and(|s| s.contains("id=archlinux"))
}

fn policy_file(paths: &Paths, name: &str) -> PathBuf {
    paths.at(&format!("/etc/{name}/policies/policies.json"))
}

#[derive(Default)]
struct Map {
    force: Option<String>,
    lock: bool,
}

/// Writes the browser's `/etc` policies with Hauler's entries. Returns whether the file is Hauler's
/// own: made now from the distribution policies, or made by Hauler before (`was_own`).
fn write_policy(paths: &Paths, name: &str, home: &Path, add: &Map, was_own: bool) -> anyhow::Result<bool> {
    let file = policy_file(paths, name);
    let own = was_own || !file.exists();
    let mut policies = if own {
        // Fresh from the browser's own policies each time, so its updates come through.
        read_json(&home.join("distribution/policies.json")).unwrap_or_else(|_| json!({ "policies": {} }))
    } else {
        let mut p = read_json(&file).with_context(|| format!("can't read {}", file.display()))?;
        strip(&mut p);
        p
    };
    let root = policies.as_object_mut().context("policies.json isn't an object")?;
    let p = root.entry("policies").or_insert_with(|| json!({}));
    let p = p.as_object_mut().context("\"policies\" isn't an object")?;
    if let Some(url) = &add.force {
        let settings = p.entry("ExtensionSettings").or_insert_with(|| json!({}));
        if let Some(s) = settings.as_object_mut() {
            s.insert(ID.into(), json!({ "installation_mode": "force_installed", "install_url": url }));
        }
    }
    if add.lock {
        let ext = p.entry("Extensions").or_insert_with(|| json!({}));
        if let Some(e) = ext.as_object_mut() {
            let locked = e.entry("Locked").or_insert_with(|| json!([]));
            if let Some(l) = locked.as_array_mut().filter(|l| !l.contains(&json!(ID))) {
                l.push(json!(ID));
            }
        }
    }
    std::fs::create_dir_all(file.parent().unwrap_or(&file))?;
    write(&file, &serde_json::to_vec_pretty(&policies)?)?;
    Ok(own)
}

/// Takes Hauler's entries out of a policies document.
fn strip(policies: &mut Value) {
    let Some(p) = policies.get_mut("policies").and_then(Value::as_object_mut) else { return };
    if let Some(s) = p.get_mut("ExtensionSettings").and_then(Value::as_object_mut) {
        s.remove(ID);
    }
    if let Some(l) = p.get_mut("Extensions").and_then(|e| e.get_mut("Locked")).and_then(Value::as_array_mut) {
        l.retain(|v| v != ID);
    }
    if p.get("ExtensionSettings").and_then(Value::as_object).is_some_and(|o| o.is_empty()) {
        p.remove("ExtensionSettings");
    }
    if p.get("Extensions").and_then(|e| e.get("Locked")).and_then(Value::as_array).is_some_and(|l| l.is_empty()) {
        p.remove("Extensions");
    }
}

fn read_json(path: &Path) -> anyhow::Result<Value> {
    Ok(serde_json::from_slice(&std::fs::read(path)?)?)
}
