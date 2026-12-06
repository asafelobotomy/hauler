//! Scheduling: starting queued downloads, driving them through the engine,
//! and reporting their progress.

use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use futures_util::FutureExt;
use hauler_engine::header::{HeaderMap, HeaderName, HeaderValue};
use hauler_engine::{self as engine, CancellationToken, Outcome, Task};
use hauler_ipc::{Event, ProgressUpdate, TaskId, TaskState};
use tracing::{error, info, warn};

use tokio::time::Instant;

use super::{HANDOFF_LANE, Inner, Manager, Running, SAVE_EVERY_TICKS, in_handoff_lane, now, stop};

/// Times in a row a server may turn a download away before it fails.
pub(super) const MAX_TURNED_AWAY: u32 = 10;

/// 30 s, then doubling, at most 5 min.
pub(super) fn turned_away_delay(times: u32) -> Duration {
    (Duration::from_secs(30) * 2u32.saturating_pow(times.saturating_sub(1).min(4))).min(Duration::from_secs(300))
}

impl Manager {
    /// Start and stop downloads until `shutdown`. Ticks once a second only
    /// while something runs, so an idle daemon uses no CPU.
    pub async fn run(self: Arc<Self>, shutdown: CancellationToken) {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            self.schedule();
            let (busy, retry_at) = {
                let inner = self.inner.lock().unwrap();
                (inner.active() > 0, inner.tasks.values().filter_map(|e| e.retry_at).min())
            };
            let retry = async {
                match retry_at {
                    Some(t) => tokio::time::sleep_until(t).await,
                    None => std::future::pending().await,
                }
            };
            // Look again when quiet hours start or end.
            let quiet = async {
                match self.until_quiet_change() {
                    Some(d) => tokio::time::sleep(d).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                _ = shutdown.cancelled() => return,
                _ = self.wake.notified() => {}
                _ = tick.tick(), if busy => self.tick(),
                _ = retry => {}
                _ = quiet => {}
            }
        }
    }

    pub(super) fn schedule(self: &Arc<Self>) {
        let mut inner = self.inner.lock().unwrap();
        if inner.shutting_down {
            return;
        }
        if !inner.network().open {
            let running: Vec<_> =
                inner.tasks.values().filter(|e| e.info.state == TaskState::Running).map(|e| e.info.id).collect();
            for id in running {
                stop(inner.tasks.get_mut(&id).unwrap(), TaskState::Waiting);
                self.changed(&inner, id);
            }
            return;
        }
        let shared_open = self.apply_quiet(&mut inner);

        // Two lanes: what people add (and the browser hands over) shares `max_active`; what apps
        // and package tools hand over runs beside it, up to HANDOFF_LANE at once, so an app
        // waiting for a 2 MB file never queues behind someone's 50 GB download.
        let lanes = [
            (
                false,
                if shared_open { inner.settings.max_active.saturating_sub(inner.active_in(false)) as usize } else { 0 },
            ),
            (true, HANDOFF_LANE.saturating_sub(inner.active_in(true)) as usize),
        ];
        let now = Instant::now();
        for (handoff, slots) in lanes {
            if slots == 0 {
                continue;
            }
            let mut ready: Vec<_> = inner
                .tasks
                .values()
                .filter(|e| e.run.is_none() && matches!(e.info.state, TaskState::Queued | TaskState::Waiting))
                .filter(|e| e.retry_at.is_none_or(|t| t <= now) && in_handoff_lane(&e.info) == handoff)
                .map(|e| (e.info.state != TaskState::Waiting, -e.info.priority, e.info.id))
                .collect();
            ready.sort();
            for (_, _, id) in ready.into_iter().take(slots) {
                self.start(&mut inner, id);
            }
        }
    }

