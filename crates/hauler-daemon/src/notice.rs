//! A plain desktop notification, for what the daemon decides by itself.

use std::collections::HashMap;

use zbus::zvariant::Variant;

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

/// Show `summary` and `body`; quietly nothing without a session bus or notification server.
pub fn send(summary: &str, body: &str) {
    let (summary, body) = (summary.to_owned(), body.to_owned());
    tokio::spawn(async move {
        let Ok(conn) = zbus::Connection::session().await else { return };
        let Ok(n) = NotificationsProxy::new(&conn).await else { return };
        let hints = HashMap::from([("desktop-entry", Variant::from("hauler"))]);
        let _ = n.notify("Hauler", 0, "hauler", &summary, &body, &[], hints, -1).await;
    });
}
