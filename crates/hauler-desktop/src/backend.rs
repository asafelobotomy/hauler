//! The QML-facing `Backend` object. It is a thin bridge: QML calls
//! invokables, which queue commands to a tokio thread that talks to haulerd;
//! daemon events come back as signals carrying JSON. All state lives in the
//! daemon, so the UI can close and reopen at any time.

use std::pin::Pin;
use std::time::Duration;

use cxx_qt::{CxxQtThread, CxxQtType, Threading};
use cxx_qt_lib::QString;
use hauler_ipc::{
    AddParams, Client, ClientError, Event, Events, Settings, SettingsPatch, TaskId, default_download_dir,
};
use tokio::sync::mpsc;

use crate::daemon::spawn_daemon;

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    #[auto_cxx_name]
    unsafe extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qproperty(bool, connected)]
        #[qproperty(QString, settings_json)]
        #[qproperty(QString, network_json)]
        /// Development aid: `$HAULER_DESKTOP_DEMO`, a path prefix for screenshots.
        #[qproperty(QString, demo_prefix)]
        /// http(s) links from the command line, one per line.
        #[qproperty(QString, initial_urls)]
        /// Started with `--minimized`: stay in the tray until asked.
        #[qproperty(bool, start_hidden)]
        type Backend = super::BackendRust;

        /// `params_json` is an `AddParams` object.
        #[qinvokable]
        fn add(self: &Backend, params_json: &QString);
        #[qinvokable]
        fn pause(self: &Backend, id: i64);
        #[qinvokable]
        fn resume(self: &Backend, id: i64);
        #[qinvokable]
        fn remove(self: &Backend, id: i64, delete_files: bool);
        #[qinvokable]
        fn set_limit(self: &Backend, id: i64, bytes_per_sec: f64);
        #[qinvokable]
        fn set_priority(self: &Backend, id: i64, priority: i32);
        /// A new address for a download whose link expired; what was downloaded is kept.
        #[qinvokable]
        fn relink(self: &Backend, id: i64, url: &QString);
        /// The login a server asked for; `remember` keeps it in the keyring.
        #[qinvokable]
        fn login(self: &Backend, id: i64, user: &QString, password: &QString, remember: bool);
        /// Have oysterAV scan a completed download's file; the verdict comes back with the task.
        #[qinvokable]
        fn scan(self: &Backend, id: i64);
        #[qinvokable]
        fn pause_all(self: &Backend);
        #[qinvokable]
        fn resume_all(self: &Backend);
        /// `patch_json` is a `SettingsPatch` object.
        #[qinvokable]
        fn save_settings(self: &Backend, patch_json: &QString);
        /// The `Settings` a new Hauler starts with, for marking the ones that were changed.
        #[qinvokable]
        fn default_settings(self: &Backend) -> QString;
        /// Whether uQ marks changed settings (its one switch for every app); on without uQ.
        #[qinvokable]
        fn highlight_changed(self: &Backend) -> bool;
        /// Answered by `segments`.
        #[qinvokable]
        fn request_segments(self: &Backend, id: i64);
        /// Save the window as a PNG (development aid).
        #[qinvokable]
        fn grab_window(self: &Backend, path: &QString) -> bool;
        /// A themed icon name for a file, from its MIME type.
        #[qinvokable]
        fn icon_for_file(self: &Backend, name: &QString) -> QString;
        #[qinvokable]
        fn copy_text(self: &Backend, text: &QString);
        /// A file URL of Hauler's tray mark drawn in `colour` (`#rrggbb`), with a badge of
        /// `count` running downloads in `accent`, or "".
        #[qinvokable]
        fn tray_icon(self: &Backend, colour: &QString, accent: &QString, count: i32) -> QString;
        /// Whether a tray is up to take Hauler's icon (see `cpp/app.cpp`).
        #[qinvokable]
        fn tray_host_ready(self: &Backend) -> bool;

        /// The full task list, after (re)connecting.
        #[qsignal]
        fn tasks_reset(self: Pin<&mut Backend>, json: QString);
        #[qsignal]
        fn task_changed(self: Pin<&mut Backend>, json: QString);
        #[qsignal]
        fn task_removed(self: Pin<&mut Backend>, id: i64);
        #[qsignal]
        fn progress(self: Pin<&mut Backend>, json: QString);
        #[qsignal]
        fn segments(self: Pin<&mut Backend>, id: i64, json: QString);
        #[qsignal]
        fn failed(self: Pin<&mut Backend>, message: QString);
        /// An add was refused because the file was downloaded before; `params_json` is that
        /// add, for asking again with `again` set.
        #[qsignal]
        fn duplicate(self: Pin<&mut Backend>, message: QString, params_json: QString);
        /// Hauler was launched again: show the window, and offer `urls`
        /// (one per line) for adding when there are any.
        #[qsignal]
        fn launched_again(self: Pin<&mut Backend>, urls: QString);
    }

    impl cxx_qt::Threading for Backend {}
    impl cxx_qt::Initialize for Backend {}
}

