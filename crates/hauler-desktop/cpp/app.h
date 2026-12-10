#pragma once

#include <QtWidgets/QApplication>
#include <memory>

#include "rust/cxx.h"

// A QApplication rather than a QGuiApplication: Plasma's tray integration
// builds widget menus, which abort without one.
std::unique_ptr<QApplication> hauler_new_application(rust::Str version);
int hauler_exec(QApplication &app);
// Render the first Qt Quick window to a PNG. Development aid for screenshots.
bool hauler_grab_window(rust::Str path);
// The themed icon name for a file's MIME type, guessed from its name.
rust::String hauler_icon_for_file(rust::Str name);
void hauler_copy_text(rust::Str text);
// Whether a QML style module (`org.kde.desktop`) is installed in the QML import paths.
bool hauler_qml_style_installed(rust::Str name);
// Whether a tray is there to take an icon: something owns org.kde.StatusNotifierWatcher on the
// session bus. At login uQ's bar can come up after Hauler.
bool hauler_tray_host_ready();
