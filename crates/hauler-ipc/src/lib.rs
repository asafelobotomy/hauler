//! The local API between `haulerd` and its clients (CLI, desktop UI, browser
//! host): JSON-RPC 2.0, one JSON object per line, over a Unix socket.
//!
//! The socket lives in `$XDG_RUNTIME_DIR/hauler/`, which only the user can
//! open, so file permissions are the authentication.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

mod client;
mod scan;
mod session;
mod settings;
#[rustfmt::skip] pub mod uq_diag;

pub use client::{Client, ClientError, Events, Incoming, Session};
pub use scan::{ScanReport, ScanState};
pub use session::{AnswerParams, Ask, AskNote, NetworkParams};
pub use settings::{Handoff, Settings, SettingsPatch, default_download_dir, is_source, parse_quiet_hours, xdg_dir};

pub type TaskId = i64;

/// Where the daemon listens: `$HAULER_SOCKET`, else
/// `$XDG_RUNTIME_DIR/hauler/hauler.sock`, else `/tmp/hauler-<uid>/hauler.sock`.
pub fn default_socket_path() -> PathBuf {
    if let Some(p) = std::env::var_os("HAULER_SOCKET") {
        return PathBuf::from(p);
    }
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join(format!("hauler-{}", uid())));
    base.join("hauler").join("hauler.sock")
}

fn uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

/// The socket's directory must belong to this user and be writable by no one
/// else; otherwise another user could swap the socket for their own and read
/// every URL and cookie sent to it. Matters most for the `/tmp` fallback.
pub fn check_private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.is_dir() || meta.uid() != uid() || meta.mode() & 0o022 != 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("{} must be a directory you own that others cannot write to", dir.display()),
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Data types

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    /// Waiting for a free slot.
    Queued,
    Running,
    /// Paused by the user.
    Paused,
    /// Stopped because the network is down or metered; resumes by itself.
    Waiting,
    Completed,
    Failed,
}

