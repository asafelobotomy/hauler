//! `hauler browser`: puts Hauler's extension into Chromium-family and Firefox-family browsers
//! from this machine, with no web store.
//!
//! - `install` (root): packs `/usr/share/hauler/browser/chromium` as a CRX signed with this
//!   machine's own key (made once, in `/var/lib/hauler/browser`), writes an update manifest next
//!   to it, and sets each browser's `ExtensionInstallForcelist` policy to that local file. It also
//!   registers the native helper system-wide. Firefox and its forks get an XPI (`firefox.rs`).
//!   Run it again after an update (the package does), or `refresh`, which only acts if installed.
//! - haulerd runs `install`/`remove` (through pkexec and `/usr/lib/hauler/browser-sync`) when the
//!   "From the browser" setting is switched on or off.
//! - `connect` (each user): registers the native helper in each browser's per-user folder, for
//!   browsers that only look there (Brave, Vivaldi, Edge).
//! - `remove` (root) and `disconnect` (user) undo them. Removing the policy removes the extension.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::Context;
use clap::{Args, Subcommand};
use serde_json::json;

mod crx;
mod firefox;

pub const HOST: &str = "io.github.asafelobotomy.hauler";
const POLICY_FILE: &str = "hauler.json";

/// Where each browser may be installed, and its managed-policy folder (only browsers present get
/// a file, unless `--all`).
const POLICY_DIRS: [(&[&str], &str); 5] = [
    (&["/opt/google/chrome"], "/etc/opt/chrome/policies/managed"),
    (&["/usr/lib/chromium", "/usr/lib/chromium-browser"], "/etc/chromium/policies/managed"),
    (&["/opt/brave-bin", "/opt/brave.com", "/opt/brave-browser"], "/etc/brave/policies/managed"),
    (&["/opt/vivaldi"], "/etc/opt/vivaldi/policies/managed"),
    (&["/opt/microsoft/msedge"], "/etc/opt/edge/policies/managed"),
];
/// System native messaging folders (Chrome and Chromium).
const HOST_DIRS: [&str; 2] = ["/etc/opt/chrome/native-messaging-hosts", "/etc/chromium/native-messaging-hosts"];
/// Per-user config folders under ~/.config; `NativeMessagingHosts` goes in each that exists.
const USER_DIRS: [&str; 6] = [
    "google-chrome",
    "chromium",
    "BraveSoftware/Brave-Browser",
    "vivaldi",
    "microsoft-edge",
    "google-chrome-for-testing",
];

#[derive(Args)]
pub struct BrowserArgs {
    #[command(subcommand)]
    action: Action,
    /// Treat this folder as `/` (for tests and packaging).
    #[arg(long, global = true, hide = true, default_value = "/")]
    root: PathBuf,
}

#[derive(Subcommand)]
enum Action {
    /// Install the extension for every user's Chromium-family browsers (root).
    Install {
        /// Every browser's policy folder, even for browsers not installed yet.
        #[arg(long)]
        all: bool,
    },
    /// Install again if it is installed (after hauler or a browser was updated) (root).
    Refresh,
    /// Take the extension out of the browsers again (root).
    Remove,
    /// Let your browsers reach Hauler's native helper (each user).
    Connect,
    /// Undo `connect`.
    Disconnect,
    /// Show the extension id and where it is set up.
    Status,
}

struct Paths {
    root: PathBuf,
}

impl Paths {
    fn at(&self, path: &str) -> PathBuf {
        self.root.join(path.trim_start_matches('/'))
    }
    fn state(&self) -> PathBuf {
        self.at("/var/lib/hauler/browser")
    }
    fn source(&self) -> PathBuf {
        self.source_of("chromium")
    }
    fn source_of(&self, browser: &str) -> PathBuf {
        self.at(&format!("/usr/share/hauler/browser/{browser}"))
    }
}

pub fn run(args: BrowserArgs) -> anyhow::Result<ExitCode> {
    let paths = Paths { root: args.root };
    match args.action {
        Action::Install { all } => install(&paths, all),
        Action::Refresh if paths.state().join("id").exists() => install(&paths, false),
        Action::Refresh => Ok(()),
        Action::Remove => remove(&paths),
        Action::Connect => connect(&paths, true),
        Action::Disconnect => connect(&paths, false),
        Action::Status => status(&paths),
    }?;
    Ok(ExitCode::SUCCESS)
}

