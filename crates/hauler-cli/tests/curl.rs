//! `hauler curl` in curl's place: a plain file download goes through haulerd under its source,
//! and everything else (or everything, when hauler can't take it) reaches the real curl untouched.

use std::path::Path;
use std::process::{Command, Output};
use std::time::Duration;

use hauler_daemon::{Config, run};
use hauler_ipc::{Client, Handoff, SettingsPatch, TaskState};
use hauler_testserver::{Config as ServerConfig, spawn};
use tokio_util::sync::CancellationToken;

async fn curl(socket: &Path, fake: &Path, args: &[&str]) -> Output {
    let (socket, fake) = (socket.to_owned(), fake.to_owned());
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_hauler"))
            .arg("curl")
            .args(args)
            .env("HAULER_SOCKET", socket)
            .env("HAULER_NO_AUTOSTART", "1")
            .env("HAULER_REAL_CURL", fake)
            .output()
            .unwrap()
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn hauler_curl_takes_files_and_passes_the_rest_on() {
    // SAFETY: set before the daemon or any client starts; nothing else reads them meanwhile.
    unsafe {
        for v in ["https_proxy", "HTTPS_PROXY", "http_proxy", "HTTP_PROXY", "all_proxy", "ALL_PROXY"] {
            std::env::remove_var(v);
        }
    }
    let dir = std::env::temp_dir().join(format!("hauler-curl-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let run_dir = dir.join("run");
    std::fs::create_dir_all(dir.join("dl")).unwrap();
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new().mode(0o700).create(&run_dir).unwrap();
        // The real curl, stood in for: it notes how it was called.
        std::fs::write(dir.join("curl"), format!("#!/bin/sh\necho \"$@\" > {}/curl-called\n", dir.display())).unwrap();
        std::fs::set_permissions(dir.join("curl"), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let (fake, called) = (dir.join("curl"), dir.join("curl-called"));
    let socket = run_dir.join("hauler.sock");
    let stop = CancellationToken::new();
    let config = Config {
        socket: socket.clone(),
        db: Some(dir.join("h.db")),
        download_dir: dir.join("dl"),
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
    let server = spawn(ServerConfig { size: 200 * 1024, ..Default::default() }).await.unwrap();
    let url = server.url();

    // makepkg's DLAGENTS line, with the source named: hauler downloads it, curl is never run.
    let part = dir.join("src.tar.gz.part");
    let line =
        ["--hauler-from", "makepkg", "-qgb", "", "-fLC", "-", "--retry", "3", "-o", part.to_str().unwrap(), &url];
    client
        .set_settings(&SettingsPatch { handoff_system: Some(Handoff::Headless), ..Default::default() })
        .await
        .unwrap();
    let out = curl(&socket, &fake, &line).await;
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::metadata(&part).unwrap().len(), 200 * 1024);
    assert!(!called.exists(), "curl was not needed");
    let listed = client.list().await.unwrap();
    assert!(listed.iter().any(|t| t.source.as_deref() == Some("makepkg") && t.state == TaskState::Completed));
    assert!(out.stdout.is_empty(), "like curl -o, nothing on stdout");

    // An API call to stdout is curl's, arguments untouched.
    let out = curl(&socket, &fake, &["-fsSL", "-H", "Accept: application/json", &url]).await;
    assert!(out.status.success());
    assert_eq!(std::fs::read_to_string(&called).unwrap().trim(), format!("-fsSL -H Accept: application/json {url}"));
    std::fs::remove_file(&called).unwrap();

    // System hand-off off (the default): curl does the package download.
    client.set_settings(&SettingsPatch { handoff_system: Some(Handoff::Off), ..Default::default() }).await.unwrap();
    let out = curl(&socket, &fake, &line).await;
    assert!(out.status.success());
    assert!(std::fs::read_to_string(&called).unwrap().contains("-qgb  -fLC -"), "curl got makepkg's own line");
    std::fs::remove_file(&called).unwrap();

    // --proto =https on a plain http URL: curl's to refuse, not hauler's to fetch.
    let out = curl(&socket, &fake, &["--proto", "=https", "-o", dir.join("x").to_str().unwrap(), &url]).await;
    assert!(out.status.success() && called.exists());

    // Root with no daemon (pacman's XferCommand): the engine downloads in this process.
    if rustix::process::geteuid().is_root() {
        let _ = std::fs::remove_file(&called);
        let pkg = dir.join("a.pkg.tar.zst.part");
        let line = ["-L", "-C", "-", "-f", "-o", pkg.to_str().unwrap(), &url];
        let out = curl(&dir.join("no-daemon.sock"), &fake, &line).await;
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(std::fs::metadata(&pkg).unwrap().len(), 200 * 1024);
        assert!(!called.exists());
    }

    stop.cancel();
    let _ = daemon.await;
}