impl TaskState {
    pub fn as_str(self) -> &'static str {
        match self {
            TaskState::Queued => "queued",
            TaskState::Running => "running",
            TaskState::Paused => "paused",
            TaskState::Waiting => "waiting",
            TaskState::Completed => "completed",
            TaskState::Failed => "failed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "queued" => TaskState::Queued,
            "running" => TaskState::Running,
            "paused" => TaskState::Paused,
            "waiting" => TaskState::Waiting,
            "completed" => TaskState::Completed,
            "failed" => TaskState::Failed,
            _ => return None,
        })
    }

    pub fn is_finished(self) -> bool {
        matches!(self, TaskState::Completed | TaskState::Failed)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TaskInfo {
    pub id: TaskId,
    pub url: String,
    pub dir: String,
    /// File name once known (after the first probe).
    pub name: Option<String>,
    pub state: TaskState,
    pub size: Option<u64>,
    pub received: u64,
    /// Bytes per second, smoothed.
    pub speed: u64,
    pub connections: u32,
    /// Per-task limit in bytes per second; 0 means none.
    pub limit: u64,
    pub priority: i32,
    /// Whether a pause keeps progress. Unknown until the first probe.
    pub resumable: Option<bool>,
    pub error: Option<String>,
    /// Unix seconds.
    pub added_at: i64,
    pub finished_at: Option<i64>,
    /// The daemon holds request headers (cookies, tokens) for this download.
    #[serde(default)]
    pub has_headers: bool,
    /// What oysterAV said about the finished file; none until it was scanned.
    #[serde(default)]
    pub scan: Option<ScanReport>,
    /// The app that handed this download to hauler (`romforge`, `browser`, `pacman`), or none
    /// when someone added it in hauler itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Other addresses for the same file; segments are spread across them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mirrors: Vec<String>,
    /// The folder a finished archive was unpacked into (the `extract` setting).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extracted: Option<String>,
    /// The server asked for a user name and password (401); `login` gives them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_login: bool,
    /// Another program fetches this one (`qbittorrent`, `yt-dlp`, `git`) and its app reports
    /// progress to hauler (`track`); hauler only lists it and passes pause, resume and cancel
    /// back. Tracked downloads have negative ids and are not kept across daemon restarts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AddParams {
    pub url: String,
    /// Defaults to the daemon's download directory.
    pub dir: Option<String>,
    pub filename: Option<String>,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    /// `sha256:<hex>`
    pub checksum: Option<String>,
    pub connections: Option<u16>,
    pub limit: Option<u64>,
    pub priority: Option<i32>,
    /// Add without starting.
    #[serde(default)]
    pub paused: bool,
    /// The app handing this download over (see [`TaskInfo::source`]): it runs in the hand-off
    /// lane, outside `max_active`, so it never waits behind big downloads.
    #[serde(default)]
    pub source: Option<String>,
    /// Refuse anything but https for this download, redirects included, whatever the
    /// `https_only` setting says (curl's `--proto =https`).
    #[serde(default)]
    pub https_only: bool,
    /// Download it again even when a finished download already has this address and its file.
    #[serde(default)]
    pub again: bool,
    /// Other addresses for the same file (`--mirror`).
    #[serde(default)]
    pub mirrors: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkState {
    pub online: bool,
    pub metered: bool,
    /// Downloads may run.
    pub open: bool,
    /// Quiet hours hold what people add (hand-offs from apps still run).
    #[serde(default)]
    pub quiet: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Status {
    pub version: String,
    pub running: u32,
    pub queued: u32,
    /// Bytes per second across all downloads.
    pub speed: u64,
    pub network: NetworkState,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProgressUpdate {
    pub id: TaskId,
    pub received: u64,
    pub speed: u64,
    pub connections: u32,
}

/// One piece of the file, for drawing a progress map.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    pub start: u64,
    pub end: u64,
    /// Bytes done, counted from `start`'s offset: the segment is complete
    /// when `done == end`.
    pub done: u64,
    /// A connection is working on it right now.
    pub active: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SegmentMap {
    pub size: Option<u64>,
    /// In file order; empty when nothing is known yet.
    pub segments: Vec<Segment>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    TaskAdded {
        task: TaskInfo,
    },
    TaskUpdated {
        task: TaskInfo,
    },
    TaskRemoved {
        id: TaskId,
    },
    /// Sent about once a second while anything is running.
    Progress {
        updates: Vec<ProgressUpdate>,
    },
    Settings {
        settings: Settings,
    },
    Network {
        network: NetworkState,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IdParams {
    pub id: TaskId,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RemoveParams {
    pub id: TaskId,
    #[serde(default)]
    pub delete_files: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LimitParams {
    pub id: TaskId,
    pub bytes_per_sec: u64,
}

/// The user name and password a server asked for (401). `remember` keeps them in the
/// keyring for that host.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LoginParams {
    pub id: TaskId,
    pub user: String,
    pub password: String,
    #[serde(default)]
    pub remember: bool,
}

/// A new address for a download whose link expired; the bytes already here are kept.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RelinkParams {
    pub id: TaskId,
    pub url: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PriorityParams {
    pub id: TaskId,
    pub priority: i32,
}

/// An app registers a download that another program fetches (see [`TaskInfo::via`]).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TrackParams {
    /// The app reporting it (`uqbit`, `av-morning-star`, `kyko`).
    pub source: String,
    /// The program doing the fetching (`qbittorrent`, `yt-dlp`, `git`).
    pub via: String,
    /// What is fetched: a magnet, a page address, a repository.
    pub url: String,
    /// Where it lands.
    pub dir: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
    /// The app's own id for it (a torrent hash); tracking the same key again returns the
    /// same download.
    #[serde(default)]
    pub key: Option<String>,
}

/// Progress from the app for a tracked download. Fields left out keep their value.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrackUpdate {
    pub id: TaskId,
    pub state: TaskState,
    #[serde(default)]
    pub received: Option<u64>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub speed: Option<u64>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

/// What someone asked for in hauler about a tracked download; the app carries it out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackAction {
    Pause,
    Resume,
    Cancel,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TrackReply {
    /// Given once; none when nothing was asked since the last update.
    #[serde(default)]
    pub action: Option<TrackAction>,
}

/// Method names.
pub mod method {
    pub const ADD: &str = "add";
    pub const LIST: &str = "list";
    pub const GET: &str = "get";
    pub const PAUSE: &str = "pause";
    pub const RESUME: &str = "resume";
    pub const REMOVE: &str = "remove";
    pub const SET_LIMIT: &str = "set_limit";
    pub const SET_PRIORITY: &str = "set_priority";
    pub const PAUSE_ALL: &str = "pause_all";
    pub const RESUME_ALL: &str = "resume_all";
    pub const GET_SETTINGS: &str = "get_settings";
    pub const SET_SETTINGS: &str = "set_settings";
    pub const STATUS: &str = "status";
    pub const SEGMENTS: &str = "segments";
    /// Drop the saved request headers of completed downloads; answers how many held any.
    /// Scan a completed download's file with oysterAV now; answers the task as it then stands.
    pub const SCAN: &str = "scan";
    pub const FORGET_HEADERS: &str = "forget_headers";
    /// Give a paused or failed download a new address (`RelinkParams`), keeping its progress.
    pub const RELINK: &str = "relink";
    /// Answer a server's request for a login (`LoginParams`) and carry on.
    pub const LOGIN: &str = "login";
    /// After the reply, the connection carries `event` notifications only.
    /// Tracked downloads ([`super::TrackParams`], [`super::TrackUpdate`], [`super::IdParams`]).
    pub const TRACK: &str = "track";
    pub const TRACK_UPDATE: &str = "track_update";
    pub const UNTRACK: &str = "untrack";
    pub const SUBSCRIBE: &str = "subscribe";
    pub const EVENT: &str = "event";
    /// `subscribe` for haulerd's session helper ([`super::Ask`]): the connection also carries
    /// `ask`, and `lagged` when events were dropped and the lists have to be read again.
    pub const SESSION: &str = "session";
    pub const ASK: &str = "ask";
    pub const LAGGED: &str = "lagged";
    /// The helper's answer to an `ask` ([`super::AnswerParams`]).
    pub const ANSWER: &str = "answer";
    /// The helper reports the network ([`super::NetworkParams`]).
    pub const SET_NETWORK: &str = "set_network";
}

// ---------------------------------------------------------------------------
// JSON-RPC envelopes

#[derive(Debug, Serialize, Deserialize)]
pub struct Request {
    pub jsonrpc: String,
    /// Absent for notifications.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Response {
    pub jsonrpc: String,
    pub id: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[error("{message} (code {code})")]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

impl RpcError {
    pub const PARSE: i64 = -32700;
    pub const INVALID_REQUEST: i64 = -32600;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const INTERNAL: i64 = -32603;
    pub const NOT_FOUND: i64 = 1;
    pub const INVALID_STATE: i64 = 2;
    /// `add` from a source whose hand-off is off: the caller should download it itself.
    pub const HANDOFF_OFF: i64 = 3;
    /// `add` of an address already downloaded, file still there; add with `again` to repeat it.
    pub const DUPLICATE: i64 = 4;

    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }

    pub fn not_found(id: TaskId) -> Self {
        Self::new(Self::NOT_FOUND, format!("no download with id {id}"))
    }
}

#[cfg(test)]
mod tests;
