//! Keeps Hauler's browser extension in step with the "From the browser" setting: switching it on
//! puts the managed extension into the browsers, switching it off takes it out again.
//!
//! The machine-wide part needs root, so it goes through pkexec and `/usr/lib/hauler/browser-sync`
//! (polkit action `io.github.asafelobotomy.hauler.browser`, allowed without a password for
//! administrators, since all it can do is install or remove Hauler's own extension). The per-user
//! part (`hauler browser connect`) runs as the user. Only a change of the setting acts, so an
//! upgrade never adds the extension by itself.
//!
//! `HAULER_BROWSER_SYNC` replaces `pkexec /usr/lib/hauler/browser-sync` for tests.

use std::path::PathBuf;

use hauler_ipc::Handoff;
use tokio::process::Command;
use tracing::{info, warn};

const HELPER: &str = "/usr/lib/hauler/browser-sync";

/// Whether the setting wants the extension in the browsers.
pub fn wanted(mode: Handoff) -> bool {
    mode != Handoff::Off
}

/// Installs (`on`) or removes the extension. The error is a sentence for a notification.
pub async fn sync(on: bool) -> Result<(), String> {
    let word = if on { "on" } else { "off" };
    let mut root = match std::env::var("HAULER_BROWSER_SYNC") {
        Ok(program) => Command::new(program),
        Err(_) => {
            let mut c = Command::new("pkexec");
            c.arg(HELPER);
            c
        }
    };
    let out = root.arg(word).kill_on_drop(true).output().await.map_err(|e| format!("can't run pkexec: {e}"))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        warn!(code = ?out.status.code(), %why, "[HAULER-015] browser-sync {word} failed");
        return Err(match out.status.code() {
            Some(126 | 127) => "the system didn't allow it".into(),
            _ if why.is_empty() => format!("browser-sync stopped with {}", out.status),
            _ => why,
        });
    }
    // Brave, Vivaldi and Edge only find the native helper in the user's own folders.
    let user = Command::new(cli()).args(["browser", if on { "connect" } else { "disconnect" }]).output().await;
    if let Err(e) = user {
        warn!("[HAULER-015] hauler browser connect: {e}");
    }
    info!("browser extension {}", if on { "installed" } else { "removed" });
    Ok(())
}

/// The `hauler` command next to this `haulerd`.
fn cli() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("hauler")))
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from("hauler"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mode_but_off_wants_the_extension() {
        assert!(!wanted(Handoff::Off));
        assert!(wanted(Handoff::Headless) && wanted(Handoff::Window) && wanted(Handoff::Ask));
    }

    #[tokio::test]
    async fn the_helper_gets_on_or_off_and_its_failure_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log");
        let script = dir.path().join("sync");
        std::fs::write(&script, format!("#!/bin/sh\necho \"$1\" >> {}\n[ \"$1\" = on ]\n", log.display())).unwrap();
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        // SAFETY: this is the only test in the crate that reads or sets this variable.
        unsafe { std::env::set_var("HAULER_BROWSER_SYNC", &script) };
        assert_eq!(sync(true).await, Ok(()));
        assert!(sync(false).await.is_err());
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "on\noff\n");
    }
}
