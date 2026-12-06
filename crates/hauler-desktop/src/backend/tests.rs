use super::*;

// The exact shapes AddDialog.qml and SettingsPage.qml send.
#[test]
fn qml_payloads_parse() {
    let add: AddParams = serde_json::from_str(
        r#"{"url":"https://example.com/a.iso","dir":null,"filename":null,"connections":8,"limit":null,"priority":0,"paused":false}"#,
    )
    .unwrap();
    assert_eq!(add.connections, Some(8));
    assert!(add.headers.is_empty());

    let patch: SettingsPatch = serde_json::from_str(
        r#"{"max_active":3,"connections":8,"global_limit":0,"download_dir":"/tmp","pause_on_metered":true}"#,
    )
    .unwrap();
    assert_eq!(patch.max_active, Some(3));
    let held: SettingsPatch = serde_json::from_str(r#"{"pause_on_metered":false}"#).unwrap();
    assert_eq!(held.pause_on_metered, Some(false));
}
