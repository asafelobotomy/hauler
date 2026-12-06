//! `hauler fetch`: how other apps hand hauler a download and wait for the file.
//!
//! The download joins haulerd's list with the app's name as its source, runs in the hand-off
//! lane (beside `max_active`, so it never waits behind big downloads), and follows the source's
//! hand-off setting: headless, or with the hauler window opened on it. When it completes (and
//! its checksum, if given, matched) the file is moved to exactly `--to` and the path printed.
//!
//! Exit codes, which apps rely on:
//! - 0: the file is at `--to`.
//! - 1: the download failed; hauler keeps it in its list, where it can be retried.
//! - 2: not taken (hauler isn't there, or hand-off is off for this source): download it yourself.
//! - 3: someone removed it in hauler: treat it as cancelled, don't download it yourself.
//!
//! When the caller stops `fetch` (SIGINT, SIGTERM, SIGHUP), the download is removed with its
//! partial file, unless `--keep` was given.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

use anyhow::Context;
use clap::Args;
use hauler_engine::header::{HeaderName, HeaderValue};
use hauler_ipc::{AddParams, Client, ClientError, Event, Handoff, RpcError, TaskInfo, TaskState};
use serde_json::json;
use tokio::signal::unix::{SignalKind, signal};

/// Hand a download to hauler and wait for the file (for apps).
#[derive(Args)]
pub struct FetchArgs {
    /// What to download (http or https).
    url: String,
    /// Where the finished file goes; its folder is made if needed.
    #[arg(long, short = 'o', value_name = "FILE")]
    to: PathBuf,
    /// The app handing it over (romforge, bindle, browser...): its name in hauler's list, and
    /// which hand-off setting applies.
    #[arg(long = "from", value_name = "APP", default_value = "app")]
    source: String,
    /// Expected `sha256:<hex>` (or a bare hex SHA-256); a mismatch fails the download.
    #[arg(long)]
    checksum: Option<String>,
    /// Extra request header, `Name: value` (repeatable).
    #[arg(long = "header", short = 'H', value_parser = crate::parse_header)]
    headers: Vec<(HeaderName, HeaderValue)>,
    /// Print progress and the outcome as JSON lines.
    #[arg(long)]
    json: bool,
    /// Leave the download in hauler when this command is stopped.
    #[arg(long)]
    keep: bool,
}

pub const FAILED: u8 = 1;
pub const NOT_TAKEN: u8 = 2;
pub const CANCELLED: u8 = 3;
pub const STOPPED: u8 = 130;

/// One hand-off: `hauler fetch`'s arguments, and `hauler curl`'s once translated.
pub struct Request {
    pub url: String,
    pub to: PathBuf,
    pub source: String,
    pub checksum: Option<String>,
    pub headers: Vec<(String, String)>,
    pub json: bool,
    pub keep: bool,
    /// Say nothing on stderr (curl's `-s`), and don't print the path.
    pub quiet: bool,
    /// Refuse anything but https, redirects included.
    pub https_only: bool,
}

impl Request {
    fn say(&self, value: serde_json::Value, text: impl FnOnce() -> String) {
        if self.json {
            println!("{value}");
        } else if !self.quiet {
            eprintln!("hauler: {}", text());
        }
    }
}

/// The checksum as the daemon takes it.
fn checksum(c: &str) -> String {
    if c.contains(':') { c.to_owned() } else { format!("sha256:{c}") }
}

pub async fn run(args: FetchArgs) -> anyhow::Result<ExitCode> {
    let request = Request {
        url: args.url,
        to: args.to,
        source: args.source,
        checksum: args.checksum,
        headers: args.headers.iter().map(|(n, v)| (n.to_string(), v.to_str().unwrap_or("").to_owned())).collect(),
        json: args.json,
        keep: args.keep,
        quiet: false,
        https_only: false,
    };
    hand_off(&request).await.map(ExitCode::from)
}

