//! The queue: which downloads run, when, and with what limits.
//!
//! All task state lives under one mutex that is never held across an await.
//! Running downloads are tokio tasks driven by the engine; they report back
//! through [`Manager::on_prepared`] and [`Manager::on_finished`].

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use hauler_engine::{self as engine, CancellationToken, Limiter, Progress};
use hauler_ipc::{Event, NetworkState, RpcError, ScanState, Settings, TaskId, TaskInfo, TaskState};
use tokio::sync::{Notify, broadcast, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tracing::{info, warn};

use crate::outside::Outside;
use crate::store::{Store, TaskSpec};

mod after;
mod extras;
mod history;
mod ops;
pub use ops::check_url;
mod scanning;
mod schedule;
mod settings;
mod tracked;
pub use tracked::is_tracked;
#[cfg(test)]
mod tests;

/// Progress is written to the database every this many ticks.
const SAVE_EVERY_TICKS: u64 = 5;

struct Entry {
    info: TaskInfo,
    spec: TaskSpec,
    limiter: Arc<Limiter>,
    run: Option<Running>,
    /// Turned away by the server this many times in a row.
    turned_away: u32,
    /// Not before then: the server turned it away and is asked again later.
    retry_at: Option<Instant>,
}

impl Entry {
    fn new(mut info: TaskInfo, spec: TaskSpec) -> Self {
        info.has_headers = !spec.headers.is_empty();
        let limiter = Limiter::new(info.limit);
        Self { info, spec, limiter, run: None, turned_away: 0, retry_at: None }
    }
}

struct Running {
    cancel: CancellationToken,
    /// Set once the engine has probed the URL.
    progress: Option<Arc<Progress>>,
    /// State to take when the engine stops on our request.
    after_stop: TaskState,
    handle: Option<JoinHandle<()>>,
    last_received: u64,
}

struct Inner {
    tasks: BTreeMap<TaskId, Entry>,
    settings: Settings,
    online: bool,
    metered: bool,
    shutting_down: bool,
    ticks: u64,
    /// Quiet hours are on.
    quiet: bool,
    /// The "when done" countdown, while it runs.
    when_done: Option<CancellationToken>,
    /// Downloads other programs fetch (negative ids).
    tracked: BTreeMap<TaskId, tracked::Tracked>,
    next_tracked: TaskId,
    /// Tracked downloads removed while running: their app hears this once.
    dropped: std::collections::HashMap<TaskId, hauler_ipc::TrackAction>,
}

impl Inner {
    fn network(&self) -> NetworkState {
        let open = self.online && !(self.metered && self.settings.pause_on_metered);
        NetworkState { online: self.online, metered: self.metered, open, quiet: self.quiet }
    }

    fn active(&self) -> u32 {
        self.tasks.values().filter(|e| e.run.is_some()).count() as u32
    }

    /// Running downloads in the hand-off lane (`true`) or the shared one.
    fn active_in(&self, handoff: bool) -> u32 {
        self.tasks.values().filter(|e| e.run.is_some() && in_handoff_lane(&e.info) == handoff).count() as u32
    }
}

/// Hand-offs from apps and package tools running at once, beside `max_active`.
pub const HANDOFF_LANE: u32 = 4;

/// Whether a download runs in the hand-off lane: handed over by an app or a package tool.
/// The browser's are what people chose to download, so they share the ordinary queue.
pub fn in_handoff_lane(info: &TaskInfo) -> bool {
    info.source.as_deref().is_some_and(|s| s != "browser")
}

pub struct Manager {
    inner: Mutex<Inner>,
    store: Store,
    /// Replaced when the proxy setting changes.
    client: Mutex<engine::Client>,
    global: Arc<Limiter>,
    events: broadcast::Sender<Event>,
    active: watch::Sender<u32>,
    wake: Notify,
    /// What haulerd can't do from inside its sandbox.
    pub(crate) outside: Outside,
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

impl Manager {
    pub fn new(store: Store, default_dir: &Path) -> anyhow::Result<Arc<Self>> {
        Self::with_outside(store, default_dir, Outside::Here)
    }

    pub(crate) fn with_outside(store: Store, default_dir: &Path, outside: Outside) -> anyhow::Result<Arc<Self>> {
        let settings = store.load_settings()?.unwrap_or_else(|| Settings::defaults(default_dir));
        // A proxy that no longer parses must not keep the daemon from starting.
        let client = engine::client_with_proxy(&settings.proxy).or_else(|e| {
            warn!("[HAULER-001] ignoring the proxy setting: {e}");
            engine::client()
        })?;

        let mut tasks = BTreeMap::new();
        for (mut info, spec) in store.load_all()? {
            // Whatever was running when the daemon stopped goes back in the queue.
            if matches!(info.state, TaskState::Running | TaskState::Waiting) {
                info.state = TaskState::Queued;
                store.update(&info, &spec)?;
            }
            // A scan that was running when the daemon stopped did not finish: ask again by hand.
            if info.scan.as_ref().is_some_and(|r| r.state == ScanState::Scanning) {
                info.scan = None;
                store.update(&info, &spec)?;
            }
            tasks.insert(info.id, Entry::new(info, spec));
        }
        info!("loaded {} downloads", tasks.len());

        let (events, _) = broadcast::channel(1024);
        let (active, _) = watch::channel(0);
        let m = Arc::new(Self {
            global: Limiter::new(settings.global_limit),
            inner: Mutex::new(Inner {
                tasks,
                settings,
                online: true,
                metered: false,
                shutting_down: false,
                ticks: 0,
                quiet: false,
                when_done: None,
                tracked: BTreeMap::new(),
                next_tracked: 0,
                dropped: Default::default(),
            }),
            store,
            client: Mutex::new(client),
            events,
            active,
            wake: Notify::new(),
            outside,
        });
        m.prune_history();
        Ok(m)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    /// Number of running downloads, for sleep inhibition.
    pub fn active_watch(&self) -> watch::Receiver<u32> {
        self.active.subscribe()
    }

    fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }

    fn save(&self, entry: &Entry) {
        if let Err(e) = self.store.update(&entry.info, &entry.spec) {
            warn!("[HAULER-001] could not save download {}: {e}", entry.info.id);
        }
    }

    /// Persist, broadcast and refresh derived state after changing an entry.
    fn changed(&self, inner: &Inner, id: TaskId) {
        if let Some(entry) = inner.tasks.get(&id) {
            self.save(entry);
            self.emit(Event::TaskUpdated { task: entry.info.clone() });
        }
        self.active.send_replace(inner.active());
    }
}

/// Ask a running download to stop; it takes `state` once the engine returns.
fn stop(entry: &mut Entry, state: TaskState) {
    if let Some(run) = entry.run.as_mut() {
        run.after_stop = state;
        run.cancel.cancel();
    }
    entry.info.state = state;
}

/// A file name with no directory parts, so joining it to a folder stays there.
fn is_plain_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!((parts.next(), parts.next()), (Some(std::path::Component::Normal(_)), None))
}

fn internal(e: impl std::fmt::Display) -> RpcError {
    RpcError::new(RpcError::INTERNAL, e.to_string())
}

impl Manager {
    /// The HTTP client, with the proxy setting as it is now.
    fn client(&self) -> engine::Client {
        self.client.lock().unwrap().clone()
    }
}
