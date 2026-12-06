//! The RPC operations: adding, pausing, resuming and removing downloads,
//! limits, priorities and settings.

use std::path::Path;

use hauler_engine::header::{HeaderName, HeaderValue};
use hauler_engine::{self as engine, Checksum};
use hauler_ipc::{
    AddParams, Event, Handoff, RpcError, Segment, SegmentMap, Settings, Status, TaskId, TaskInfo, TaskState,
    TrackAction,
};
use tracing::info;

use super::extras::category_dir;
use super::{Entry, Manager, internal, is_plain_name, is_tracked, now, stop};
use crate::store::TaskSpec;

/// The URL check every way of adding a download goes through (the RPC `add`
/// the CLI and the app use, and D-Bus `Add`): an absolute http or https URL.
pub fn check_url(url: &str) -> Result<engine::Url, String> {
    let url = engine::Url::parse(url).map_err(|e| format!("bad URL: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("only http and https URLs are supported".into());
    }
    Ok(url)
}

impl Manager {
    pub fn add(&self, p: AddParams) -> Result<TaskInfo, RpcError> {
        let invalid = |m: String| RpcError::new(RpcError::INVALID_PARAMS, m);
        let url = check_url(&p.url).map_err(invalid)?;
        for (name, value) in &p.headers {
            HeaderName::from_bytes(name.as_bytes()).map_err(|e| invalid(format!("bad header name: {e}")))?;
            HeaderValue::from_str(value).map_err(|e| invalid(format!("bad header value: {e}")))?;
        }
        if let Some(c) = &p.checksum {
            c.parse::<Checksum>().map_err(|e| invalid(e.to_string()))?;
        }
        if let Some(c) = p.connections
            && !(1..=32).contains(&c)
        {
            return Err(invalid("connections must be 1 to 32".into()));
        }

        if p.mirrors.len() > 16 {
            return Err(invalid("at most 16 mirrors".into()));
        }
        let mut mirrors: Vec<String> = Vec::new();
        for m in &p.mirrors {
            let m = check_url(m).map_err(|e| invalid(format!("mirror: {e}")))?.to_string();
            if m != url.as_str() && !mirrors.contains(&m) {
                mirrors.push(m);
            }
        }
        if let Some(source) = &p.source
            && !hauler_ipc::is_source(source)
        {
            return Err(invalid(format!("{source:?} is not a source name (a-z, 0-9, . _ -)")));
        }

        let mut inner = self.inner.lock().unwrap();
        if let Some(source) = &p.source
            && inner.settings.handoff_for(source) == Handoff::Off
        {
            return Err(RpcError::new(RpcError::HANDOFF_OFF, format!("hand-off is off for {source} downloads")));
        }
        if (inner.settings.https_only || p.https_only) && url.scheme() != "https" {
            return Err(invalid("only https downloads are allowed (Settings: https only)".into()));
        }
        // What people add (and the browser hands over); apps' hand-offs keep their exact place.
        let by_person = p.source.as_deref().is_none_or(|s| s == "browser");
        if by_person
            && !p.again
            && let Some(done) = self.already_downloaded(&inner, url.as_str(), p.filename.as_deref())
        {
            // The browser's hand-off is skipped quietly: the file is already in the list.
            if p.source.is_some() {
                return Ok(done.info.clone());
            }
            return Err(RpcError::new(
                RpcError::DUPLICATE,
                format!("already downloaded as {} (download {})", done.path().display(), done.info.id),
            ));
        }
        let dir = match p.dir {
            Some(d) => d,
            None if by_person && inner.settings.categories => {
                category_dir(p.filename.as_deref(), &url, &inner.settings.download_dir)
            }
            None => inner.settings.download_dir.clone(),
        };
        let dir_path = Path::new(&dir);
        if !dir_path.is_absolute() || !dir_path.is_dir() {
            return Err(invalid(format!("{dir} is not an existing absolute directory")));
        }
        let mut info = TaskInfo {
            id: 0,
            url: url.to_string(),
            dir,
            // The requested name shows until the probe settles the real one.
            name: p.filename.as_deref().map(engine::sanitize_filename).filter(|n| !n.is_empty()),
            state: if p.paused { TaskState::Paused } else { TaskState::Queued },
            size: None,
            received: 0,
            speed: 0,
            connections: 0,
            limit: p.limit.unwrap_or(0),
            priority: p.priority.unwrap_or(0),
            resumable: None,
            error: None,
            added_at: now(),
            finished_at: None,
            has_headers: false,
            scan: None,
            source: p.source.clone(),
            mirrors: mirrors.clone(),
            extracted: None,
            needs_login: false,
            via: None,
        };
        let spec = TaskSpec {
            filename: info.name.clone(),
            headers: p.headers,
            checksum: p.checksum,
            connections: p.connections,
            https_only: p.https_only,
            mirrors,
        };
        info.id = self.store.insert(&info, &spec).map_err(internal)?;
        inner.tasks.insert(info.id, Entry::new(info.clone(), spec));
        drop(inner);
        self.emit(Event::TaskAdded { task: info.clone() });
        self.wake.notify_one();
        Ok(info)
    }

    pub fn list(&self) -> Vec<TaskInfo> {
        let inner = self.inner.lock().unwrap();
        inner.tasks.values().map(|e| e.info.clone()).chain(inner.tracked_infos().cloned()).collect()
    }

    pub fn get(&self, id: TaskId) -> Result<TaskInfo, RpcError> {
        if is_tracked(id) {
            return self.get_tracked(id);
        }
        let inner = self.inner.lock().unwrap();
        inner.tasks.get(&id).map(|e| e.info.clone()).ok_or_else(|| RpcError::not_found(id))
    }

    pub fn pause(&self, id: TaskId) -> Result<TaskInfo, RpcError> {
        if is_tracked(id) {
            return self.ask_tracked(id, TrackAction::Pause);
        }
        let mut inner = self.inner.lock().unwrap();
        let entry = inner.tasks.get_mut(&id).ok_or_else(|| RpcError::not_found(id))?;
        match entry.info.state {
            // Also when queued or waiting: one still winding down from an
            // earlier stop must come to rest paused, not back in the queue.
            TaskState::Running | TaskState::Queued | TaskState::Waiting => stop(entry, TaskState::Paused),
            TaskState::Paused => {}
            s => return Err(RpcError::new(RpcError::INVALID_STATE, format!("cannot pause a {} download", s.as_str()))),
        }
        let info = entry.info.clone();
        self.changed(&inner, id);
        Ok(info)
    }

    pub fn resume(&self, id: TaskId) -> Result<TaskInfo, RpcError> {
        if is_tracked(id) {
            return self.ask_tracked(id, TrackAction::Resume);
        }
        let mut inner = self.inner.lock().unwrap();
        let entry = inner.tasks.get_mut(&id).ok_or_else(|| RpcError::not_found(id))?;
        match entry.info.state {
            TaskState::Paused | TaskState::Failed => {
                entry.info.state = TaskState::Queued;
                entry.turned_away = 0;
                entry.retry_at = None;
                entry.info.error = None;
                entry.info.finished_at = None;
                // Still winding down from a pause: requeue instead of pausing.
                if let Some(run) = entry.run.as_mut() {
                    run.after_stop = TaskState::Queued;
                }
            }
            TaskState::Completed => {
                return Err(RpcError::new(RpcError::INVALID_STATE, "download already completed"));
            }
            _ => {}
        }
        let info = entry.info.clone();
        self.changed(&inner, id);
        drop(inner);
        self.wake.notify_one();
        Ok(info)
    }

    pub async fn remove(&self, id: TaskId, delete_files: bool) -> Result<(), RpcError> {
        // Another program's files are its own business: never deleted from here.
        if is_tracked(id) {
            return self.remove_tracked(id);
        }
        let (entry, handle) = {
            let mut inner = self.inner.lock().unwrap();
            let mut entry = inner.tasks.remove(&id).ok_or_else(|| RpcError::not_found(id))?;
            let handle = entry.run.as_mut().and_then(|r| {
                r.cancel.cancel();
                r.handle.take()
            });
            self.active.send_replace(inner.active());
            (entry, handle)
        };
        // Let the engine flush and close the file before touching it.
        if let Some(h) = handle {
            let _ = h.await;
        }
        // Only ever a single plain name inside the task's folder, and only
        // files this download made: the finished file once complete, else its
        // partial data, and nothing at all before the engine settled the name
        // (the requested name may be someone else's file).
        let made: &[&str] = match entry.info.state {
            TaskState::Completed => &[""],
            _ if entry.info.resumable.is_some() => &[".part", ".hauler"],
            _ => &[],
        };
        if delete_files && let Some(name) = entry.spec.filename.as_deref().filter(|n| is_plain_name(n)) {
            let target = Path::new(&entry.info.dir).join(name);
            for suffix in made {
                let mut p = target.clone().into_os_string();
                p.push(suffix);
                let _ = std::fs::remove_file(p);
            }
        }
        self.store.delete(id).map_err(internal)?;
        self.emit(Event::TaskRemoved { id });
        self.wake.notify_one();
        Ok(())
    }

    pub fn set_limit(&self, id: TaskId, bytes_per_sec: u64) -> Result<TaskInfo, RpcError> {
        if is_tracked(id) {
            return Err(self.refuse_tracked(id));
        }
        let mut inner = self.inner.lock().unwrap();
        let entry = inner.tasks.get_mut(&id).ok_or_else(|| RpcError::not_found(id))?;
        entry.limiter.set_rate(bytes_per_sec);
        entry.info.limit = bytes_per_sec;
        let info = entry.info.clone();
        self.changed(&inner, id);
        Ok(info)
    }

    pub fn set_priority(&self, id: TaskId, priority: i32) -> Result<TaskInfo, RpcError> {
        if is_tracked(id) {
            return Err(self.refuse_tracked(id));
        }
        let mut inner = self.inner.lock().unwrap();
        let entry = inner.tasks.get_mut(&id).ok_or_else(|| RpcError::not_found(id))?;
        entry.info.priority = priority;
        let info = entry.info.clone();
        self.changed(&inner, id);
        drop(inner);
        self.wake.notify_one();
        Ok(info)
    }

    pub fn pause_all(&self) -> u32 {
        let ids: Vec<_> = {
            let inner = self.inner.lock().unwrap();
            let active = [TaskState::Running, TaskState::Queued, TaskState::Waiting];
            let infos = inner.tasks.values().map(|e| &e.info).chain(inner.tracked_infos());
            infos.filter(|i| active.contains(&i.state)).map(|i| i.id).collect()
        };
        ids.into_iter().filter(|&id| self.pause(id).is_ok()).count() as u32
    }

    pub fn resume_all(&self) -> u32 {
        let ids: Vec<_> = {
            let inner = self.inner.lock().unwrap();
            let stopped = [TaskState::Paused, TaskState::Failed];
            let infos = inner.tasks.values().map(|e| &e.info).chain(inner.tracked_infos());
            infos.filter(|i| stopped.contains(&i.state)).map(|i| i.id).collect()
        };
        ids.into_iter().filter(|&id| self.resume(id).is_ok()).count() as u32
    }

    pub fn settings(&self) -> Settings {
        self.inner.lock().unwrap().settings.clone()
    }

    pub fn status(&self) -> Status {
        let inner = self.inner.lock().unwrap();
        let infos = || inner.tasks.values().map(|e| &e.info).chain(inner.tracked_infos());
        let count = |states: &[TaskState]| infos().filter(|i| states.contains(&i.state)).count();
        let tracked_speed: u64 = inner.tracked_infos().map(|i| i.speed).sum();
        Status {
            version: env!("CARGO_PKG_VERSION").into(),
            running: count(&[TaskState::Running]) as u32,
            queued: count(&[TaskState::Queued, TaskState::Waiting]) as u32,
            speed: inner.tasks.values().filter(|e| e.run.is_some()).map(|e| e.info.speed).sum::<u64>() + tracked_speed,
            network: inner.network(),
        }
    }

    /// The segment map: live from the engine while running, from the resume
    /// file while paused, one full segment once complete.
    pub fn segments(&self, id: TaskId) -> Result<SegmentMap, RpcError> {
        if is_tracked(id) {
            let info = self.get_tracked(id)?;
            let segments = match info.size {
                Some(s) if s > 0 => vec![Segment { start: 0, end: s, done: info.received.min(s), active: false }],
                _ => Vec::new(),
            };
            return Ok(SegmentMap { size: info.size, segments });
        }
        let (info, name, live) = {
            let inner = self.inner.lock().unwrap();
            let e = inner.tasks.get(&id).ok_or_else(|| RpcError::not_found(id))?;
            let live = e.run.as_ref().and_then(|r| r.progress.as_ref()).map(|p| p.segments());
            (e.info.clone(), e.spec.filename.clone(), live)
        };
        let size = info.size;
        let whole = |done: u64| match size {
            Some(s) if s > 0 => vec![Segment { start: 0, end: s, done: done.min(s), active: false }],
            _ => Vec::new(),
        };
        let segments = match live {
            Some(v) if !v.is_empty() => {
                v.into_iter().map(|s| Segment { start: s.start, end: s.end, done: s.done, active: s.active }).collect()
            }
            _ if info.state == TaskState::Completed => whole(size.unwrap_or(0)),
            _ => {
                let saved = name
                    .filter(|n| is_plain_name(n))
                    .map(|n| Path::new(&info.dir).join(format!("{n}.hauler")))
                    .and_then(|p| engine::ResumeState::load(&p).ok().flatten());
                match saved {
                    Some(state) => {
                        let mut v: Vec<_> = state
                            .segments
                            .iter()
                            .map(|s| Segment { start: s.start, end: s.end, done: s.written, active: false })
                            .collect();
                        v.sort_by_key(|s| s.start);
                        v
                    }
                    None => whole(info.received),
                }
            }
        };
        Ok(SegmentMap { size, segments })
    }

    /// Report connectivity from the system's network monitor.
    pub fn set_network(&self, online: bool, metered: bool) {
        let mut inner = self.inner.lock().unwrap();
        let before = inner.network();
        inner.online = online;
        inner.metered = metered;
        let after = inner.network();
        drop(inner);
        if before != after {
            info!(
                "network: online={online} metered={metered}; downloads {}",
                if after.open { "allowed" } else { "held" }
            );
            self.emit(Event::Network { network: after });
            self.wake.notify_one();
        }
    }
}
