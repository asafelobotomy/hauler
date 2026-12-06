//! `hauler track`: for apps whose downloads another program fetches (uQbit's qbittorrent-nox,
//! AV Morning Star's yt-dlp, kyko's git). The download shows in hauler's list with "via"; when
//! someone pauses, resumes or removes it in hauler, the app is told and does it.
//!
//! - `hauler track pipe …`: prints `{"id":N}`, then reads progress as JSON lines on stdin
//!   (`{"state":"running","received":1,"size":2,"speed":3,"name":"…","error":"…"}`, fields
//!   optional but state) and answers each with an action line when there is one
//!   (`{"action":"pause"|"resume"|"cancel"}`). Closing stdin before a finished state drops it
//!   from the list. Re-registers by itself if haulerd restarts.
//! - `hauler track run … -- CMD ARGS`: runs the command and tracks it: pause stops it
//!   (SIGSTOP), resume continues it, remove ends it (SIGTERM). `--watch PATH` reports PATH's
//!   size (a file, or everything in a folder) as progress. Exits with the command's status.
//!
//! Exit code 2 from `pipe` means not taken (hauler isn't there, or hand-off is off for the app):
//! carry on without it. `run` always runs the command, tracked or not.

use std::process::ExitCode;

use clap::{Args, Subcommand};
use hauler_ipc::{Client, ClientError, RpcError, TaskId, TaskState, TrackParams, TrackReply, TrackUpdate};
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, BufReader};

mod run;

/// Show a download another program fetches in hauler's list (for apps).
#[derive(Args)]
pub struct TrackArgs {
    #[command(subcommand)]
    how: How,
}

#[derive(Subcommand)]
enum How {
    /// Report progress as JSON lines on stdin; actions come back on stdout.
    Pipe(What),
    /// Run a command and track it; pause stops it, remove ends it.
    Run(run::RunArgs),
}

#[derive(Args, Clone)]
pub struct What {
    /// The app reporting it (uqbit, av-morning-star, kyko).
    #[arg(long = "from", value_name = "APP")]
    source: String,
    /// The program doing the fetching (qbittorrent, yt-dlp, git).
    #[arg(long, value_name = "PROGRAM")]
    via: String,
    /// What is fetched: a magnet, a page address, a repository.
    #[arg(long)]
    url: String,
    /// Where it lands (an absolute folder).
    #[arg(long, value_name = "DIR")]
    dir: String,
    #[arg(long)]
    name: Option<String>,
    /// Total size in bytes, when known.
    #[arg(long)]
    size: Option<u64>,
    /// The app's own id for it; tracking the same key again gives the same download.
    #[arg(long)]
    key: Option<String>,
}

impl What {
    pub fn params(&self) -> TrackParams {
        TrackParams {
            source: self.source.clone(),
            via: self.via.clone(),
            url: self.url.clone(),
            dir: self.dir.clone(),
            name: self.name.clone(),
            size: self.size,
            key: self.key.clone(),
        }
    }
}

pub const NOT_TAKEN: u8 = 2;

pub async fn run(args: TrackArgs) -> anyhow::Result<ExitCode> {
    match args.how {
        How::Pipe(what) => pipe(what).await,
        How::Run(r) => run::run(r).await,
    }
}

/// A line from the app on stdin.
#[derive(Deserialize)]
struct Line {
    state: TaskState,
    received: Option<u64>,
    size: Option<u64>,
    speed: Option<u64>,
    name: Option<String>,
    error: Option<String>,
}

/// A connection to haulerd holding one tracked download; registers it again after a restart.
pub struct Tracker {
    client: Client,
    what: TrackParams,
    pub id: TaskId,
}

impl Tracker {
    /// None when hauler won't take it (not running and can't be started, or hand-off off).
    pub async fn start(what: TrackParams) -> Option<Self> {
        let mut client = crate::remote::connect().await.ok()?;
        let id = client.track(&what).await.ok()?.id;
        Some(Self { client, what, id })
    }

    pub async fn update(&mut self, mut u: TrackUpdate) -> Result<TrackReply, ClientError> {
        u.id = self.id;
        match self.client.track_update(&u).await {
            Err(ClientError::Rpc(e)) if e.code == RpcError::NOT_FOUND => {}
            Err(ClientError::Rpc(e)) => return Err(ClientError::Rpc(e)),
            // The daemon went away: connect again (it may have restarted).
            Err(_) => {
                self.client =
                    crate::remote::connect().await.map_err(|e| ClientError::Io(std::io::Error::other(e.to_string())))?
            }
            ok => return ok,
        }
        // Not known any more (haulerd restarted): register again and resend.
        let info = self.client.track(&self.what).await?;
        self.id = info.id;
        u.id = self.id;
        self.client.track_update(&u).await
    }

    pub async fn untrack(&mut self) {
        let _ = self.client.untrack(self.id).await;
    }
}

async fn pipe(what: What) -> anyhow::Result<ExitCode> {
    let Some(mut t) = Tracker::start(what.params()).await else {
        return Ok(ExitCode::from(NOT_TAKEN));
    };
    println!("{}", serde_json::json!({ "id": t.id }));
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut finished = false;
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let l: Line = match serde_json::from_str(&line) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("hauler track: skipped a line: {e}");
                continue;
            }
        };
        finished = l.state.is_finished();
        let u = TrackUpdate {
            id: t.id,
            state: l.state,
            received: l.received,
            size: l.size,
            speed: l.speed,
            name: l.name,
            error: l.error,
        };
        match t.update(u).await {
            Ok(TrackReply { action: Some(a) }) => println!("{}", serde_json::json!({ "action": a })),
            Ok(_) => {}
            Err(e) => eprintln!("hauler track: {e}"),
        }
    }
    if !finished {
        t.untrack().await;
    }
    Ok(ExitCode::SUCCESS)
}
