//! `hauler fetch`, the way apps hand hauler a download, against a daemon of its own: the file lands
//! at exactly `--to`, the download carries its source, hand-offs don't wait behind the queue, and
//! the exit codes apps rely on (0 done, 1 failed, 2 not taken, 3 removed in hauler) hold.

use std::path::Path;
use std::process::{Command, Output};
use std::time::Duration;

use hauler_daemon::{Config, run};
use hauler_ipc::{AddParams, Client, Handoff, SettingsPatch, TaskState};
use hauler_testserver::{Config as ServerConfig, content_byte, spawn};
use tokio_util::sync::CancellationToken;

async fn fetch(socket: &Path, args: &[&str]) -> Output {
    let (socket, args) = (socket.to_owned(), args.iter().map(|a| a.to_string()).collect::<Vec<_>>());
    tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_hauler"))
            .arg("fetch")
            .args(args)
            .env("HAULER_SOCKET", socket)
            .env("HAULER_NO_AUTOSTART", "1")
            .env_remove("https_proxy")
            .env_remove("HTTPS_PROXY")
            .env_remove("http_proxy")
            .output()
            .unwrap()
    })
    .await
    .unwrap()
}

fn whole(path: &Path, size: u64) -> bool {
    std::fs::read(path)
        .is_ok_and(|b| b.len() as u64 == size && b.iter().enumerate().all(|(i, x)| *x == content_byte(i as u64)))
}

#[tokio::test(flavor = "multi_thread")]
async fn apps_hand_their_downloads_to_hauler() {
    // SAFETY: set before the daemon or any client starts; nothing else reads them meanwhile.
    unsafe {
        for v in ["https_proxy", "HTTPS_PROXY", "http_proxy", "HTTP_PROXY", "all_proxy", "ALL_PROXY"] {
            std::env::remove_var(v);
        }
    }
    let dir = tempfile_dir();
    let (downloads, run_dir) = (dir.join("dl"), dir.join("run"));
    std::fs::create_dir_all(&downloads).unwrap();
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(&run_dir).unwrap();
    }
    let socket = run_dir.join("hauler.sock");
    let stop = CancellationToken::new();
    let config = Config {
        socket: socket.clone(),
        db: Some(dir.join("h.db")),
        download_dir: downloads,
        system_integration: false,
        sandboxed: false,
    };
    let daemon = tokio::spawn(run(config, stop.clone()));
    let mut client = loop {
        match Client::connect(&socket).await {
            Ok(c) => break c,
            Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    };
    let small = spawn(ServerConfig { size: 300 * 1024, ..Default::default() }).await.unwrap();

    // The file goes exactly where the app asked, over one that was there, and hauler lists it as the app's.
    let app_dir = dir.join("app/cores");
    let to = app_dir.join("core.so");
    std::fs::create_dir_all(&app_dir).unwrap();
    std::fs::write(&to, b"old").unwrap();
    let out = fetch(&socket, &[&small.url(), "--to", to.to_str().unwrap(), "--from", "romforge"]).await;
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), to.to_str().unwrap());
    assert!(whole(&to, 300 * 1024));
    assert_eq!(std::fs::read_dir(&app_dir).unwrap().count(), 1, "no leftover part, state or (1) copy");
    let listed = client.list().await.unwrap();
    let core = listed.iter().find(|t| t.source.as_deref() == Some("romforge")).unwrap();
    assert_eq!(core.state, TaskState::Completed);
    assert_eq!(core.name.as_deref(), Some("core.so"), "hauler's list names the file where it is");

    // A wrong checksum fails it (1), and --json says so.
    let bad = fetch(
        &socket,
        &[&small.url(), "-o", dir.join("x.bin").to_str().unwrap(), "--checksum", &"0".repeat(64), "--json"],
    )
    .await;
    assert_eq!(bad.status.code(), Some(1), "{}", String::from_utf8_lossy(&bad.stdout));
    assert!(String::from_utf8_lossy(&bad.stdout).contains("\"event\":\"failed\""));

    // Hand-offs run beside the queue: with one slot taken by a slow download, an app's still finishes.
    client.set_settings(&SettingsPatch { max_active: Some(1), ..Default::default() }).await.unwrap();
    let slow =
        spawn(ServerConfig { size: 64 << 20, bytes_per_sec: Some(64 * 1024), ..Default::default() }).await.unwrap();
    let big = client
        .add(&AddParams { url: slow.url(), filename: Some("big.iso".into()), ..Default::default() })
        .await
        .unwrap();
    let quick = dir.join("quick.bin");
    let out = fetch(&socket, &[&small.url(), "-o", quick.to_str().unwrap(), "--from", "bindle"]).await;
    assert!(out.status.success() && whole(&quick, 300 * 1024));
    assert_eq!(client.get(big.id).await.unwrap().state, TaskState::Running, "the big one kept its slot");
    client.remove(big.id, true).await.unwrap();

    // Removed in hauler while the app waits: 3, and the app doesn't download it itself.
    let removed_to = dir.join("removed.bin");
    let waiting = tokio::spawn({
        let (socket, url, to) = (socket.clone(), slow.url(), removed_to.to_str().unwrap().to_owned());
        async move { fetch(&socket, &[&url, "-o", &to, "--from", "romforge"]).await }
    });
    let id = loop {
        let found = client.list().await.unwrap().into_iter().find(|t| t.name.as_deref() == Some("removed.bin"));
        if let Some(t) = found.filter(|t| t.state == TaskState::Running) {
            break t.id;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    client.remove(id, true).await.unwrap();
    assert_eq!(waiting.await.unwrap().status.code(), Some(3));

    // Hand-off off for apps: 2, nothing added, the app downloads it itself.
    client.set_settings(&SettingsPatch { handoff_apps: Some(Handoff::Off), ..Default::default() }).await.unwrap();
    let before = client.list().await.unwrap().len();
    let off = fetch(&socket, &[&small.url(), "-o", dir.join("off.bin").to_str().unwrap(), "--from", "romforge"]).await;
    assert_eq!(off.status.code(), Some(2));
    assert_eq!(client.list().await.unwrap().len(), before);
    // ...while the browser's own setting still takes them.
    let web = dir.join("web.bin");
    assert!(fetch(&socket, &[&small.url(), "-o", web.to_str().unwrap(), "--from", "browser"]).await.status.success());
    // Asking is for people, not apps.
    let ask = SettingsPatch { handoff_apps: Some(Handoff::Ask), ..Default::default() };
    assert!(client.set_settings(&ask).await.is_err());

    // No daemon at all: 2.
    let gone = fetch(&dir.join("nowhere.sock"), &[&small.url(), "-o", dir.join("n.bin").to_str().unwrap()]).await;
    assert_eq!(gone.status.code(), Some(2));

    stop.cancel();
    let _ = daemon.await;
}

fn tempfile_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("hauler-fetch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
