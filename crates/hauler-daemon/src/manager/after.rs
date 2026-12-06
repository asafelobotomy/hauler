//! What happens around a finished download: unpacking archives, logins a server asks for,
//! and suspending or powering off once everything is done.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use hauler_ipc::{LoginParams, RpcError, ScanState, TaskId, TaskInfo, TaskState};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use super::{Manager, in_handoff_lane, is_plain_name};
use crate::keyring;

/// How long "when done" waits, so a download added meanwhile, or a change of mind, stops it.
/// Tests shorten it with `HAULER_WHEN_DONE_GRACE_MS`.
fn grace() -> Duration {
    let ms = std::env::var("HAULER_WHEN_DONE_GRACE_MS").ok().and_then(|v| v.parse().ok());
    ms.map_or(Duration::from_secs(60), Duration::from_millis)
}

/// The folder name an archive unpacks into, or none when it is not one hauler unpacks.
pub fn archive_stem(name: &str) -> Option<&str> {
    let lower = name.to_ascii_lowercase();
    let exts = [".tar.gz", ".tar.xz", ".tar.zst", ".tar.bz2", ".tgz", ".txz", ".tbz2", ".tar", ".zip", ".7z", ".rar"];
    let ext = exts.iter().find(|e| lower.ends_with(*e))?;
    Some(&name[..name.len() - ext.len()]).filter(|s| !s.is_empty())
}

impl Manager {
    /// After a download ended: scan it when that is on, then unpack it when that is on.
    pub(super) fn after_finished(self: &Arc<Self>, id: TaskId) {
        let (scan, extract) = {
            let inner = self.inner.lock().unwrap();
            let Some(e) = inner.tasks.get(&id) else { return };
            if e.info.needs_login {
                let tried = e.spec.headers.iter().any(|(n, _)| n.eq_ignore_ascii_case("authorization"));
                let url = e.info.url.clone();
                drop(inner);
                return self.try_saved_login(id, url, tried);
            }
            if e.info.state != TaskState::Completed {
                drop(inner);
                return self.check_when_done();
            }
            let s = &inner.settings;
            (s.scan_downloads, s.extract && !in_handoff_lane(&e.info))
        };
        if scan {
            let _ = self.scan(id);
        } else if extract {
            self.extract(id);
        }
        self.check_when_done();
    }

    /// Unpack a finished archive into a new folder beside it, unless oysterAV flagged it.
    pub(super) fn extract(self: &Arc<Self>, id: TaskId) {
        let (archive, dest) = {
            let inner = self.inner.lock().unwrap();
            let Some(e) = inner.tasks.get(&id) else { return };
            let Some(name) = e.info.name.as_deref().filter(|n| is_plain_name(n)) else { return };
            let Some(stem) = archive_stem(name) else { return };
            if e.info.scan.as_ref().is_some_and(|r| r.state != ScanState::Clean) || e.info.extracted.is_some() {
                return;
            }
            let dir = Path::new(&e.info.dir);
            (dir.join(name), free_dir(dir, stem))
        };
        let m = self.clone();
        tokio::spawn(async move {
            match unpack(&archive, &dest).await {
                Ok(()) => {
                    info!("download {id} unpacked into {}", dest.display());
                    let mut inner = m.inner.lock().unwrap();
                    if let Some(e) = inner.tasks.get_mut(&id) {
                        e.info.extracted = Some(dest.to_string_lossy().into_owned());
                        m.changed(&inner, id);
                    }
                }
                Err(e) => {
                    warn!("[HAULER-012] could not unpack download {id}: {e}");
                    let _ = std::fs::remove_dir(&dest);
                }
            }
        });
    }

    /// Give the user name and password the server asked for, and carry on. With `remember`, they
    /// are kept in the keyring for this host and used by itself next time it asks.
    pub async fn login(self: &Arc<Self>, p: LoginParams) -> Result<TaskInfo, RpcError> {
        if super::is_tracked(p.id) {
            return Err(self.refuse_tracked(p.id));
        }
        if p.user.contains(':') || p.user.chars().chain(p.password.chars()).any(char::is_control) {
            return Err(RpcError::new(RpcError::INVALID_PARAMS, "a user name can't hold : or control characters"));
        }
        let pair = format!("{}:{}", p.user, p.password);
        if p.remember {
            let host = self.get(p.id)?.url;
            if let Err(e) = keyring::store(&host, &pair).await {
                warn!("[HAULER-013] could not keep the login in the keyring: {e}");
            }
        }
        self.use_login(p.id, &pair)
    }

