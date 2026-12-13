use super::*;

fn paths() -> (tempfile::TempDir, Paths) {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("usr/share/hauler/browser/chromium");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("manifest.json"), r#"{"manifest_version":3,"name":"t","version":"1.2.3"}"#).unwrap();
    std::fs::write(source.join("background.js"), "1").unwrap();
    let firefox = dir.path().join("usr/share/hauler/browser/firefox");
    std::fs::create_dir_all(&firefox).unwrap();
    std::fs::write(firefox.join("manifest.json"), r#"{"manifest_version":2,"name":"t","version":"1.2.3"}"#).unwrap();
    let root = dir.path().to_path_buf();
    (dir, Paths { root })
}

#[test]
fn install_writes_a_signed_crx_and_policies_for_present_browsers() {
    let (_dir, p) = paths();
    std::fs::create_dir_all(p.at("/opt/brave-bin")).unwrap();
    install(&p, false).unwrap();
    let id = installed_id(&p).unwrap();
    let crx = std::fs::read(p.state().join("hauler.crx")).unwrap();
    assert_eq!(&crx[..8], b"Cr24\x03\x00\x00\x00");
    let updates = std::fs::read_to_string(p.state().join("updates.xml")).unwrap();
    assert!(updates.contains(&format!("appid='{id}'")));
    assert!(updates.contains("codebase='file:///var/lib/hauler/browser/hauler.crx' version='1.2.3'"), "{updates}");
    let brave: serde_json::Value =
        serde_json::from_slice(&std::fs::read(p.at("/etc/brave/policies/managed/hauler.json")).unwrap()).unwrap();
    assert_eq!(brave["ExtensionInstallForcelist"][0], format!("{id};file:///var/lib/hauler/browser/updates.xml"));
    assert!(!p.at("/etc/opt/chrome/policies/managed/hauler.json").exists(), "Chrome isn't installed");
    let host =
        std::fs::read_to_string(p.at("/etc/chromium/native-messaging-hosts").join(format!("{HOST}.json"))).unwrap();
    assert!(host.contains(&format!("chrome-extension://{id}/")));

    // Again (an update): same key, same id.
    install(&p, true).unwrap();
    assert_eq!(installed_id(&p).unwrap(), id);
    assert!(p.at("/etc/opt/chrome/policies/managed/hauler.json").exists(), "--all");

    remove(&p).unwrap();
    assert!(!p.state().exists());
    assert!(!p.at("/etc/brave/policies/managed/hauler.json").exists());
}

#[test]
fn the_crx_zip_holds_the_extension_files() {
    let (_dir, p) = paths();
    let zip = crx::zip_dir(&p.source()).unwrap();
    assert_eq!(&zip[..4], b"PK\x03\x04");
    let text = String::from_utf8_lossy(&zip);
    assert!(text.contains("background.js") && text.contains("manifest.json"));
}

#[test]
fn the_extension_version_follows_hauler() {
    // Browsers only update a forced extension when its version changes.
    for browser in ["chromium", "firefox"] {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../browser/{browser}/manifest.json"));
        let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(manifest).unwrap()).unwrap();
        assert_eq!(manifest["version"], env!("CARGO_PKG_VERSION"), "{browser}");
    }
}

fn read_json(path: PathBuf) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))).unwrap()
}

/// Arch's Firefox, and LibreWolf with its own distribution policies.
fn firefoxes(p: &Paths) {
    let ff = p.at("/usr/lib/firefox/distribution");
    std::fs::create_dir_all(&ff).unwrap();
    std::fs::write(ff.join("distribution.ini"), "[Global]\nid=archlinux\n").unwrap();
    let lw = p.at("/usr/lib/librewolf/distribution");
    std::fs::create_dir_all(&lw).unwrap();
    std::fs::write(lw.join("policies.json"), r#"{"policies":{"DisableTelemetry":true}}"#).unwrap();
}

#[test]
fn arch_firefox_gets_the_unsigned_add_on_in_its_app_folder_and_forks_are_skipped() {
    let (_dir, p) = paths();
    firefoxes(&p);
    install(&p, false).unwrap();
    let xpi = p.at("/usr/lib/firefox/browser/extensions").join(format!("{}.xpi", firefox::ID));
    let zip = String::from_utf8_lossy(&std::fs::read(&xpi).unwrap()).into_owned();
    assert!(zip.contains(r#""manifest_version":2"#) && zip.contains("background.js"), "Firefox's own manifest");
    let policies = read_json(p.at("/etc/firefox/policies/policies.json"));
    assert_eq!(policies["policies"]["Extensions"]["Locked"][0], firefox::ID);
    assert!(!p.at("/etc/librewolf/policies/policies.json").exists(), "LibreWolf needs a signed add-on");
    let host = read_json(p.at("/usr/lib/mozilla/native-messaging-hosts").join(format!("{HOST}.json")));
    assert_eq!(host["allowed_extensions"][0], firefox::ID);

    remove(&p).unwrap();
    assert!(!xpi.exists());
    assert!(!p.at("/etc/firefox/policies/policies.json").exists(), "Hauler made it, so it goes");
    assert!(!p.at("/usr/lib/mozilla/native-messaging-hosts").join(format!("{HOST}.json")).exists());
}

#[test]
fn a_signed_add_on_goes_to_every_firefox_by_policy_keeping_their_own_policies() {
    let (_dir, p) = paths();
    firefoxes(&p);
    std::fs::write(p.at("/usr/share/hauler/browser/hauler.xpi"), b"signed").unwrap();
    // Someone else's /etc policies for Firefox: Hauler only adds its entry and takes it out again.
    std::fs::create_dir_all(p.at("/etc/firefox/policies")).unwrap();
    std::fs::write(p.at("/etc/firefox/policies/policies.json"), r#"{"policies":{"DisableAppUpdate":true}}"#).unwrap();
    install(&p, false).unwrap();
    let url = format!("file:///var/lib/hauler/browser/hauler-{}.xpi", env!("CARGO_PKG_VERSION"));
    for name in ["firefox", "librewolf"] {
        let policies = read_json(p.at(&format!("/etc/{name}/policies/policies.json")));
        let entry = &policies["policies"]["ExtensionSettings"][firefox::ID];
        assert_eq!(entry["installation_mode"], "force_installed", "{name}");
        assert_eq!(entry["install_url"], url.as_str(), "{name}");
    }
    let lw = read_json(p.at("/etc/librewolf/policies/policies.json"));
    assert_eq!(lw["policies"]["DisableTelemetry"], true, "LibreWolf's own policies are kept");
    assert!(!p.at("/usr/lib/firefox/browser/extensions").exists(), "signed: no app-folder copy");

    remove(&p).unwrap();
    assert_eq!(read_json(p.at("/etc/firefox/policies/policies.json")), json!({"policies":{"DisableAppUpdate":true}}));
    assert!(!p.at("/etc/librewolf/policies/policies.json").exists());
}
