use super::*;

fn paths() -> (tempfile::TempDir, Paths) {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("usr/share/hauler/browser/chromium");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("manifest.json"), r#"{"manifest_version":3,"name":"t","version":"1.2.3"}"#).unwrap();
    std::fs::write(source.join("background.js"), "1").unwrap();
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
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../browser/chromium/manifest.json");
    let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(manifest).unwrap()).unwrap();
    assert_eq!(manifest["version"], env!("CARGO_PKG_VERSION"));
}