pub use qobject::Backend;

#[derive(Default)]
pub struct BackendRust {
    connected: bool,
    settings_json: QString,
    network_json: QString,
    demo_prefix: QString,
    start_hidden: bool,
    initial_urls: QString,
    commands: Option<mpsc::UnboundedSender<Command>>,
}

#[derive(Debug)]
enum Command {
    Add(AddParams),
    Pause(TaskId),
    Resume(TaskId),
    Remove(TaskId, bool),
    Limit(TaskId, u64),
    Priority(TaskId, i32),
    Relink(TaskId, String),
    Login(hauler_ipc::LoginParams),
    Scan(TaskId),
    PauseAll,
    ResumeAll,
    Settings(SettingsPatch),
    Segments(TaskId),
}

impl cxx_qt::Initialize for Backend {
    fn initialize(mut self: Pin<&mut Self>) {
        let (tx, rx) = mpsc::unbounded_channel();
        self.as_mut().rust_mut().commands = Some(tx);
        if std::env::args().any(|a| a == "--minimized") {
            self.as_mut().set_start_hidden(true);
        }
        let urls = crate::single::links(std::env::args().skip(1));
        if !urls.is_empty() {
            self.as_mut().set_initial_urls(QString::from(&urls.join("\n")));
        }
        if let Ok(prefix) = std::env::var("HAULER_DESKTOP_DEMO") {
            self.as_mut().set_demo_prefix(QString::from(&prefix));
        }
        let qt = self.qt_thread();
        let later = qt.clone();
        crate::single::serve(move |urls| on_qt(&later, move |b| b.launched_again(QString::from(&urls))));
        std::thread::Builder::new()
            .name("hauler-ipc".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
                runtime.block_on(worker(qt, rx));
            })
            .expect("spawning the IPC thread");
    }
}

impl Backend {
    fn send(&self, cmd: Command) {
        if let Some(tx) = &self.rust().commands {
            let _ = tx.send(cmd);
        }
    }

    fn add(&self, params_json: &QString) {
        match serde_json::from_str::<AddParams>(&params_json.to_string()) {
            Ok(p) => self.send(Command::Add(p)),
            Err(e) => tracing::warn!("[HAULER-014] bad add parameters from QML: {e}"),
        }
    }

    fn pause(&self, id: i64) {
        self.send(Command::Pause(id));
    }

    fn resume(&self, id: i64) {
        self.send(Command::Resume(id));
    }

    fn remove(&self, id: i64, delete_files: bool) {
        self.send(Command::Remove(id, delete_files));
    }

    fn set_limit(&self, id: i64, bytes_per_sec: f64) {
        self.send(Command::Limit(id, bytes_per_sec.max(0.0) as u64));
    }

    fn set_priority(&self, id: i64, priority: i32) {
        self.send(Command::Priority(id, priority));
    }

    fn scan(&self, id: i64) {
        self.send(Command::Scan(id));
    }

    fn relink(&self, id: i64, url: &QString) {
        self.send(Command::Relink(id, url.to_string()));
    }

    fn login(&self, id: i64, user: &QString, password: &QString, remember: bool) {
        let (user, password) = (user.to_string(), password.to_string());
        self.send(Command::Login(hauler_ipc::LoginParams { id, user, password, remember }));
    }

    fn pause_all(&self) {
        self.send(Command::PauseAll);
    }

    fn resume_all(&self) {
        self.send(Command::ResumeAll);
    }

    fn default_settings(&self) -> QString {
        json(&Settings::defaults(&default_download_dir()))
    }

    fn highlight_changed(&self) -> bool {
        let tokens = crate::uq_theme::load(crate::uq_theme::tokens_path("HAULER_UQ_TOKENS").as_deref());
        tokens["highlightChanged"] != false
    }

    fn save_settings(&self, patch_json: &QString) {
        match serde_json::from_str::<SettingsPatch>(&patch_json.to_string()) {
            Ok(p) => self.send(Command::Settings(p)),
            Err(e) => tracing::warn!("[HAULER-014] bad settings from QML: {e}"),
        }
    }

    fn request_segments(&self, id: i64) {
        self.send(Command::Segments(id));
    }

    fn grab_window(&self, path: &QString) -> bool {
        crate::app::ffi::hauler_grab_window(&path.to_string())
    }

    fn icon_for_file(&self, name: &QString) -> QString {
        QString::from(&crate::app::ffi::hauler_icon_for_file(&name.to_string()))
    }

    fn copy_text(&self, text: &QString) {
        crate::app::ffi::hauler_copy_text(&text.to_string());
    }
}

/// Run `f` on the Qt thread against the Backend object. Fails quietly once
/// the object is gone.
fn on_qt(qt: &CxxQtThread<Backend>, f: impl FnOnce(Pin<&mut Backend>) + Send + 'static) {
    let _ = qt.queue(f);
}

