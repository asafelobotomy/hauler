//! "When done": once every download has finished, hauler suspends or powers off, once.
//! Its own test binary, since it sets environment variables for the daemon.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hauler_daemon::{Config, run};
use hauler_ipc::{AddParams, Client, ClientError, RpcError, SettingsPatch, TaskId, TaskInfo, TaskState};
use hauler_testserver::{Config as ServerConfig, spawn};
use tokio_util::sync::CancellationToken;

const MIB: u64 = 1024 * 1024;

fn tempdir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("haulerd-whendone-{name}-{}", std::process::id()));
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

async fn wait_for(client: &mut Client, id: TaskId, what: &str, f: impl Fn(&TaskInfo) -> bool) -> TaskInfo {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let t = client.get(id).await.unwrap();
        if f(&t) {
            return t;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}: {t:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn code(e: ClientError) -> i64 {
    match e {
        ClientError::Rpc(e) => e.code,
        e => panic!("not an RPC error: {e}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn when_done_runs_once_after_the_last_download() {
    let dir = tempdir("once");
    let log = dir.join("power.log");
    let fake = dir.join("power.sh");
    std::fs::write(&fake, format!("#!/bin/sh\necho \"$1\" >> '{}'\n", log.display())).unwrap();
    std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    // SAFETY: set before the daemon starts, in a test binary with this one test.
    unsafe {
        std::env::set_var("HAULER_POWER_COMMAND", &fake);
        std::env::set_var("HAULER_WHEN_DONE_GRACE_MS", "800");
    }
    let server = spawn(ServerConfig { size: MIB, bytes_per_sec: Some(2 * MIB), ..Default::default() }).await.unwrap();
    let (mut client, stop, handle) = start(&dir).await;
    let bad = SettingsPatch { when_done: Some("reboot".into()), ..Default::default() };
    assert_eq!(code(client.set_settings(&bad).await.unwrap_err()), RpcError::INVALID_PARAMS);
    client.set_settings(&SettingsPatch { when_done: Some("suspend".into()), ..Default::default() }).await.unwrap();

    let a = client.add(&AddParams { url: server.url(), ..Default::default() }).await.unwrap().id;
    wait_for(&mut client, a, "the first", |t| t.state == TaskState::Completed).await;
    // A download added during the countdown stops it; the next finish starts it again.
    let b = AddParams { url: server.url(), filename: Some("b.bin".into()), ..Default::default() };
    let b = client.add(&b).await.unwrap().id;
    wait_for(&mut client, b, "the second", |t| t.state == TaskState::Completed).await;
    assert!(!log.exists(), "nothing ran while downloads were still coming");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !log.exists() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "suspend\n", "once");
    assert_eq!(client.settings().await.unwrap().when_done, "", "cleared when it ran");
    stop.cancel();
    handle.await.unwrap().unwrap();
}