fn install(paths: &Paths, all: bool) -> anyhow::Result<()> {
    let state = paths.state();
    std::fs::create_dir_all(&state).with_context(|| format!("can't make {} (run as root)", state.display()))?;
    let key = state.join("key.pem");
    crx::ensure_key(&key)?;
    let id = crx::extension_id(&crx::public_der(&key)?);
    let source = paths.source();
    let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(source.join("manifest.json"))?)?;
    let version = manifest["version"].as_str().context("manifest.json has no version")?;
    let crx_path = state.join("hauler.crx");
    write(&crx_path, &crx::pack(&key, &crx::zip_dir(&source)?)?)?;
    // Paths written into files are the real ones the browser will read, not under --root.
    let real = |p: &Path| Path::new("/").join(p.strip_prefix(&paths.root).unwrap_or(p));
    let updates = format!(
        "<?xml version='1.0' encoding='UTF-8'?>\n<gupdate xmlns='http://www.google.com/update2/response' \
         protocol='2.0'>\n  <app appid='{id}'><updatecheck codebase='file://{}' version='{version}'/></app>\n</gupdate>\n",
        real(&crx_path).display()
    );
    write(&state.join("updates.xml"), updates.as_bytes())?;
    write(&state.join("id"), format!("{id}\n").as_bytes())?;

    let entry = format!("{id};file://{}", real(&state.join("updates.xml")).display());
    let policy = serde_json::to_vec_pretty(&json!({ "ExtensionInstallForcelist": [entry] }))?;
    for (homes, dir) in POLICY_DIRS {
        if all || homes.iter().any(|h| paths.at(h).exists()) {
            let dir = paths.at(dir);
            std::fs::create_dir_all(&dir)?;
            write(&dir.join(POLICY_FILE), &policy)?;
        }
    }
    for dir in HOST_DIRS {
        let dir = paths.at(dir);
        std::fs::create_dir_all(&dir)?;
        write(&dir.join(format!("{HOST}.json")), &host_manifest(&id))?;
    }
    for line in firefox::install(paths, &real)? {
        println!("{line}");
    }
    println!("Hauler's extension {id} ({version}) is set up; browsers add it when they next start.");
    Ok(())
}

fn remove(paths: &Paths) -> anyhow::Result<()> {
    firefox::remove(paths);
    for (_, dir) in POLICY_DIRS {
        let _ = std::fs::remove_file(paths.at(dir).join(POLICY_FILE));
    }
    for dir in HOST_DIRS {
        let _ = std::fs::remove_file(paths.at(dir).join(format!("{HOST}.json")));
    }
    let state = paths.state();
    if state.exists() {
        std::fs::remove_dir_all(&state).with_context(|| format!("can't remove {}", state.display()))?;
    }
    println!("Hauler's extension is removed; browsers drop it when they next start.");
    Ok(())
}

/// The native messaging host manifest for extension `id`.
fn host_manifest(id: &str) -> Vec<u8> {
    serde_json::to_vec_pretty(&json!({
        "name": HOST,
        "description": "Hauler, uQ's download manager",
        "path": "/usr/lib/hauler/native-host",
        "type": "stdio",
        "allowed_origins": [format!("chrome-extension://{id}/")],
    }))
    .unwrap_or_default()
}

fn installed_id(paths: &Paths) -> anyhow::Result<String> {
    let file = paths.state().join("id");
    let id = std::fs::read_to_string(&file).with_context(|| {
        format!("the extension isn't installed ({}); run `hauler browser install` as root", file.display())
    })?;
    Ok(id.trim().to_owned())
}

fn config_home(paths: &Paths) -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| paths.at("/root/.config"))
}

fn connect(paths: &Paths, on: bool) -> anyhow::Result<()> {
    let manifest = if on { Some(host_manifest(&installed_id(paths)?)) } else { None };
    let config = config_home(paths);
    for browser in USER_DIRS {
        let dir = config.join(browser);
        let file = dir.join("NativeMessagingHosts").join(format!("{HOST}.json"));
        match &manifest {
            Some(m) if dir.exists() => {
                std::fs::create_dir_all(file.parent().unwrap_or(&dir))?;
                write(&file, m)?;
            }
            Some(_) => {}
            None => {
                let _ = std::fs::remove_file(&file);
            }
        }
    }
    println!("{}", if on { "Your browsers can reach Hauler." } else { "Your browsers no longer reach Hauler." });
    Ok(())
}

fn status(paths: &Paths) -> anyhow::Result<()> {
    match installed_id(paths) {
        Ok(id) => println!("extension {id}"),
        Err(_) => println!("not installed"),
    }
    for (_, dir) in POLICY_DIRS {
        let file = paths.at(dir).join(POLICY_FILE);
        if file.exists() {
            println!("policy {}", file.display());
        }
    }
    let ff = firefox::load(paths);
    for (name, done) in &ff.browsers {
        let how = if done.app_xpi.is_some() { "app folder" } else { "policy" };
        println!("{name} {} ({how})", firefox::ID);
    }
    Ok(())
}

/// Writes world-readable (browsers run as each user), replacing atomically.
fn write(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes).with_context(|| format!("can't write {}", tmp.display()))?;
    std::fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(0o644))?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests;
