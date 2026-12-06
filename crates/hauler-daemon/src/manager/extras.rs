//! What a download manager does around the downloads themselves: sorting new ones into
//! folders by type, spotting ones already downloaded, new addresses for expired links, and
//! quiet hours.

use std::path::{Path, PathBuf};
use std::time::Duration;

use hauler_engine as engine;
use hauler_ipc::{RpcError, Settings, TaskId, TaskInfo, TaskState};

use super::{Entry, Inner, Manager, check_url, in_handoff_lane, stop, xdg_dir};

impl Entry {
    /// Where the finished file is.
    pub(super) fn path(&self) -> PathBuf {
        Path::new(&self.info.dir).join(self.info.name.as_deref().unwrap_or_default())
    }
}

impl Manager {
    /// A finished download of `url` whose file is still there, if any. Asking for another name
    /// (`name`) asks for another copy, so only one saved under that name counts.
    pub(super) fn already_downloaded<'a>(&self, inner: &'a Inner, url: &str, name: Option<&str>) -> Option<&'a Entry> {
        let same = |e: &&Entry| e.info.state == TaskState::Completed && e.info.url == url;
        inner.tasks.values().filter(same).find(|e| {
            e.info.name.is_some()
                && name.is_none_or(|n| e.info.name.as_deref() == Some(engine::sanitize_filename(n).as_str()))
                && std::fs::metadata(e.path()).is_ok_and(|m| m.is_file() && e.info.size.is_none_or(|s| s == m.len()))
        })
    }

    /// Give a download a new address, for a link that expired, and carry on: the bytes already
    /// here are kept when the new address serves a file of the same size (and ETag, when both
    /// have one).
    pub fn relink(&self, id: TaskId, url: &str) -> Result<TaskInfo, RpcError> {
        if super::is_tracked(id) {
            return Err(self.refuse_tracked(id));
        }
        let url = check_url(url).map_err(|m| RpcError::new(RpcError::INVALID_PARAMS, m))?;
        let mut inner = self.inner.lock().unwrap();
        let entry = inner.tasks.get_mut(&id).ok_or_else(|| RpcError::not_found(id))?;
        match entry.info.state {
            TaskState::Completed => return Err(RpcError::new(RpcError::INVALID_STATE, "download already completed")),
            // It restarts from the new address once the engine has let go of the old one.
            TaskState::Running => stop(entry, TaskState::Queued),
            // A new address means "carry on from there".
            TaskState::Failed | TaskState::Paused => {
                entry.info.state = TaskState::Queued;
                entry.info.finished_at = None;
                if let Some(run) = entry.run.as_mut() {
                    run.after_stop = TaskState::Queued;
                }
            }
            _ => {}
        }
        entry.info.url = url.to_string();
        entry.info.error = None;
        entry.turned_away = 0;
        entry.retry_at = None;
        let info = entry.info.clone();
        self.changed(&inner, id);
        drop(inner);
        self.wake.notify_one();
        Ok(info)
    }

    /// Whether quiet hours are on now.
    pub(super) fn quiet_now(&self, s: &Settings) -> bool {
        hauler_ipc::parse_quiet_hours(&s.quiet_hours).is_some_and(|(a, b)| in_window(local_minute(), a, b))
    }

    /// Follow quiet hours: hold what people add when the quiet limit is 0, and set the limit.
    /// Answers whether the shared lane may start downloads.
    pub(super) fn apply_quiet(&self, inner: &mut Inner) -> bool {
        let quiet = self.quiet_now(&inner.settings);
        if quiet != inner.quiet {
            inner.quiet = quiet;
            self.global.set_rate(inner.effective_limit());
            self.emit(hauler_ipc::Event::Network { network: inner.network() });
        }
        let hold = quiet && inner.settings.quiet_limit == 0;
        if hold {
            let running: Vec<_> = inner
                .tasks
                .values()
                .filter(|e| e.info.state == TaskState::Running && !in_handoff_lane(&e.info))
                .map(|e| e.info.id)
                .collect();
            for id in running {
                stop(inner.tasks.get_mut(&id).unwrap(), TaskState::Waiting);
                self.changed(inner, id);
            }
        }
        !hold
    }

    /// How long until quiet hours start or end, so the queue looks again then.
    pub(super) fn until_quiet_change(&self) -> Option<Duration> {
        let s = self.inner.lock().unwrap().settings.quiet_hours.clone();
        let (a, b) = hauler_ipc::parse_quiet_hours(&s)?;
        let now = local_minute();
        let next = [a, b].into_iter().map(|t| (t + 24 * 60 - now - 1) % (24 * 60) + 1).min()?;
        Some(Duration::from_secs(u64::from(next) * 60 - u64::from(local_second())))
    }
}

impl Inner {
    /// The limit across all downloads right now.
    pub(super) fn effective_limit(&self) -> u64 {
        let s = &self.settings;
        match (self.quiet && s.quiet_limit > 0, s.global_limit) {
            (true, 0) => s.quiet_limit,
            (true, g) => g.min(s.quiet_limit),
            (false, g) => g,
        }
    }
}

/// Whether minute `m` of the day is in `[start, end)`, which may run past midnight.
pub(super) fn in_window(m: u32, start: u32, end: u32) -> bool {
    if start < end { (start..end).contains(&m) } else { m >= start || m < end }
}

fn local_tm() -> libc::tm {
    // SAFETY: time(NULL) and localtime_r with valid pointers have no other preconditions; a
    // zeroed tm is a valid value to write into.
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        tm
    }
}

fn local_minute() -> u32 {
    let tm = local_tm();
    (tm.tm_hour * 60 + tm.tm_min).clamp(0, 24 * 60 - 1) as u32
}

fn local_second() -> u32 {
    local_tm().tm_sec.clamp(0, 59) as u32
}

/// The folder for a new download by its type: Videos, Music, Pictures or Documents (as the
/// user's XDG folders name them, when they exist), else `fallback`.
pub fn category_dir(filename: Option<&str>, url: &engine::Url, fallback: &str) -> String {
    let name = filename.map(str::to_owned).or_else(|| url.path_segments()?.next_back().map(str::to_owned));
    let ext = name.as_deref().and_then(|n| n.rsplit_once('.')).map(|(_, e)| e.to_ascii_lowercase());
    let key = match ext.as_deref() {
        Some("mp4" | "mkv" | "webm" | "avi" | "mov" | "m4v" | "wmv" | "flv" | "mpg" | "mpeg" | "ts") => "VIDEOS",
        Some("mp3" | "flac" | "ogg" | "opus" | "m4a" | "wav" | "aac" | "wma" | "alac") => "MUSIC",
        Some("jpg" | "jpeg" | "png" | "gif" | "webp" | "avif" | "heic" | "svg" | "bmp" | "tif" | "tiff") => "PICTURES",
        Some(
            "pdf" | "epub" | "odt" | "ods" | "odp" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md",
        ) => "DOCUMENTS",
        _ => return fallback.to_owned(),
    };
    match xdg_dir(key) {
        Some(d) if d.is_dir() => d.to_string_lossy().into_owned(),
        _ => fallback.to_owned(),
    }
}
