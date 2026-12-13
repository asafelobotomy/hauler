//! Desktop notifications, for problems only. A download that runs or finishes says nothing:
//! progress lives in the window, the tray icon (with a count of running downloads) and uQ's
//! Downloads island. A notification is raised when a download fails, needs a login, or oysterAV
//! finds something in it, or when Hauler couldn't add its extension to (or take it out of) the
//! browsers after the "From the browser" setting was switched (`browser_sync`).

use std::collections::HashMap;
use std::sync::Arc;

use hauler_ipc::{Event, ScanState, TaskId, TaskInfo, TaskState};
use tokio::sync::broadcast::error::RecvError;
use tokio_util::sync::CancellationToken;
use tracing::info;
use zbus::Variant;

use crate::browser_sync;
use crate::manager::Manager;

/// The `.desktop` file the notification service uses for the icon, app name and View.
pub const DESKTOP_ENTRY: &str = "hauler";

#[zbus::proxy(
    interface = "org.freedesktop.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications"
)]
trait Notifications {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: &str,
        replaces_id: u32,
        app_icon: &str,
        summary: &str,
        body: &str,
        actions: &[&str],
        hints: HashMap<&str, Variant<'_>>,
        expire_timeout: i32,
    ) -> zbus::Result<u32>;
}

/// A problem worth a notification.
#[derive(Debug, PartialEq, Eq)]
pub enum Problem {
    Failed { name: String, error: String },
    NeedsLogin { name: String },
    Threat { name: String, what: String },
    Browser { on: bool, error: String },
}

/// What changed from `before` to `task` that the user has to hear about, if anything.
pub fn problem(before: Option<&TaskInfo>, task: &TaskInfo) -> Option<Problem> {
    let name = task.name.clone().unwrap_or_else(|| task.url.clone());
    let threat = |t: &TaskInfo| t.scan.as_ref().is_some_and(|r| r.state == ScanState::Threat);
    if threat(task) && !before.is_some_and(threat) {
        let what = task.scan.as_ref().map(|r| r.detail.as_str()).filter(|d| !d.is_empty()).unwrap_or("a threat");
        return Some(Problem::Threat { name, what: what.to_owned() });
    }
    if task.state != TaskState::Failed || before.is_some_and(|b| b.state == TaskState::Failed) {
        return None;
    }
    if task.needs_login {
        return Some(Problem::NeedsLogin { name });
    }
    Some(Problem::Failed { name, error: task.error.clone().unwrap_or_else(|| "unknown error".into()) })
}

pub async fn run(manager: Arc<Manager>, shutdown: CancellationToken) {
    let conn = match zbus::Connection::session().await {
        Ok(c) => c,
        Err(e) => return info!("no session bus, notifications off: {e}"),
    };
    let Ok(notifier) = NotificationsProxy::new(&conn).await else { return };
    let mut events = manager.subscribe();
    let mut tasks: HashMap<TaskId, TaskInfo> = manager.list().into_iter().map(|t| (t.id, t)).collect();
    let mut browser = browser_sync::wanted(manager.settings().handoff_browser);

    loop {
        let event = tokio::select! {
            _ = shutdown.cancelled() => break,
            e = events.recv() => match e {
                Ok(e) => e,
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            },
        };
        match event {
            Event::TaskAdded { task } | Event::TaskUpdated { task } => {
                let previous = tasks.insert(task.id, task.clone());
                if let Some(p) = problem(previous.as_ref(), &task) {
                    notify(&notifier, p).await;
                }
            }
            Event::TaskRemoved { id } => {
                tasks.remove(&id);
            }
            Event::Settings { settings } => {
                let wanted = browser_sync::wanted(settings.handoff_browser);
                if wanted != browser {
                    browser = wanted;
                    let notifier = notifier.clone();
                    tokio::spawn(async move {
                        if let Err(error) = browser_sync::sync(wanted).await {
                            notify(&notifier, Problem::Browser { on: wanted, error }).await;
                        }
                    });
                }
            }
            Event::Progress { .. } | Event::Network { .. } => {}
        }
    }
}

async fn notify(n: &NotificationsProxy<'_>, problem: Problem) {
    let (icon, summary, body, sound) = match problem {
        Problem::Failed { name, error } => {
            ("dialog-error", "Download failed", format!("{name}: {error}"), "dialog-error")
        }
        Problem::NeedsLogin { name } => (
            "dialog-password",
            "Download needs a login",
            format!("{name}: the server asked for a user name and password. Log in from Hauler to carry on."),
            "dialog-warning",
        ),
        Problem::Threat { name, what } => (
            "dialog-warning",
            "Download may be harmful",
            format!("{name}: oysterAV found {what}. Don't open it."),
            "uq-security-threat",
        ),
        Problem::Browser { on, error } => (
            "dialog-error",
            if on { "Couldn't add Hauler to your browsers" } else { "Couldn't take Hauler out of your browsers" },
            format!("{error}. Run `run0 hauler browser {}` to do it by hand.", if on { "install" } else { "remove" }),
            "dialog-error",
        ),
    };
    // The freedesktop category picks the notification service's sound, and uQ's sound packs
    // tell an error from a finished transfer by it.
    let hints = HashMap::from([
        ("desktop-entry", Variant::from(DESKTOP_ENTRY)),
        ("category", Variant::from("transfer.error")),
        ("sound-name", Variant::from(sound)),
    ]);
    let _ = n.notify("Hauler", 0, icon, summary, &body, &[], hints, -1).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use hauler_ipc::ScanReport;

    fn task(state: TaskState) -> TaskInfo {
        TaskInfo {
            id: 1,
            url: "https://example.org/a.iso".into(),
            dir: "/tmp".into(),
            name: Some("a.iso".into()),
            state,
            size: None,
            received: 0,
            speed: 0,
            connections: 1,
            limit: 0,
            priority: 0,
            resumable: None,
            error: None,
            added_at: 0,
            finished_at: None,
            has_headers: false,
            scan: None,
            source: None,
            mirrors: Vec::new(),
            extracted: None,
            needs_login: false,
            via: None,
        }
    }

    #[test]
    fn running_and_finished_downloads_are_quiet() {
        let queued = task(TaskState::Queued);
        assert_eq!(problem(None, &task(TaskState::Running)), None);
        assert_eq!(problem(Some(&queued), &task(TaskState::Running)), None);
        assert_eq!(problem(Some(&task(TaskState::Running)), &task(TaskState::Completed)), None);
        assert_eq!(problem(Some(&task(TaskState::Running)), &task(TaskState::Paused)), None);
    }

    #[test]
    fn a_failure_is_heard_once() {
        let mut failed = task(TaskState::Failed);
        failed.error = Some("404".into());
        let p = problem(Some(&task(TaskState::Running)), &failed);
        assert_eq!(p, Some(Problem::Failed { name: "a.iso".into(), error: "404".into() }));
        assert_eq!(problem(Some(&failed), &failed), None);
    }

    #[test]
    fn a_login_and_a_threat_are_heard() {
        let mut login = task(TaskState::Failed);
        login.needs_login = true;
        assert_eq!(
            problem(Some(&task(TaskState::Running)), &login),
            Some(Problem::NeedsLogin { name: "a.iso".into() })
        );
        let done = task(TaskState::Completed);
        let mut bad = done.clone();
        bad.scan = Some(ScanReport { state: ScanState::Threat, detail: "Eicar".into(), at: 0 });
        assert_eq!(problem(Some(&done), &bad), Some(Problem::Threat { name: "a.iso".into(), what: "Eicar".into() }));
        assert_eq!(problem(Some(&bad), &bad), None);
    }
}
