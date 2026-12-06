//! Tracked downloads: ones another program fetches (qbittorrent-nox for uQbit, yt-dlp for
//! AV Morning Star, git for kyko). The app registers each with `track`, reports progress with
//! `track_update`, and gets back what someone asked for in hauler: pause, resume or cancel.
//!
//! They live only in memory, under negative ids, so the queue never sees them; after a daemon
//! restart the app's next update answers "not found" and it registers the download again.

use std::time::Duration;

use hauler_ipc::{
    Event, Handoff, RpcError, TaskId, TaskInfo, TaskState, TrackAction, TrackParams, TrackReply, TrackUpdate,
};
use tokio::time::Instant;

use super::{Inner, Manager, now};

/// A running tracked download whose app has said nothing for this long is marked failed.
pub(super) const SILENT_AFTER: Duration = Duration::from_secs(90);

pub(super) struct Tracked {
    pub info: TaskInfo,
    key: Option<String>,
    /// Asked in hauler, not yet passed to the app.
    action: Option<TrackAction>,
    seen: Instant,
}

/// Whether an id belongs to a tracked download.
pub fn is_tracked(id: TaskId) -> bool {
    id < 0
}

fn invalid(m: impl Into<String>) -> RpcError {
    RpcError::new(RpcError::INVALID_PARAMS, m.into())
}

fn not_here(info: &TaskInfo) -> RpcError {
    let via = info.via.as_deref().unwrap_or("another program");
    RpcError::new(RpcError::INVALID_STATE, format!("{via} fetches this download; hauler only lists it"))
}

impl Manager {
    pub fn track(&self, p: TrackParams) -> Result<TaskInfo, RpcError> {
        for (what, v) in [("source", &p.source), ("via", &p.via)] {
            if !hauler_ipc::is_source(v) {
                return Err(invalid(format!("{what} {v:?} is not a name (a-z, 0-9, . _ -)")));
            }
        }
        if p.url.is_empty() || p.url.len() > 8192 || p.url.chars().any(char::is_control) {
            return Err(invalid("url must be one line of text"));
        }
        if !std::path::Path::new(&p.dir).is_absolute() {
            return Err(invalid(format!("{} is not an absolute folder", p.dir)));
        }
        let mut inner = self.inner.lock().unwrap();
        if inner.settings.handoff_for(&p.source) == Handoff::Off {
            return Err(RpcError::new(RpcError::HANDOFF_OFF, format!("hand-off is off for {} downloads", p.source)));
        }
        if let Some(key) = &p.key
            && let Some(t) = inner
                .tracked
                .values_mut()
                .find(|t| t.info.source.as_deref() == Some(&p.source) && t.key.as_ref() == Some(key))
        {
            t.seen = Instant::now();
            return Ok(t.info.clone());
        }
        inner.next_tracked -= 1;
        let info = TaskInfo {
            id: inner.next_tracked,
            url: p.url,
            dir: p.dir,
            name: p.name.map(|n| hauler_engine::sanitize_filename(&n)).filter(|n| !n.is_empty()),
            state: TaskState::Running,
            size: p.size,
            received: 0,
            speed: 0,
            connections: 0,
            limit: 0,
            priority: 0,
            resumable: Some(true),
            error: None,
            added_at: now(),
            finished_at: None,
            has_headers: false,
            scan: None,
            source: Some(p.source),
            mirrors: Vec::new(),
            extracted: None,
            needs_login: false,
            via: Some(p.via),
        };
        inner.tracked.insert(info.id, Tracked { info: info.clone(), key: p.key, action: None, seen: Instant::now() });
        drop(inner);
        self.emit(Event::TaskAdded { task: info.clone() });
        Ok(info)
    }

