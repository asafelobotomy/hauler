//! Hauler's desktop window: a Kirigami front end for haulerd.

use cxx_qt_lib::{QQmlApplicationEngine, QQuickStyle, QString, QUrl};

mod app;
mod backend;
mod daemon;
mod single;
mod tray;
// uQ's uq-theme kit, unchanged; only its loading is used here (cpp/uqkdetheme.* wears the theme).
#[allow(dead_code)]
#[rustfmt::skip]
mod uq_theme;

const HELP: &str = "Usage: hauler-desktop [--minimized] [LINK]...

Hauler's window. http(s) links given are offered for download; when Hauler
already runs they go to that window.

  --minimized    start in the tray
  -V, --version  print the version
  -h, --help     print this help
";

/// `--version` and `--help` answer on the terminal, before anything needs a display.
fn answer_version_or_help() {
    for a in std::env::args_os().skip(1) {
        match a.to_str() {
            Some("--version" | "-V") => println!("hauler-desktop {}", env!("CARGO_PKG_VERSION")),
            Some("--help" | "-h") => print!("{HELP}"),
            _ => continue,
        }
        std::process::exit(0);
    }
}

fn main() {
    // uQ's log format and a crash record on a panic (uQ's native/uq-diag).
    hauler_ipc::uq_diag::init("hauler", "warn");
    answer_version_or_help();
    // Already running: hand it our links (or have it show its window) and go.
    let demo = std::env::var_os("HAULER_DESKTOP_DEMO").is_some();
    if !demo && !single::claim(&single::links(std::env::args().skip(1))) {
        return;
    }
    cxx_qt::init_qml_module!("org.hauler.desktop");

    let mut app = app::ffi::hauler_new_application(env!("CARGO_PKG_VERSION"));

    // qqc2-desktop-style draws through the application palette and Kirigami's colour scheme, so
    // it follows uQ's theme (see `cpp/theme.cpp`) on any desktop; Fusion, which gets none of
    // Kirigami's colours, is only the fallback without it. A style the user picked stays.
    // Set after the application exists: KDE's platform theme sets its own style (Breeze) as Qt
    // starts and would replace this one.
    if std::env::var_os("QT_QUICK_CONTROLS_STYLE").is_none() {
        let desktop = app::ffi::hauler_qml_style_installed("org.kde.desktop");
        QQuickStyle::set_style(&QString::from(if desktop { "org.kde.desktop" } else { "Fusion" }));
    }

    let mut engine = QQmlApplicationEngine::new();
    if let Some(engine) = engine.as_mut() {
        engine.load(&QUrl::from("qrc:/qt/qml/org/hauler/desktop/qml/Main.qml"));
    }
    if let Some(app) = app.as_mut() {
        let code = app::ffi::hauler_exec(app);
        daemon::stop_spawned_daemon();
        std::process::exit(code);
    }
}
