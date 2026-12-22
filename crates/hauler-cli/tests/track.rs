//! `hauler track run` and `hauler track pipe` against a daemon of their own: the command's
//! download shows in hauler's list, pause in hauler stops the command, remove ends it, and the
//! pipe passes actions back as JSON lines.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use hauler_daemon::{Config, run};
use hauler_ipc::{Client, TaskInfo, TaskState};
use tokio_util::sync::CancellationToken;

fn hauler(socket: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_hauler"));
    c.env("HAULER_SOCKET", socket).env("HAULER_NO_AUTOSTART", "1");
    c
}

async fn tracked(client: &mut Client) -> Option<TaskInfo> {
    client.list().await.unwrap().into_iter().find(|t| t.via.is_some())
}

async fn wait_for(client: &mut Client, what: &str, ok: impl Fn(&Option<TaskInfo>) -> bool) -> Option<TaskInfo> {
    for _ in 0..100 {
        let t = tracked(client).await;
        if ok(&t) {
            return t;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test(flavor = "multi_thread")]
async fn track_run_and_pipe() {
    let dir = std::env::temp_dir().join(format!("hauler-track-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("dl")).unwrap();
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(dir.join("run")).unwrap();
    }
    let socket = dir.join("run/hauler.sock");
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
    let dl = dir.join("dl");
    let out = dl.join("repo");
    std::fs::create_dir_all(&out).unwrap();

    // A command that writes a byte every 100 ms: progress shows, pause stops it, resume
    // continues it, and it ends completed.
    let script = format!("for i in $(seq 1 30); do printf x >> {}/f; sleep 0.1; done", out.display());
    let mut child = hauler(&socket)
        .args(["track", "run", "--from", "kyko", "--via", "git", "--url", "https://example.org/r.git"])
        .args(["--dir", dl.to_str().unwrap(), "--name", "repo", "--watch", out.to_str().unwrap(), "--", "sh", "-c"])
        .arg(&script)
        .spawn()
        .unwrap();
    let t =
        wait_for(&mut client, "running with progress", |t| t.as_ref().is_some_and(|t| t.received > 0)).await.unwrap();
    assert_eq!((t.source.as_deref(), t.via.as_deref(), t.name.as_deref()), (Some("kyko"), Some("git"), Some("repo")));
    client.pause(t.id).await.unwrap();
    let p =
        wait_for(&mut client, "paused", |t| t.as_ref().is_some_and(|t| t.state == TaskState::Paused)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let size = std::fs::metadata(out.join("f")).unwrap().len();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(std::fs::metadata(out.join("f")).unwrap().len(), size, "the command is stopped while paused");
    assert!(size < 30);
    client.resume(p.id).await.unwrap();
    let done =
        wait_for(&mut client, "completed", |t| t.as_ref().is_some_and(|t| t.state == TaskState::Completed)).await;
    assert_eq!(done.unwrap().received, 30);
    assert!(child.wait().unwrap().success());
    client.remove(p.id, false).await.unwrap();

    // Remove in hauler ends a running command.
    let mut child = hauler(&socket)
        .args(["track", "run", "--from", "kyko", "--via", "git", "--url", "u", "--dir", dl.to_str().unwrap()])
        .args(["--", "sleep", "30"])
        .spawn()
        .unwrap();
    let t = wait_for(&mut client, "registered", |t| t.is_some()).await.unwrap();
    client.remove(t.id, false).await.unwrap();
    let status = tokio::task::spawn_blocking(move || child.wait().unwrap()).await.unwrap();
    assert!(!status.success(), "sleep was ended early");

    // The pipe: progress in, actions out; closing stdin early drops it from the list.
    let mut pipe = hauler(&socket)
        .args(["track", "pipe", "--from", "uqbit", "--via", "qbittorrent", "--url", "magnet:?xt=urn:btih:a"])
        .args(["--dir", dl.to_str().unwrap(), "--key", "a"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = pipe.stdin.take().unwrap();
    let mut stdout = BufReader::new(pipe.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let id = serde_json::from_str::<serde_json::Value>(&line).unwrap()["id"].as_i64().unwrap();
    writeln!(stdin, r#"{{"state":"running","received":10,"size":100,"speed":5,"name":"a.iso"}}"#).unwrap();
    wait_for(&mut client, "piped progress", |t| t.as_ref().is_some_and(|t| t.received == 10)).await;
    client.pause(id).await.unwrap();
    writeln!(stdin, r#"{{"state":"running","received":20}}"#).unwrap();
    line.clear();
    stdout.read_line(&mut line).unwrap();
    assert_eq!(line.trim(), r#"{"action":"pause"}"#);
    drop(stdin);
    assert!(pipe.wait().unwrap().success());
    assert!(tracked(&mut client).await.is_none(), "dropped when the app closed the pipe early");

    stop.cancel();
    daemon.await.unwrap().unwrap();
}
