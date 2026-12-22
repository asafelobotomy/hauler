//! Tracked downloads: another program fetches, the app reports, hauler lists them and passes
//! pause, resume and cancel back.

use std::path::{Path, PathBuf};
use std::time::Duration;

use hauler_daemon::{Config, run};
use hauler_ipc::{
    Client, ClientError, Handoff, RpcError, SettingsPatch, TaskState, TrackAction, TrackParams, TrackUpdate,
};
use tokio_util::sync::CancellationToken;

fn tempdir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("haulerd-tracked-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("downloads")).unwrap();
    dir
}

async fn start(dir: &Path) -> (Client, CancellationToken, tokio::task::JoinHandle<anyhow::Result<()>>) {
    let socket = dir.join("run/hauler.sock");
    let config = Config {
        socket: socket.clone(),
        db: Some(dir.join("hauler.db")),
        download_dir: dir.join("downloads"),
        system_integration: false,
        sandboxed: false,
    };
    let stop = CancellationToken::new();
    let handle = tokio::spawn(run(config, stop.clone()));
    for _ in 0..100 {
        if let Ok(c) = Client::connect(&socket).await {
            return (c, stop, handle);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("daemon did not start");
}

fn torrent(dir: &Path) -> TrackParams {
    TrackParams {
        source: "uqbit".into(),
        via: "qbittorrent".into(),
        url: "magnet:?xt=urn:btih:abc".into(),
        dir: dir.join("downloads").to_string_lossy().into_owned(),
        name: Some("ubuntu.iso".into()),
        size: Some(1000),
        key: Some("abc".into()),
    }
}

fn update(id: i64, state: TaskState, received: u64) -> TrackUpdate {
    TrackUpdate { id, state, received: Some(received), size: None, speed: Some(50), name: None, error: None }
}

fn code(e: ClientError) -> i64 {
    match e {
        ClientError::Rpc(e) => e.code,
        other => panic!("expected an RPC error, got {other}"),
    }
}

#[tokio::test]
async fn listed_with_progress_and_actions_go_back_to_the_app() {
    let dir = tempdir("actions");
    let (mut c, stop, handle) = start(&dir).await;

    let t = c.track(&torrent(&dir)).await.unwrap();
    assert!(t.id < 0);
    assert_eq!(t.via.as_deref(), Some("qbittorrent"));
    assert_eq!(t.source.as_deref(), Some("uqbit"));
    // The same key again is the same download.
    assert_eq!(c.track(&torrent(&dir)).await.unwrap().id, t.id);

    let reply = c.track_update(&update(t.id, TaskState::Running, 400)).await.unwrap();
    assert_eq!(reply.action, None);
    let listed = c.list().await.unwrap();
    let row = listed.iter().find(|i| i.id == t.id).unwrap();
    assert_eq!((row.received, row.size, row.speed), (400, Some(1000), 50));
    assert_eq!(c.status().await.unwrap().running, 1);

    // Pause in hauler: the app hears it once, then reports paused.
    c.pause(t.id).await.unwrap();
    let reply = c.track_update(&update(t.id, TaskState::Running, 450)).await.unwrap();
    assert_eq!(reply.action, Some(TrackAction::Pause));
    let reply = c.track_update(&update(t.id, TaskState::Paused, 450)).await.unwrap();
    assert_eq!(reply.action, None);
    assert_eq!(c.get(t.id).await.unwrap().speed, 0);

    c.resume(t.id).await.unwrap();
    let reply = c.track_update(&update(t.id, TaskState::Paused, 450)).await.unwrap();
    assert_eq!(reply.action, Some(TrackAction::Resume));

    // Things only hauler's own downloads have are refused, not "not found".
    assert_eq!(code(c.set_limit(t.id, 10).await.unwrap_err()), RpcError::INVALID_STATE);
    assert_eq!(code(c.scan(t.id).await.unwrap_err()), RpcError::INVALID_STATE);

    // Removed while running: gone from the list, the app hears cancel, then not found.
    c.remove(t.id, true).await.unwrap();
    assert!(c.list().await.unwrap().iter().all(|i| i.id != t.id));
    let reply = c.track_update(&update(t.id, TaskState::Running, 500)).await.unwrap();
    assert_eq!(reply.action, Some(TrackAction::Cancel));
    assert_eq!(code(c.track_update(&update(t.id, TaskState::Running, 500)).await.unwrap_err()), RpcError::NOT_FOUND);

    stop.cancel();
    handle.await.unwrap().unwrap();
}

#[tokio::test]
async fn finishing_untracking_and_the_hand_off_setting() {
    let dir = tempdir("finish");
    let (mut c, stop, handle) = start(&dir).await;

    let t = c.track(&torrent(&dir)).await.unwrap();
    c.track_update(&update(t.id, TaskState::Completed, 1000)).await.unwrap();
    let done = c.get(t.id).await.unwrap();
    assert_eq!(done.state, TaskState::Completed);
    assert!(done.finished_at.is_some());
    // A finished one is removed without bothering the app.
    c.remove(t.id, false).await.unwrap();
    assert_eq!(code(c.track_update(&update(t.id, TaskState::Completed, 1000)).await.unwrap_err()), RpcError::NOT_FOUND);

    let mut failing = torrent(&dir);
    failing.key = Some("def".into());
    let f = c.track(&failing).await.unwrap();
    assert_ne!(f.id, t.id);
    let mut u = update(f.id, TaskState::Failed, 10);
    u.error = Some("tracker unreachable".into());
    c.track_update(&u).await.unwrap();
    assert_eq!(c.get(f.id).await.unwrap().error.as_deref(), Some("tracker unreachable"));
    c.untrack(f.id).await.unwrap();
    assert!(c.list().await.unwrap().is_empty());

    // Bad names and relative folders are refused.
    let mut bad = torrent(&dir);
    bad.via = "Q Bit".into();
    assert_eq!(code(c.track(&bad).await.unwrap_err()), RpcError::INVALID_PARAMS);
    let mut bad = torrent(&dir);
    bad.dir = "downloads".into();
    assert_eq!(code(c.track(&bad).await.unwrap_err()), RpcError::INVALID_PARAMS);

    // Hand-off off for apps: apps keep their downloads to themselves.
    c.set_settings(&SettingsPatch { handoff_apps: Some(Handoff::Off), ..Default::default() }).await.unwrap();
    assert_eq!(code(c.track(&torrent(&dir)).await.unwrap_err()), RpcError::HANDOFF_OFF);

    stop.cancel();
    handle.await.unwrap().unwrap();
}
