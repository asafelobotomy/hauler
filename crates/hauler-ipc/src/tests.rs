use super::*;

#[test]
fn socket_dir_must_be_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("hauler-ipc-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(check_private_dir(&dir).is_ok());
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
    assert!(check_private_dir(&dir).is_err());
    // Someone else's directory is refused too (unless we are root, as in
    // CI containers, where / is ours).
    if uid() != 0 {
        assert!(check_private_dir(std::path::Path::new("/")).is_err());
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn events_are_tagged() {
    let json = serde_json::to_value(Event::TaskRemoved { id: 7 }).unwrap();
    assert_eq!(json, serde_json::json!({"kind": "task_removed", "id": 7}));
}

#[test]
fn states_round_trip() {
    for s in [
        TaskState::Queued,
        TaskState::Running,
        TaskState::Paused,
        TaskState::Waiting,
        TaskState::Completed,
        TaskState::Failed,
    ] {
        assert_eq!(TaskState::parse(s.as_str()), Some(s));
    }
}