fn emit_failed(qt: &CxxQtThread<Backend>, message: String) {
    on_qt(qt, move |b| b.failed(QString::from(&message)));
}

fn json<T: serde::Serialize>(v: &T) -> QString {
    QString::from(&serde_json::to_string(v).unwrap_or_default())
}

async fn worker(qt: CxxQtThread<Backend>, mut commands: mpsc::UnboundedReceiver<Command>) {
    let mut tried_spawn = false;
    loop {
        match connect().await {
            Ok((client, events)) => {
                if !session(&qt, client, events, &mut commands).await {
                    return; // the UI is gone
                }
                on_qt(&qt, |b| b.set_connected(false));
                // The daemon went away; if it does not come back by itself
                // (socket activation), start one again.
                tried_spawn = false;
            }
            Err(_) if !tried_spawn => {
                tried_spawn = true;
                spawn_daemon();
            }
            Err(_) => {}
        }
        // Retry, answering commands with an error meanwhile.
        let retry = tokio::time::sleep(Duration::from_secs(1));
        tokio::pin!(retry);
        loop {
            tokio::select! {
                _ = &mut retry => break,
                cmd = commands.recv() => match cmd {
                    None => return,
                    Some(_) => emit_failed(&qt, "Not connected to haulerd".into()),
                },
            }
        }
    }
}

async fn connect() -> Result<(Client, Events), ClientError> {
    let mut client = Client::connect_default().await?;
    let events = Client::connect_default().await?.subscribe().await?;
    // Make sure the request connection works before calling it a session.
    client.status().await?;
    Ok((client, events))
}

/// Serve one daemon connection. Returns false when the UI has gone away.
async fn session(
    qt: &CxxQtThread<Backend>,
    mut client: Client,
    mut events: Events,
    commands: &mut mpsc::UnboundedReceiver<Command>,
) -> bool {
    let (Ok(tasks), Ok(settings), Ok(status)) = (client.list().await, client.settings().await, client.status().await)
    else {
        return true;
    };
    let (tasks, settings, network) = (json(&tasks), json(&settings), json(&status.network));
    on_qt(qt, move |mut b| {
        b.as_mut().set_settings_json(settings);
        b.as_mut().set_network_json(network);
        b.as_mut().tasks_reset(tasks);
        b.set_connected(true);
    });

    loop {
        tokio::select! {
            cmd = commands.recv() => {
                let Some(cmd) = cmd else { return false };
                match execute(qt, &mut client, cmd).await {
                    Ok(()) => {}
                    Err(ClientError::Rpc(e)) => emit_failed(qt, e.message),
                    Err(e) => {
                        emit_failed(qt, e.to_string());
                        return true;
                    }
                }
            }
            event = events.next() => match event {
                Ok(Some(e)) => forward(qt, e),
                _ => return true,
            },
        }
    }
}

async fn execute(qt: &CxxQtThread<Backend>, client: &mut Client, cmd: Command) -> Result<(), ClientError> {
    match cmd {
        Command::Add(p) => match client.add(&p).await {
            Err(ClientError::Rpc(e)) if e.code == hauler_ipc::RpcError::DUPLICATE => {
                let params = json(&p);
                on_qt(qt, move |b| b.duplicate(QString::from(&e.message), params));
            }
            r => drop(r?),
        },
        Command::Relink(id, url) => drop(client.relink(id, &url).await?),
        Command::Login(p) => drop(client.login(&p).await?),
        Command::Pause(id) => drop(client.pause(id).await?),
        Command::Resume(id) => drop(client.resume(id).await?),
        Command::Remove(id, delete) => client.remove(id, delete).await?,
        Command::Limit(id, rate) => drop(client.set_limit(id, rate).await?),
        Command::Priority(id, p) => drop(client.set_priority(id, p).await?),
        Command::Scan(id) => drop(client.scan(id).await?),
        Command::PauseAll => drop(client.pause_all().await?),
        Command::ResumeAll => drop(client.resume_all().await?),
        Command::Settings(patch) => drop(client.set_settings(&patch).await?),
        Command::Segments(id) => {
            let map = json(&client.segments(id).await?);
            on_qt(qt, move |b| b.segments(id, map));
        }
    }
    Ok(())
}

fn forward(qt: &CxxQtThread<Backend>, event: Event) {
    match event {
        Event::TaskAdded { task } | Event::TaskUpdated { task } => {
            let j = json(&task);
            on_qt(qt, move |b| b.task_changed(j));
        }
        Event::TaskRemoved { id } => on_qt(qt, move |b| b.task_removed(id)),
        Event::Progress { updates } => {
            let j = json(&updates);
            on_qt(qt, move |b| b.progress(j));
        }
        Event::Settings { settings } => {
            let j = json(&settings);
            on_qt(qt, move |b| b.set_settings_json(j));
        }
        Event::Network { network } => {
            let j = json(&network);
            on_qt(qt, move |b| b.set_network_json(j));
        }
    }
}

#[cfg(test)]
mod tests;
