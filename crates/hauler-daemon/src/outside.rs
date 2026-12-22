//! What haulerd needs from the session and must not reach itself.
//!
//! `hauler.service` holds haulerd in a sandbox that can't open a Unix socket. With the session bus
//! or systemd's own socket in reach, anything that broke into haulerd could have a program started
//! outside the sandbox (`systemd-run --user`), and the sandbox would hold nothing back. So the
//! oysterAV scan, the keyring, notifications and power are done by a second process,
//! `haulerd --session` (`hauler-session.service`): it connects to haulerd's socket, and haulerd
//! asks it over that connection ([`Ask`]).
//!
//! A haulerd without the sandbox (a terminal, the desktop app's own, tests) does the same itself.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use hauler_ipc::{AnswerParams, Ask, AskNote, ScanReport, ScanState};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::{mpsc, oneshot, watch};
use tracing::{info, warn};

use crate::{keyring, notice, scan};

/// How long a question waits for the helper to be there (it starts beside haulerd).
const ATTACH_WAIT: Duration = Duration::from_secs(15);

type Reply = Result<Value, String>;

pub enum Outside {
    /// No sandbox: done in this process.
    Here,
    /// Asked of the session helper.
    Session(Link),
}

/// The connection to the session helper, while there is one.
pub struct Link {
    helper: watch::Sender<Option<Helper>>,
    waiting: Mutex<HashMap<u64, (u64, oneshot::Sender<Reply>)>>,
    next: AtomicU64,
}

#[derive(Clone)]
struct Helper {
    id: u64,
    asks: mpsc::Sender<AskNote>,
}

impl Link {
    fn new() -> Self {
        Self { helper: watch::channel(None).0, waiting: Mutex::default(), next: AtomicU64::new(1) }
    }

    async fn ask(&self, ask: Ask) -> Reply {
        let mut watch = self.helper.subscribe();
        let there = async { watch.wait_for(Option::is_some).await.ok().and_then(|h| h.clone()) };
        let Ok(Some(helper)) = tokio::time::timeout(ATTACH_WAIT, there).await else {
            return Err("hauler-session.service is not running".into());
        };
        let n = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.waiting.lock().unwrap().insert(n, (helper.id, tx));
        if helper.asks.send(AskNote { n, ask }).await.is_err() {
            self.waiting.lock().unwrap().remove(&n);
        }
        // The helper went away between the two: nobody will answer.
        if self.helper.borrow().as_ref().is_none_or(|h| h.id != helper.id) {
            self.waiting.lock().unwrap().remove(&n);
        }
        rx.await.unwrap_or_else(|_| Err("hauler-session.service stopped before it was done".into()))
    }
}

impl Outside {
    pub fn session() -> Self {
        Self::Session(Link::new())
    }

    /// A session helper connected; it takes over from one before it.
    pub fn attach(&self) -> (u64, mpsc::Receiver<AskNote>) {
        let (asks, rx) = mpsc::channel(32);
        let Self::Session(link) = self else { return (0, rx) };
        let id = link.next.fetch_add(1, Ordering::Relaxed);
        if let Some(old) = link.helper.send_replace(Some(Helper { id, asks })) {
            link.waiting.lock().unwrap().retain(|_, (h, _)| *h != old.id);
        }
        info!("the session helper is connected");
        (id, rx)
    }

    /// Helper `id` hung up: what it was asked stays unanswered.
    pub fn detach(&self, id: u64) {
        let Self::Session(link) = self else { return };
        link.helper.send_if_modified(|h| h.take_if(|h| h.id == id).is_some());
        link.waiting.lock().unwrap().retain(|_, (h, _)| *h != id);
    }

    pub fn answer(&self, a: AnswerParams) {
        let Self::Session(link) = self else { return };
        if let Some((_, tx)) = link.waiting.lock().unwrap().remove(&a.n) {
            let _ = tx.send(a.error.map_or(Ok(a.value), Err));
        }
    }