    pub fn track_update(&self, u: TrackUpdate) -> Result<TrackReply, RpcError> {
        let mut inner = self.inner.lock().unwrap();
        // Removed in hauler while it ran: the app hears "cancel" once, then "not found".
        if let Some(action) = inner.dropped.remove(&u.id) {
            return Ok(TrackReply { action: Some(action) });
        }
        let t = inner.tracked.get_mut(&u.id).ok_or_else(|| RpcError::not_found(u.id))?;
        t.seen = Instant::now();
        let info = &mut t.info;
        let was = info.state;
        info.state = match u.state {
            TaskState::Queued | TaskState::Waiting => TaskState::Queued,
            s => s,
        };
        if let Some(v) = u.received {
            info.received = v;
        }
        if u.size.is_some() {
            info.size = u.size;
        }
        info.speed = if info.state == TaskState::Running { u.speed.unwrap_or(info.speed) } else { 0 };
        if let Some(n) = u.name.map(|n| hauler_engine::sanitize_filename(&n)).filter(|n| !n.is_empty()) {
            info.name = Some(n);
        }
        info.error = if info.state == TaskState::Failed { u.error.or(Some("failed".into())) } else { None };
        if info.state.is_finished() && !was.is_finished() {
            info.finished_at = Some(now());
        } else if !info.state.is_finished() {
            info.finished_at = None;
        }
        // A pause asked for and done (or a resume) needs saying no more.
        let action = match (t.action.take(), info.state) {
            (Some(TrackAction::Pause), TaskState::Paused) | (Some(TrackAction::Resume), TaskState::Running) => None,
            (a, _) => a,
        };
        let task = info.clone();
        drop(inner);
        self.emit(Event::TaskUpdated { task });
        Ok(TrackReply { action })
    }

    pub fn untrack(&self, id: TaskId) -> Result<(), RpcError> {
        let mut inner = self.inner.lock().unwrap();
        inner.dropped.remove(&id);
        inner.tracked.remove(&id).ok_or_else(|| RpcError::not_found(id))?;
        drop(inner);
        self.emit(Event::TaskRemoved { id });
        Ok(())
    }

    /// Pause, resume or remove from hauler's side: asked of the app at its next update.
    pub(super) fn ask_tracked(&self, id: TaskId, action: TrackAction) -> Result<TaskInfo, RpcError> {
        let mut inner = self.inner.lock().unwrap();
        let t = inner.tracked.get_mut(&id).ok_or_else(|| RpcError::not_found(id))?;
        let state = t.info.state;
        let fits = match action {
            TrackAction::Pause => matches!(state, TaskState::Running | TaskState::Queued),
            TrackAction::Resume => matches!(state, TaskState::Paused | TaskState::Failed),
            TrackAction::Cancel => true,
        };
        if !fits {
            if action == TrackAction::Pause && state == TaskState::Paused {
                return Ok(t.info.clone());
            }
            return Err(RpcError::new(
                RpcError::INVALID_STATE,
                format!("cannot do that to a {} download", state.as_str()),
            ));
        }
        t.action = Some(action);
        Ok(t.info.clone())
    }

    /// `remove` for a tracked download: gone from the list now; if it still runs, its app
    /// hears "cancel" at its next update.
    pub(super) fn remove_tracked(&self, id: TaskId) -> Result<(), RpcError> {
        let mut inner = self.inner.lock().unwrap();
        let t = inner.tracked.remove(&id).ok_or_else(|| RpcError::not_found(id))?;
        if !t.info.state.is_finished() {
            inner.dropped.insert(id, TrackAction::Cancel);
        }
        drop(inner);
        self.emit(Event::TaskRemoved { id });
        Ok(())
    }

    pub(super) fn get_tracked(&self, id: TaskId) -> Result<TaskInfo, RpcError> {
        let inner = self.inner.lock().unwrap();
        inner.tracked.get(&id).map(|t| t.info.clone()).ok_or_else(|| RpcError::not_found(id))
    }

    /// For operations that only make sense for hauler's own downloads.
    pub(super) fn refuse_tracked(&self, id: TaskId) -> RpcError {
        match self.get_tracked(id) {
            Ok(info) => not_here(&info),
            Err(e) => e,
        }
    }

    /// Once a tick: a running download whose app went quiet is marked failed.
    pub(super) fn check_silent(&self) {
        let mut inner = self.inner.lock().unwrap();
        let mut gone = Vec::new();
        for t in inner.tracked.values_mut() {
            if !t.info.state.is_finished() && t.seen.elapsed() > SILENT_AFTER {
                t.info.state = TaskState::Failed;
                t.info.speed = 0;
                t.info.error = Some("the app stopped reporting on it".into());
                t.info.finished_at = Some(now());
                gone.push(t.info.clone());
            }
        }
        drop(inner);
        for task in gone {
            self.emit(Event::TaskUpdated { task });
        }
    }
}

impl Inner {
    pub(super) fn tracked_infos(&self) -> impl Iterator<Item = &TaskInfo> {
        self.tracked.values().map(|t| &t.info)
    }
}