    fn use_login(&self, id: TaskId, pair: &str) -> Result<TaskInfo, RpcError> {
        let mut inner = self.inner.lock().unwrap();
        let entry = inner.tasks.get_mut(&id).ok_or_else(|| RpcError::not_found(id))?;
        if entry.run.is_some() || entry.info.state == TaskState::Completed {
            return Err(RpcError::new(RpcError::INVALID_STATE, "only a stopped download can take a login"));
        }
        entry.spec.headers.retain(|(n, _)| !n.eq_ignore_ascii_case("authorization"));
        entry.spec.headers.push(("Authorization".into(), format!("Basic {}", base64(pair.as_bytes()))));
        entry.info.has_headers = true;
        entry.info.needs_login = false;
        entry.info.error = None;
        entry.info.finished_at = None;
        entry.info.state = TaskState::Queued;
        if let Err(e) = self.store.set_headers(id, &entry.spec.headers) {
            warn!("[HAULER-001] could not save the login of download {id}: {e}");
        }
        let info = entry.info.clone();
        self.changed(&inner, id);
        drop(inner);
        self.wake.notify_one();
        Ok(info)
    }

    /// A download the server refused for want of a login: use the one kept for its host, once.
    pub(super) fn try_saved_login(self: &Arc<Self>, id: TaskId, url: String, tried: bool) {
        if tried {
            return;
        }
        let m = self.clone();
        tokio::spawn(async move {
            if let Some(pair) = keyring::lookup(&url).await {
                info!("download {id}: using the login kept for its host");
                let _ = m.use_login(id, &pair);
            }
        });
    }

    /// Start the "when done" countdown once nothing is left to download.
    pub(super) fn check_when_done(self: &Arc<Self>) {
        let mut inner = self.inner.lock().unwrap();
        let action = inner.settings.when_done.clone();
        let busy = inner.tasks.values().any(|e| {
            e.run.is_some() || matches!(e.info.state, TaskState::Running | TaskState::Queued | TaskState::Waiting)
        });
        if action.is_empty() || busy || inner.when_done.is_some() {
            return;
        }
        let token = CancellationToken::new();
        inner.when_done = Some(token.clone());
        drop(inner);
        info!("every download is done; {action} in {} s", grace().as_secs());
        crate::notice::send(
            "Downloads finished",
            &format!("Hauler will {} in a minute. Turn it off in Hauler's settings to stay on.", wording(&action)),
        );
        let m = self.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = token.cancelled() => return,
                _ = tokio::time::sleep(grace()) => {}
            }
            let still = {
                let mut inner = m.inner.lock().unwrap();
                inner.when_done = None;
                inner.settings.when_done == action
            };
            if still {
                // Once only: the setting clears before the machine goes.
                let patch = hauler_ipc::SettingsPatch { when_done: Some(String::new()), ..Default::default() };
                let _ = m.set_settings(patch);
                run_power(&action).await;
            }
        });
    }

    /// A download started or the setting changed: no countdown.
    pub(super) fn cancel_when_done(inner: &mut super::Inner) {
        if let Some(t) = inner.when_done.take() {
            t.cancel();
        }
    }
}

fn wording(action: &str) -> &'static str {
    if action == "poweroff" { "power off the computer" } else { "suspend the computer" }
}

/// `systemctl suspend` or `poweroff` (logind lets the active session's user do both). Tests
/// put another program in `HAULER_POWER_COMMAND`.
async fn run_power(action: &str) {
    let verb = if action == "poweroff" { "poweroff" } else { "suspend" };
    let program = std::env::var("HAULER_POWER_COMMAND").unwrap_or_else(|_| "systemctl".into());
    match tokio::process::Command::new(program).arg(verb).status().await {
        Ok(s) if s.success() => info!("asked systemd to {verb}"),
        r => warn!("[HAULER-014] systemctl {verb} failed: {r:?}"),
    }
}

/// `dir/stem`, or `dir/stem (1)` and so on when that is taken.
fn free_dir(dir: &Path, stem: &str) -> PathBuf {
    let mut path = dir.join(stem);
    let mut n = 1;
    while path.exists() {
        path = dir.join(format!("{stem} ({n})"));
        n += 1;
    }
    path
}

/// bsdtar (libarchive, which pacman needs) reads every format hauler unpacks, and refuses
/// absolute paths and `..` in an archive unless told otherwise.
async fn unpack(archive: &Path, dest: &Path) -> std::io::Result<()> {
    std::fs::create_dir(dest)?;
    let out = tokio::process::Command::new("bsdtar")
        .arg("-x")
        .arg("-f")
        .arg(archive)
        .arg("-C")
        .arg(dest)
        .arg("--no-same-owner")
        .output()
        .await?;
    if !out.status.success() {
        let _ = std::fs::remove_dir_all(dest);
        return Err(std::io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_owned()));
    }
    Ok(())
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n =
            (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            out.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archives_and_basic_auth() {
        assert_eq!(archive_stem("game.tar.zst"), Some("game"));
        assert_eq!(archive_stem("Photos.ZIP"), Some("Photos"));
        assert_eq!(archive_stem("x.iso"), None);
        assert_eq!(archive_stem(".zip"), None);
        assert_eq!(base64(b"Aladdin:open sesame"), "QWxhZGRpbjpvcGVuIHNlc2FtZQ==");
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64(b""), "");
    }
}
