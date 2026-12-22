//! Mirrors, logins a server asks for, unpacking archives, against the test server.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use hauler_daemon::{Config, run};
use hauler_ipc::{AddParams, Client, ClientError, LoginParams, RpcError, SettingsPatch, TaskId, TaskInfo, TaskState};
use hauler_testserver::{Config as ServerConfig, fill, spawn};
use tokio_util::sync::CancellationToken;

const MIB: u64 = 1024 * 1024;

fn tempdir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("haulerd-after-{name}-{}", std::process::id()));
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

fn intact(path: &Path, size: u64) {
    let data = std::fs::read(path).unwrap();
    let mut want = vec![0u8; size as usize];
    fill(0, &mut want);
    assert!(data == want, "{} is not the served file", path.display());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mirrors_share_the_segments_and_a_wrong_one_is_left_out() {
    let size = 8 * MIB;
    let cfg = || ServerConfig { size, bytes_per_sec: Some(2 * MIB), ..Default::default() };
    let (main, mirror) = (spawn(cfg()).await.unwrap(), spawn(cfg()).await.unwrap());
    let wrong = spawn(ServerConfig { size: size - 1, ..Default::default() }).await.unwrap();
    let dir = tempdir("mirrors");
    let (mut client, stop, handle) = start(&dir).await;
    let params = AddParams {
        url: main.url(),
        mirrors: vec![mirror.url(), wrong.url(), main.url()],
        connections: Some(4),
        ..Default::default()
    };
    let t = client.add(&params).await.unwrap();
    assert_eq!(t.mirrors, vec![mirror.url(), wrong.url()], "the main address is not its own mirror");
    wait_for(&mut client, t.id, "completion", |t| t.state == TaskState::Completed).await;
    intact(&dir.join("downloads/file.bin"), size);
    let (a, b) = (main.stats.bytes_sent.load(Ordering::Relaxed), mirror.stats.bytes_sent.load(Ordering::Relaxed));
    assert!(a > 0 && b > 0, "both served part of it: {a} + {b}");
    assert_eq!(wrong.stats.bytes_sent.load(Ordering::Relaxed), 1, "the other file was only probed");
    let bad = AddParams { url: main.url(), mirrors: vec!["ftp://x/y".into()], ..Default::default() };
    assert_eq!(code(client.add(&bad).await.unwrap_err()), RpcError::INVALID_PARAMS);
    stop.cancel();
    handle.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_login_the_server_asks_for_is_given_and_used() {
    // "user:pa:ss" in Basic.
    let auth = "Basic dXNlcjpwYTpzcw==";
    let server =
        spawn(ServerConfig { size: MIB, authorization: Some(auth.into()), ..Default::default() }).await.unwrap();
    let dir = tempdir("login");
    let (mut client, stop, handle) = start(&dir).await;
    let id = client.add(&AddParams { url: server.url(), ..Default::default() }).await.unwrap().id;
    let t = wait_for(&mut client, id, "the login request", |t| t.needs_login).await;
    assert_eq!(t.state, TaskState::Failed);

    let login =
        |user: &str, password: &str| LoginParams { id, user: user.into(), password: password.into(), remember: false };
    assert_eq!(code(client.login(&login("a:b", "x")).await.unwrap_err()), RpcError::INVALID_PARAMS);
    client.login(&login("user", "wrong")).await.unwrap();
    wait_for(&mut client, id, "a second refusal", |t| t.needs_login).await;
    let t = client.login(&login("user", "pa:ss")).await.unwrap();
    assert!(!t.needs_login && t.has_headers);
    wait_for(&mut client, id, "completion", |t| t.state == TaskState::Completed).await;
    intact(&dir.join("downloads/file.bin"), MIB);
    stop.cancel();
    handle.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn finished_archives_are_unpacked_beside_them_when_asked() {
    let dir = tempdir("extract");
    // A tar served as the download: the test server's bytes are not an archive, so serve a file
    // of our own through a tiny http server instead.
    let src = dir.join("src");
    std::fs::create_dir_all(src.join("game")).unwrap();
    std::fs::write(src.join("game/readme.txt"), "hello").unwrap();
    let tar = dir.join("game.tar");
    let ok = std::process::Command::new("bsdtar").arg("-cf").arg(&tar).arg("-C").arg(&src).arg("game").status();
    if !ok.is_ok_and(|s| s.success()) {
        eprintln!("no bsdtar here; skipping");
        return;
    }
    let body = std::fs::read(&tar).unwrap();
    let url = serve_once(body).await;
    let (mut client, stop, handle) = start(&dir).await;
    client.set_settings(&SettingsPatch { extract: Some(true), ..Default::default() }).await.unwrap();
    let id = client.add(&AddParams { url, filename: Some("game.tar".into()), ..Default::default() }).await.unwrap().id;
    let t = wait_for(&mut client, id, "unpacking", |t| t.extracted.is_some()).await;
    let out = PathBuf::from(t.extracted.unwrap());
    assert_eq!(out, dir.join("downloads/game"));
    assert_eq!(std::fs::read_to_string(out.join("game/readme.txt")).unwrap(), "hello");
    assert!(dir.join("downloads/game.tar").exists(), "the archive stays");
    stop.cancel();
    handle.await.unwrap().unwrap();
}

/// An http server that answers every request with `body`, without ranges.
async fn serve_once(body: Vec<u8>) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut tcp, _)) = listener.accept().await else { return };
            let body = body.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = tcp.read(&mut buf).await;
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = tcp.write_all(head.as_bytes()).await;
                let _ = tcp.write_all(&body).await;
            });
        }
    });
    format!("http://{addr}/game.tar")
}
