use super::*;

fn task(id: i64, state: TaskState, finished_days_ago: Option<i64>, url: &str, headers: bool) -> TaskInfo {
    TaskInfo {
        id,
        url: url.into(),
        dir: "/tmp".into(),
        name: Some(format!("f{id}.bin")),
        state,
        size: Some(10),
        received: 10,
        speed: 0,
        connections: 0,
        limit: 0,
        priority: 0,
        resumable: Some(true),
        error: None,
        added_at: 0,
        finished_at: finished_days_ago.map(|d| 1_000_000 - d * 86_400),
        has_headers: headers,
        scan: None,
        source: None,
        mirrors: Vec::new(),
        extracted: None,
        needs_login: false,
        via: None,
    }
}

#[test]
fn values_are_checked_the_way_the_daemon_checks_them() {
    assert_eq!(patch_for("max_active", "5").unwrap().max_active, Some(5));
    assert!(patch_for("max_active", "0").is_err());
    assert!(patch_for("connections", "33").is_err());
    assert_eq!(patch_for("min_free", "2G").unwrap().min_free, Some(2 << 30));
    assert_eq!(patch_for("global_limit", "0").unwrap().global_limit, Some(0));
    assert_eq!(patch_for("https_only", "on").unwrap().https_only, Some(true));
    assert!(patch_for("https_only", "maybe").is_err());
    assert!(patch_for("history_days", "36501").is_err());
    assert!(patch_for("history_days", "-1").is_err());
    assert!(patch_for("download_dir", "/definitely/not/here").is_err());
    assert!(patch_for("colour", "red").is_err());
    assert_eq!(patch_for("handoff_apps", "Window").unwrap().handoff_apps, Some(Handoff::Window));
    assert!(patch_for("handoff_apps", "ask").is_err());
    assert_eq!(patch_for("handoff_browser", "ask").unwrap().handoff_browser, Some(Handoff::Ask));
    assert!(patch_for("handoff_system", "loud").is_err());
}

#[test]
fn the_schema_covers_every_setting_the_daemon_has() {
    let s = Settings {
        max_active: 3,
        connections: 8,
        global_limit: 0,
        download_dir: "/tmp".into(),
        pause_on_metered: true,
        history_days: 0,
        scrub_headers: true,
        https_only: false,
        min_free: 0,
        scan_downloads: false,
        handoff_apps: hauler_ipc::Handoff::Headless,
        handoff_browser: hauler_ipc::Handoff::Headless,
        handoff_system: hauler_ipc::Handoff::Off,
        proxy: String::new(),
        categories: true,
        quiet_hours: String::new(),
        quiet_limit: 0,
        extract: false,
        when_done: String::new(),
    };
    let shown = values(&s);
    let mut keys: Vec<_> = shown.as_object().unwrap().keys().cloned().collect();
    let mut schema: Vec<_> = SCHEMA.iter().map(|(k, ..)| k.to_string()).collect();
    keys.sort();
    schema.sort();
    assert_eq!(keys, schema);
    assert_eq!(
        serde_json::to_value(&s).unwrap().as_object().unwrap().len(),
        schema.len(),
        "a field was added to Settings"
    );
}

#[test]
fn retention_lists_only_what_would_leave() {
    let tasks = [
        task(1, TaskState::Completed, Some(40), "https://a.example/x?token=secret", false),
        task(2, TaskState::Failed, Some(31), "https://a.example/y", false),
        task(3, TaskState::Completed, Some(2), "https://a.example/z", false),
        task(4, TaskState::Paused, None, "https://a.example/w", false),
    ];
    let patch = patch_for("history_days", "30").unwrap();
    let p = plan("history_days", &patch, &tasks, 1_000_000);
    assert_eq!(p.changes.len(), 2, "{p:?}");
    assert!(p.changes.iter().all(|c| c.reversible == Some(false) && c.group == "Leave the history"));
    assert!(p.summary.contains("2 downloads"));
    let keep = plan("history_days", &patch_for("history_days", "0").unwrap(), &tasks, 1_000_000);
    assert!(keep.changes.is_empty());
}

#[test]
fn a_plan_never_shows_a_secret_in_an_address() {
    let tasks = [TaskInfo {
        name: None,
        ..task(1, TaskState::Completed, Some(1), "https://u:pw@h.example/p?sig=abc#frag", true)
    }];
    let p = plan("scrub_headers", &patch_for("scrub_headers", "true").unwrap(), &tasks, 1_000_000);
    let text = serde_json::to_string(&p).unwrap();
    assert!(text.contains("https://h.example/p") && !text.contains("abc") && !text.contains("pw"), "{text}");
}

#[test]
fn https_only_names_the_waiting_downloads_it_would_break() {
    let tasks = [
        task(1, TaskState::Queued, None, "http://a.example/x", false),
        task(2, TaskState::Queued, None, "https://a.example/y", false),
        task(3, TaskState::Completed, Some(1), "http://a.example/z", false),
    ];
    let p = plan("https_only", &patch_for("https_only", "true").unwrap(), &tasks, 1_000_000);
    assert_eq!(p.changes.len(), 1);
    assert!(plan("https_only", &patch_for("https_only", "false").unwrap(), &tasks, 1_000_000).changes.is_empty());
}