    fn start(self: &Arc<Self>, inner: &mut Inner, id: TaskId) {
        let default_connections = inner.settings.connections;
        let (https_only, min_free) = (inner.settings.https_only, inner.settings.min_free);
        Self::cancel_when_done(inner);
        let entry = inner.tasks.get_mut(&id).unwrap();
        let cancel = CancellationToken::new();
        entry.info.state = TaskState::Running;
        entry.info.error = None;
        entry.retry_at = None;

        let mut headers = HeaderMap::new();
        for (name, value) in &entry.spec.headers {
            if let (Ok(n), Ok(v)) = (HeaderName::from_bytes(name.as_bytes()), HeaderValue::from_str(value)) {
                headers.append(n, v);
            }
        }
        let opts = engine::Options {
            connections: entry.spec.connections.unwrap_or(default_connections).into(),
            headers,
            filename: entry.spec.filename.clone(),
            checksum: entry.spec.checksum.as_deref().and_then(|c| c.parse().ok()),
            limiter: vec![entry.limiter.clone(), self.global.clone()],
            https_only: https_only || entry.spec.https_only,
            min_free,
            // An app handed it over for one exact path: an old file there is replaced.
            replace: in_handoff_lane(&entry.info),
            mirrors: entry.spec.mirrors.clone(),
            ..engine::Options::default()
        };
        let handle = tokio::spawn(self.clone().drive(
            id,
            entry.info.url.clone(),
            PathBuf::from(&entry.info.dir),
            opts,
            cancel.clone(),
        ));
        entry.run = Some(Running {
            cancel,
            progress: None,
            after_stop: TaskState::Queued,
            handle: Some(handle),
            last_received: entry.info.received,
        });
        self.changed(inner, id);
    }

