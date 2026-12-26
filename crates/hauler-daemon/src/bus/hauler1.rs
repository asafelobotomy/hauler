//! The `org.hauler.Hauler1` interface at `/org/hauler/Hauler1`.

use std::collections::HashMap;
use std::sync::Arc;

use hauler_ipc::{AddParams, RpcError, ScanState, TaskInfo, TaskState};
use zbus::object_server::SignalEmitter;
use zbus::{OwnedVariant, Variant};

use super::aggregate;
use crate::session::Mirror;

/// At most this many entries come back from `Queue`.
pub const QUEUE_MAX: usize = 50;
/// `Recent` returns this many.
pub const RECENT_MAX: usize = 5;

pub struct Hauler1 {
    mirror: Arc<Mirror>,
}

impl Hauler1 {
    pub fn new(mirror: Arc<Mirror>) -> Self {
        Self { mirror }
    }
}

/// Map a queue error onto a D-Bus error: bad input is `InvalidArgs`.
pub(super) fn to_fdo(e: RpcError) -> zbus::fdo::Error {
    if e.code == RpcError::INVALID_PARAMS {
        zbus::fdo::Error::InvalidArgs(e.message)
    } else {
        zbus::fdo::Error::Failed(e.message)
    }
}

/// Unfinished downloads in the order a queue view lists them: running, then
/// held for the network, queued, paused and failed; by priority, then age.
pub fn queue_order(mut tasks: Vec<TaskInfo>) -> Vec<TaskInfo> {
    let rank = |s: TaskState| match s {
        TaskState::Running => 0,
        TaskState::Waiting => 1,
        TaskState::Queued => 2,
        TaskState::Paused => 3,
        TaskState::Failed => 4,
        TaskState::Completed => 5,
    };
    tasks.retain(|t| t.state != TaskState::Completed);
    tasks.sort_by_key(|t| (rank(t.state), -i64::from(t.priority), t.id));
    tasks.truncate(QUEUE_MAX);
    tasks
}

/// The last completed downloads, newest first.
pub fn recent(mut tasks: Vec<TaskInfo>) -> Vec<TaskInfo> {
    tasks.retain(|t| t.state == TaskState::Completed);
    tasks.sort_by_key(|t| std::cmp::Reverse((t.finished_at, t.id)));
    tasks.truncate(RECENT_MAX);
    tasks
}

fn name(t: &TaskInfo) -> String {
    t.name.clone().unwrap_or_else(|| t.url.clone())
}

/// Entries keyed by their position, so the keys sort in the list's order.
fn keyed(tasks: &[TaskInfo], entry: fn(&TaskInfo) -> OwnedVariant) -> HashMap<String, OwnedVariant> {
    tasks.iter().enumerate().map(|(i, t)| (format!("{i:03}"), entry(t))).collect()
}

fn recent_entry(t: &TaskInfo) -> OwnedVariant {
    let mut m: HashMap<&str, Variant<'_>> = HashMap::new();
    m.insert("id", Variant::from(t.id.to_string()));
    m.insert("name", Variant::from(name(t)));
    m.insert("size", Variant::from(t.size.unwrap_or(t.received)));
    m.insert("finished", Variant::from(t.finished_at.unwrap_or(0)));
    m.insert("harmful", Variant::from(t.scan.as_ref().is_some_and(|r| r.state == ScanState::Threat)));
    OwnedVariant::try_from(Variant::from(m)).expect("a{sv} converts")
}

fn entry(t: &TaskInfo) -> OwnedVariant {
    let mut m: HashMap<&str, Variant<'_>> = HashMap::new();
    m.insert("id", Variant::from(t.id.to_string()));
    m.insert("name", Variant::from(name(t)));
    m.insert("state", Variant::from(t.state.as_str()));
    m.insert("received", Variant::from(t.received));
    m.insert("size", Variant::from(t.size.unwrap_or(0)));
    m.insert("speed", Variant::from(t.speed));
    // A dict of basic values always converts.
    OwnedVariant::try_from(Variant::from(m)).expect("a{sv} converts")
}

#[zbus::interface(name = "org.hauler.Hauler1")]
impl Hauler1 {
    /// Running downloads.
    #[zbus(property)]
    fn active_count(&self) -> u32 {
        aggregate(&self.mirror.list()).active
    }

    /// Downloads waiting for a slot or for the network.
    #[zbus(property)]
    fn queued_count(&self) -> u32 {
        aggregate(&self.mirror.list()).queued
    }

    /// Bytes received across running and queued downloads.
    #[zbus(property)]
    fn bytes_done(&self) -> u64 {
        aggregate(&self.mirror.list()).bytes_done
    }

    /// Their total size; 0 while any of them has an unknown size.
    #[zbus(property)]
    fn bytes_total(&self) -> u64 {
        aggregate(&self.mirror.list()).bytes_total
    }

    /// Pause every running, queued or waiting download.
    async fn pause_all(&self) -> zbus::fdo::Result<()> {
        self.mirror.pause_all().await.map(|_| ()).map_err(to_fdo)
    }

    /// Resume every paused or failed download.
    async fn resume_all(&self) -> zbus::fdo::Result<()> {
        self.mirror.resume_all().await.map(|_| ()).map_err(to_fdo)
    }

    /// Queue `url` with the default settings. The URL is checked exactly as
    /// `hauler add` has it checked: an http or https URL, else `InvalidArgs`.
    async fn add(&self, url: String) -> zbus::fdo::Result<()> {
        self.mirror.add(AddParams { url, again: true, ..Default::default() }).await.map(|_| ()).map_err(to_fdo)
    }

    /// Unfinished downloads, at most 50, keyed by their position ("000",
    /// "001", …) so the keys sort in queue order. Each is an a{sv} with `id`
    /// (s), `name` (s), `state` (s), `received` (t), `size` (t, 0 when
    /// unknown) and `speed` (t, bytes per second).
    fn queue(&self) -> HashMap<String, OwnedVariant> {
        keyed(&queue_order(self.mirror.list()), entry)
    }

    /// The last five completed downloads, newest first, keyed as in `Queue`. Each is an a{sv} with
    /// `id` (s), `name` (s), `size` (t), `finished` (x, Unix seconds) and `harmful` (b, oysterAV
    /// found a threat in it).
    fn recent(&self) -> HashMap<String, OwnedVariant> {
        keyed(&recent(self.mirror.list()), recent_entry)
    }

    /// Something a settings page shows changed outside the queue's numbers:
    /// `what` is "settings" (daemon settings saved) or "history" (a download was
    /// removed from the list, by hand or by the retention limit).
    #[zbus(signal)]
    pub async fn changed(emitter: &SignalEmitter<'_>, what: &str) -> zbus::Result<()>;

    /// A download completed (`ok`) or failed.
    #[zbus(signal)]
    pub async fn finished(emitter: &SignalEmitter<'_>, id: &str, name: &str, ok: bool) -> zbus::Result<()>;
}