/// Hand `args` to haulerd and wait for the file; the exit code as above.
pub async fn hand_off(args: &Request) -> anyhow::Result<u8> {
    let not_taken = |why: String| {
        args.say(json!({ "event": "not_taken", "reason": why }), || format!("not taken: {why}"));
        Ok(NOT_TAKEN)
    };
    if !hauler_ipc::is_source(&args.source) {
        anyhow::bail!("--from {:?}: use a-z, 0-9, . _ -", args.source);
    }
    let to = std::path::absolute(&args.to)?;
    let (Some(dir), Some(name)) = (to.parent(), to.file_name().and_then(|n| n.to_str())) else {
        anyhow::bail!("--to {} is not a file path", to.display());
    };
    std::fs::create_dir_all(dir).with_context(|| format!("can't make {}", dir.display()))?;

    let Ok(mut client) = crate::remote::connect().await else {
        return not_taken("haulerd is not running and could not be started".into());
    };
    let mode = client.settings().await?.handoff_for(&args.source);
    if mode == Handoff::Off {
        return not_taken(format!("hand-off is off for {} downloads", args.source));
    }
    // Subscribe before adding, so not even a quick download's end is missed.
    let mut events = crate::remote::connect().await?.subscribe().await?;
    let params = AddParams {
        url: args.url.clone(),
        dir: Some(dir.to_string_lossy().into_owned()),
        filename: Some(name.to_owned()),
        headers: args.headers.clone(),
        checksum: args.checksum.as_deref().map(checksum),
        source: Some(args.source.clone()),
        https_only: args.https_only,
        ..Default::default()
    };
    let task = match client.add(&params).await {
        Ok(t) => t,
        Err(ClientError::Rpc(e)) if e.code == RpcError::HANDOFF_OFF => return not_taken(e.message),
        Err(e) => return Err(e.into()),
    };
    args.say(json!({ "event": "added", "id": task.id }), || format!("download {} added", task.id));
    if mode == Handoff::Window {
        crate::autostart::spawn_detached(Command::new(crate::autostart::sibling("hauler-desktop")));
    }

    let (mut int, mut term, mut hup) =
        (signal(SignalKind::interrupt())?, signal(SignalKind::terminate())?, signal(SignalKind::hangup())?);
    let mut size = task.size;
    let mut last_said = Instant::now() - Duration::from_secs(2);
    let mut current = client.get(task.id).await?;
    loop {
        if current.state.is_finished() {
            return finish(args, &current, &to);
        }
        let event = tokio::select! {
            e = events.next() => e?.ok_or(ClientError::Closed)?,
            _ = int.recv() => return stopped(args, &mut client, task.id).await,
            _ = term.recv() => return stopped(args, &mut client, task.id).await,
            _ = hup.recv() => return stopped(args, &mut client, task.id).await,
        };
        match event {
            Event::TaskUpdated { task: t } if t.id == task.id => {
                size = t.size.or(size);
                current = t;
            }
            Event::TaskRemoved { id } if id == task.id => {
                args.say(json!({ "event": "cancelled" }), || "removed in hauler".into());
                return Ok(CANCELLED);
            }
            Event::Progress { updates } => {
                let Some(u) = updates.iter().find(|u| u.id == task.id) else { continue };
                if args.json && last_said.elapsed() >= Duration::from_secs(1) {
                    last_said = Instant::now();
                    println!(
                        "{}",
                        json!({ "event": "progress", "received": u.received, "size": size, "speed": u.speed })
                    );
                }
            }
            _ => {}
        }
    }
}

/// The caller gave up: take the download and its partial file away too, unless `--keep`.
async fn stopped(args: &Request, client: &mut Client, id: i64) -> anyhow::Result<u8> {
    if !args.keep {
        let _ = client.remove(id, true).await;
    }
    Ok(STOPPED)
}

/// The download's end: move a completed file to `to`, or report why not.
fn finish(args: &Request, task: &TaskInfo, to: &Path) -> anyhow::Result<u8> {
    if task.state != TaskState::Completed {
        let why = task.error.clone().unwrap_or_else(|| task.state.as_str().to_owned());
        args.say(json!({ "event": "failed", "id": task.id, "error": why }), || format!("failed: {why}"));
        return Ok(FAILED);
    }
    // Hand-offs replace a file already at `to`; should the name still differ (the server's own
    // name won), the app asked for `to` itself.
    let got = Path::new(&task.dir).join(task.name.as_deref().unwrap_or_default());
    if got != to {
        std::fs::rename(&got, to).with_context(|| format!("can't move {} to {}", got.display(), to.display()))?;
    }
    args.say(json!({ "event": "done", "id": task.id, "path": to }), || format!("saved {}", to.display()));
    if !args.json && !args.quiet {
        println!("{}", to.display());
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_bare_hash_is_a_sha256() {
        assert_eq!(super::checksum("ab12"), "sha256:ab12");
        assert_eq!(super::checksum("sha256:ab12"), "sha256:ab12");
    }
}