    async fn ask<T: DeserializeOwned>(&self, ask: Ask) -> Result<T, String> {
        let value = match self {
            Self::Here => perform(ask).await,
            Self::Session(link) => link.ask(ask).await,
        }?;
        serde_json::from_value(value).map_err(|e| e.to_string())
    }

    pub async fn scan(&self, path: &Path) -> ScanReport {
        let failed = |detail| ScanReport { state: ScanState::Error, detail, at: scan::now() };
        let Some(path) = path.to_str() else { return failed("the file's name is not valid text".into()) };
        self.ask(Ask::Scan { path: path.into() }).await.unwrap_or_else(failed)
    }

    pub async fn find_login(&self, url: &str) -> Option<String> {
        let host = keyring::host(url)?;
        self.ask(Ask::FindLogin { host }).await.ok()?
    }

    pub async fn keep_login(&self, url: &str, pair: &str) -> Result<(), String> {
        let host = keyring::host(url).ok_or("no host")?;
        self.ask(Ask::KeepLogin { host, pair: pair.into() }).await
    }

    pub async fn notice(&self, summary: &str, body: &str) {
        let _ = self.ask::<()>(Ask::Notice { summary: summary.into(), body: body.into() }).await;
    }

    pub async fn power(&self, off: bool) {
        match self.ask::<()>(Ask::Power { off }).await {
            Ok(()) => info!("asked systemd to {}", verb(off)),
            Err(e) => warn!("[HAULER-014] systemctl {} failed: {e}", verb(off)),
        }
    }
}

/// Do what was asked, in this process. Each kind runs one fixed program or call; what comes with
/// it (a file, a host, a text) is only ever that program's operand.
pub async fn perform(ask: Ask) -> Reply {
    let done = Ok(Value::Null);
    match ask {
        Ask::Scan { path } => Ok(serde_json::to_value(scan::scan_file(Path::new(&path)).await).unwrap()),
        Ask::FindLogin { host } => Ok(keyring::lookup(&host).await.into()),
        Ask::KeepLogin { host, pair } => {
            keyring::store(&host, &pair).await.map(|()| Value::Null).map_err(|e| e.to_string())
        }
        Ask::Notice { summary, body } => {
            notice::send(&summary, &body).await;
            done
        }
        Ask::Power { off } => power(off).await.and(done),
    }
}

fn verb(off: bool) -> &'static str {
    if off { "poweroff" } else { "suspend" }
}

/// `systemctl suspend` or `poweroff` (logind lets the active session's user do both). Tests
/// put another program in `HAULER_POWER_COMMAND`.
async fn power(off: bool) -> Result<(), String> {
    let program = std::env::var("HAULER_POWER_COMMAND").unwrap_or_else(|_| "systemctl".into());
    match tokio::process::Command::new(program).arg(verb(off)).status().await {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(s.to_string()),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[tokio::test]
    async fn a_question_reaches_the_helper_and_its_answer_comes_back() {
        let out = Arc::new(Outside::session());
        // Asked before the helper is there: it waits for it.
        let early = tokio::spawn({
            let out = out.clone();
            async move { out.find_login("https://example.org:8080/a").await }
        });
        let (id, mut asks) = out.attach();
        let q = asks.recv().await.unwrap();
        assert!(matches!(&q.ask, Ask::FindLogin { host } if host == "example.org:8080"));
        out.answer(AnswerParams { n: q.n, value: "me:secret".into(), error: None });
        assert_eq!(early.await.unwrap().as_deref(), Some("me:secret"));

        // The helper hangs up half way: an error, not a wait without end.
        let scan = tokio::spawn({
            let out = out.clone();
            async move { out.scan(Path::new("/tmp/a.iso")).await }
        });
        asks.recv().await.unwrap();
        out.detach(id);
        let report = scan.await.unwrap();
        assert_eq!(report.state, ScanState::Error);
        assert!(report.detail.contains("stopped"), "{report:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn without_a_helper_a_question_gives_up() {
        let out = Outside::session();
        assert!(out.keep_login("https://example.org/", "a:b").await.unwrap_err().contains("not running"));
        // An answer nobody waits for is dropped.
        out.answer(AnswerParams { n: 99, value: Value::Null, error: None });
    }
}