    async fn drive(
        self: Arc<Self>,
        id: TaskId,
        url: String,
        dir: PathBuf,
        opts: engine::Options,
        cancel: CancellationToken,
    ) {
        // A panic would end this task silently and leave the download marked
        // running forever; report it as a failure instead.
        let attempt = self.clone().attempt(id, url, dir, opts, cancel);
        let result = AssertUnwindSafe(attempt).catch_unwind().await.unwrap_or_else(|panic| {
            let msg = panic
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "panic".into());
            error!("[HAULER-004] download {id} crashed: {msg}");
            Err(std::io::Error::other(format!("internal error: {msg}")).into())
        });
        self.on_finished(id, result);
        self.after_finished(id);
    }

    async fn attempt(
        self: Arc<Self>,
        id: TaskId,
        url: String,
        dir: PathBuf,
        mut opts: engine::Options,
        cancel: CancellationToken,
    ) -> engine::Result<Outcome> {
        loop {
            let prepared = tokio::select! {
                _ = cancel.cancelled() => break Ok(Outcome::Paused),
                r = engine::prepare(self.client(), &url, &dir, opts.clone()) => r,
            };
            let task = match prepared {
                Ok(t) => t,
                Err(e) => break Err(e),
            };
            self.on_prepared(id, &task);
            match task.run(cancel.clone()).await {
                Err(engine::Error::Changed) if !opts.restart => {
                    info!("download {id}: file changed on the server; starting over");
                    opts.restart = true;
                }
                r => break r,
            }
        }
    }

    fn on_prepared(&self, id: TaskId, task: &Task) {
        let mut inner = self.inner.lock().unwrap();
        let Some(entry) = inner.tasks.get_mut(&id) else { return };
        let name = task.target().file_name().map(|n| n.to_string_lossy().into_owned());
        entry.info.name = name.clone();
        entry.spec.filename = name;
        entry.info.size = task.size();
        entry.info.resumable = Some(task.resumable());
        entry.info.received = task.resumed_bytes();
        if let Some(run) = entry.run.as_mut() {
            run.progress = Some(task.progress());
            run.last_received = entry.info.received;
        }
        self.changed(&inner, id);
    }

    pub(super) fn on_finished(&self, id: TaskId, result: engine::Result<Outcome>) {
        let mut inner = self.inner.lock().unwrap();
        let scrub = inner.settings.scrub_headers;
        let Some(entry) = inner.tasks.get_mut(&id) else { return };
        let Some(run) = entry.run.take() else { return };
        if let Some(p) = &run.progress {
            entry.info.received = p.received.load(Ordering::Relaxed);
        }
        entry.info.speed = 0;
        entry.info.connections = 0;
        match result {
            Ok(Outcome::Completed(path)) => {
                entry.turned_away = 0;
                entry.info.state = TaskState::Completed;
                entry.info.finished_at = Some(now());
                entry.info.name = path.file_name().map(|n| n.to_string_lossy().into_owned());
                if let Some(size) = entry.info.size {
                    entry.info.received = size;
                }
                if scrub {
                    self.scrub(entry);
                }
            }
            Ok(Outcome::Paused) => entry.info.state = run.after_stop,
            Err(_) if run.cancel.is_cancelled() => entry.info.state = run.after_stop,
            // A host that caps downloads per client sent this one away: free
            // the slot and ask again later, as other downloads finish.
            Err(e) if e.is_turned_away() && entry.turned_away < MAX_TURNED_AWAY => {
                entry.turned_away += 1;
                let delay = turned_away_delay(entry.turned_away);
                info!("download {id}: {e}; trying again in {} s", delay.as_secs());
                entry.info.state = TaskState::Queued;
                entry.info.error = Some(format!("{e}; trying again in {} s", delay.as_secs()));
                entry.retry_at = Some(Instant::now() + delay);
            }
            Err(e) if e.needs_login() => {
                info!("download {id}: the server asks for a login");
                entry.info.state = TaskState::Failed;
                entry.info.needs_login = true;
                entry.info.error = Some("the server asks for a user name and password".into());
                entry.info.finished_at = Some(now());
            }
            Err(e) => {
                warn!("[HAULER-005] download {id} failed: {e}");
                entry.info.state = TaskState::Failed;
                entry.info.error = Some(e.to_string());
                entry.info.finished_at = Some(now());
            }
        }
        self.changed(&inner, id);
        drop(inner);
        self.prune_history();
        self.wake.notify_one();
    }

    fn tick(&self) {
        self.check_silent();
        let mut inner = self.inner.lock().unwrap();
        inner.ticks += 1;
        let save = inner.ticks.is_multiple_of(SAVE_EVERY_TICKS);
        let mut updates = Vec::new();
        for entry in inner.tasks.values_mut() {
            let Some(run) = entry.run.as_mut() else { continue };
            let Some(p) = &run.progress else { continue };
            let received = p.received.load(Ordering::Relaxed);
            let delta = received.saturating_sub(run.last_received);
            run.last_received = received;
            entry.info.speed = (entry.info.speed + delta) / 2;
            entry.info.received = received;
            entry.info.connections = p.connections.load(Ordering::Relaxed) as u32;
            updates.push(ProgressUpdate {
                id: entry.info.id,
                received,
                speed: entry.info.speed,
                connections: entry.info.connections,
            });
        }
        drop(inner);
        if updates.is_empty() {
            return;
        }
        if save {
            let rows: Vec<_> = updates.iter().map(|u| (u.id, u.received)).collect();
            if let Err(e) = self.store.update_received(&rows) {
                warn!("[HAULER-001] could not save progress: {e}");
            }
        }
        self.emit(Event::Progress { updates });
    }

    /// Stop every download, keeping them queued for the next start.
    pub async fn shutdown(&self) {
        let handles: Vec<_> = {
            let mut inner = self.inner.lock().unwrap();
            inner.shutting_down = true;
            inner
                .tasks
                .values_mut()
                .filter_map(|e| {
                    let run = e.run.as_mut()?;
                    run.after_stop = TaskState::Queued;
                    run.cancel.cancel();
                    run.handle.take()
                })
                .collect()
        };
        info!("stopping {} downloads", handles.len());
        let all = futures_util::future::join_all(handles);
        if tokio::time::timeout(Duration::from_secs(10), all).await.is_err() {
            warn!("[HAULER-006] some downloads did not stop within 10 s");
        }
    }
}
