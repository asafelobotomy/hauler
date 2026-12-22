//! Already-downloaded check, new addresses for expired links, the proxy and quiet-hours
//! settings, against the throttled test server.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use hauler_daemon::{Config, run};
use hauler_ipc::{AddParams, Client, ClientError, RpcError, SettingsPatch, TaskId, TaskInfo, TaskState};
use hauler_testserver::{Config as ServerConfig, fill, spawn};
use tokio_util::sync::CancellationToken;

const MIB: u64 = 1024 * 1024;

fn tempdir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("haulerd-extras-{name}-{}", std::process::id()));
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
async fn an_address_already_downloaded_is_not_downloaded_twice() {
    let server = spawn(ServerConfig { size: MIB, ..Default::default() }).await.unwrap();
    let dir = tempdir("dup");
    let (mut client, stop, handle) = start(&dir).await;
    let add = |again: bool, source: Option<&str>| AddParams {
        url: server.url(),
        again,
        source: source.map(Into::into),
        ..Default::default()
    };
    let first = client.add(&add(false, None)).await.unwrap().id;
    wait_for(&mut client, first, "completion", |t| t.state == TaskState::Completed).await;

    let err = client.add(&add(false, None)).await.unwrap_err();
    assert_eq!(code(err), RpcError::DUPLICATE);
    // The browser's hand-off is answered with the download already there.
    assert_eq!(client.add(&add(false, Some("browser"))).await.unwrap().id, first);
    // Another name asks for another copy.
    let named = AddParams { filename: Some("copy.bin".into()), paused: true, ..add(false, None) };
    client.add(&named).await.unwrap();
    // Asked for again, it is.
    let again = client.add(&add(true, None)).await.unwrap().id;
    let t = wait_for(&mut client, again, "the second copy", |t| t.state == TaskState::Completed).await;
    assert_eq!(t.name.as_deref(), Some("file (1).bin"));

    // Once the file is gone, the address is new again.
    std::fs::remove_file(dir.join("downloads/file.bin")).unwrap();
    std::fs::remove_file(dir.join("downloads/file (1).bin")).unwrap();
    client.add(&add(false, None)).await.unwrap();
    stop.cancel();
    handle.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_address_keeps_what_was_downloaded() {
    let size = 4 * MIB;
    let old = spawn(ServerConfig { size, bytes_per_sec: Some(MIB), ..Default::default() }).await.unwrap();
    let new = spawn(ServerConfig { size, ..Default::default() }).await.unwrap();
    let other = spawn(ServerConfig { size: size + 1, ..Default::default() }).await.unwrap();
    let dir = tempdir("relink");
    let (mut client, stop, handle) = start(&dir).await;
    let params = AddParams { url: old.url(), connections: Some(2), ..Default::default() };
    let id = client.add(&params).await.unwrap().id;
    wait_for(&mut client, id, "some progress", |t| t.received >= MIB).await;
    client.pause(id).await.unwrap();
    let paused = wait_for(&mut client, id, "the pause", |t| t.state == TaskState::Paused).await;

    // Another file at the new address: refused, and the bytes stay.
    client.relink(id, &other.url()).await.unwrap();
    let t = wait_for(&mut client, id, "the refusal", |t| t.state == TaskState::Failed).await;
    assert!(t.error.as_deref().unwrap_or_default().contains("different file"), "{t:?}");
    assert!(dir.join("downloads/file.bin.part").exists());

    // The same file at a working address: only the rest is fetched.
    let t = client.relink(id, &new.url()).await.unwrap();
    assert_eq!(t.url, new.url());
    let t = wait_for(&mut client, id, "completion", |t| t.state == TaskState::Completed).await;
    assert_eq!(t.url, new.url());
    intact(&dir.join("downloads/file.bin"), size);
    let fetched = new.stats.bytes_sent.load(Ordering::Relaxed);
    assert!(fetched <= size - paused.received, "fetched {fetched} of {size} after {} were here", paused.received);
    assert_eq!(code(client.relink(id, &new.url()).await.unwrap_err()), RpcError::INVALID_STATE);
    assert_eq!(code(client.relink(id, "ftp://x/y").await.unwrap_err()), RpcError::INVALID_PARAMS);
    stop.cancel();
    handle.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn proxy_and_quiet_hours_settings_are_checked() {
    let dir = tempdir("settings");
    let (mut client, stop, handle) = start(&dir).await;
    let set = |p: SettingsPatch| p;
    for bad in ["ftp://proxy:21", "not a url", "socks5://"] {
        let p = set(SettingsPatch { proxy: Some(bad.into()), ..Default::default() });
        assert_eq!(code(client.set_settings(&p).await.unwrap_err()), RpcError::INVALID_PARAMS, "{bad}");
    }
    for good in ["none", "socks5h://127.0.0.1:9050", "http://user:pw@proxy.lan:3128", ""] {
        let p = set(SettingsPatch { proxy: Some(good.into()), ..Default::default() });
        assert_eq!(client.set_settings(&p).await.unwrap().proxy, good);
    }
    for bad in ["23:00", "25:00-07:00", "7:00-8:00", "08:00-08:00"] {
        let p = set(SettingsPatch { quiet_hours: Some(bad.into()), ..Default::default() });
        assert_eq!(code(client.set_settings(&p).await.unwrap_err()), RpcError::INVALID_PARAMS, "{bad}");
    }
    let p = set(SettingsPatch { quiet_hours: Some("23:00-07:00".into()), ..Default::default() });
    assert_eq!(client.set_settings(&p).await.unwrap().quiet_hours, "23:00-07:00");
    // Off again, or the downloads below wait in the queue when the test runs at night.
    let p = set(SettingsPatch { quiet_hours: Some(String::new()), ..Default::default() });
    assert_eq!(client.set_settings(&p).await.unwrap().quiet_hours, "");

    // Downloads go through the proxy: one that isn't there fails them, `none` goes direct.
    let server = spawn(ServerConfig { size: MIB, ..Default::default() }).await.unwrap();
    let p = set(SettingsPatch { proxy: Some("http://127.0.0.1:9".into()), ..Default::default() });
    client.set_settings(&p).await.unwrap();
    let id = client.add(&AddParams { url: server.url(), ..Default::default() }).await.unwrap().id;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let t = client.get(id).await.unwrap();
    assert!(t.size.is_none() && server.stats.requests.load(Ordering::Relaxed) == 0, "{t:?}");
    client.set_settings(&set(SettingsPatch { proxy: Some("none".into()), ..Default::default() })).await.unwrap();
    // The next start uses the new setting.
    client.pause(id).await.unwrap();
    wait_for(&mut client, id, "the pause", |t| t.state == TaskState::Paused).await;
    client.resume(id).await.unwrap();
    wait_for(&mut client, id, "the direct download", |t| t.state == TaskState::Completed).await;
    stop.cancel();
    handle.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn quiet_hours_hold_what_people_add_but_not_hand_offs() {
    let server = spawn(ServerConfig { size: MIB, ..Default::default() }).await.unwrap();
    let dir = tempdir("quiet");
    let (mut client, stop, handle) = start(&dir).await;
    // A window that covers every minute but one: on now, whatever the time.
    let p = SettingsPatch { quiet_hours: Some(all_day_now()), quiet_limit: Some(0), ..Default::default() };
    client.set_settings(&p).await.unwrap();
    assert!(client.status().await.unwrap().network.quiet);

    let held = client.add(&AddParams { url: server.url(), ..Default::default() }).await.unwrap().id;
    let target = dir.join("downloads/app.bin").to_string_lossy().into_owned();
    let app = AddParams {
        url: format!("{}?app", server.url()),
        dir: Some(dir.join("downloads").to_string_lossy().into_owned()),
        filename: Some("app.bin".into()),
        source: Some("romforge".into()),
        ..Default::default()
    };
    let app = client.add(&app).await.unwrap().id;
    wait_for(&mut client, app, "the hand-off", |t| t.state == TaskState::Completed).await;
    assert!(Path::new(&target).exists());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(client.get(held).await.unwrap().state, TaskState::Queued);

    // Quiet hours off: it starts.
    client.set_settings(&SettingsPatch { quiet_hours: Some(String::new()), ..Default::default() }).await.unwrap();
    wait_for(&mut client, held, "the held download", |t| t.state == TaskState::Completed).await;
    stop.cancel();
    handle.await.unwrap().unwrap();
}

/// `HH:MM-HH:MM` from the next minute round to this one: quiet for all but the coming minute
/// edge, which a test never reaches.
fn all_day_now() -> String {
    // SAFETY: as in the daemon, time/localtime_r with valid pointers.
    let tm = unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        tm
    };
    let now = (tm.tm_hour * 60 + tm.tm_min) as u32;
    let start = (now + 3) % 1440;
    let end = (now + 2) % 1440;
    format!("{:02}:{:02}-{:02}:{:02}", start / 60, start % 60, end / 60, end % 60)
}
