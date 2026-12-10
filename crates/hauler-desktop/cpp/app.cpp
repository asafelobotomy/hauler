#include "hauler-desktop/cpp/app.h"
#include "hauler-desktop/cpp/theme.h"
#include "hauler-desktop/cpp/uqwheel.h"

#include <QClipboard>
#include <QDBusConnection>
#include <QDBusConnectionInterface>
#include <QGuiApplication>
#include <QDir>
#include <QFile>
#include <QIcon>
#include <QLibraryInfo>
#include <QMimeDatabase>
#include <QQuickWindow>
#include <QString>

namespace {
QString toQString(rust::Str s)
{
    return QString::fromUtf8(s.data(), static_cast<qsizetype>(s.size()));
}

int argc = 1;
char arg0[] = "hauler-desktop";
char *argv[] = {arg0, nullptr};
}

std::unique_ptr<QApplication> hauler_new_application(rust::Str version)
{
    auto app = std::make_unique<QApplication>(argc, argv);
    QApplication::setApplicationName(QStringLiteral("hauler"));
    QApplication::setApplicationDisplayName(QStringLiteral("Hauler"));
    QApplication::setApplicationVersion(toQString(version));
    // The Wayland app id; matches hauler.desktop for the icon and taskbar.
    QApplication::setDesktopFileName(QStringLiteral("hauler"));
    // Closing the window hides it to the tray; only Quit ends the app.
    QApplication::setQuitOnLastWindowClosed(false);
    // Colours, icons and font come from uQ's theme (default), live; the system look without uQ.
    hauler_follow_uq_theme();
    // The mouse wheel only scrolls: it never changes a tab, drop-down box or number box the
    // pointer is over (uQ's uq-wheel kit).
    uqwheel::guardQuick();
    return app;
}

int hauler_exec(QApplication &)
{
    return QApplication::exec();
}

bool hauler_grab_window(rust::Str path)
{
    const auto file = toQString(path);
    for (QWindow *w : QGuiApplication::topLevelWindows()) {
        if (auto *quick = qobject_cast<QQuickWindow *>(w); quick && quick->isVisible())
            return quick->grabWindow().save(file);
    }
    return false;
}

rust::String hauler_icon_for_file(rust::Str name)
{
    const QMimeType mime = QMimeDatabase().mimeTypeForFile(toQString(name), QMimeDatabase::MatchExtension);
    // Icon themes often lack the specific icon (application-x-iso9660-image)
    // but have the generic one (media-optical).
    QString icon = mime.iconName();
    if (!QIcon::hasThemeIcon(icon))
        icon = mime.genericIconName();
    return rust::String(icon.toStdString());
}

bool hauler_qml_style_installed(rust::Str name)
{
    QStringList roots = {QLibraryInfo::path(QLibraryInfo::QmlImportsPath)};
    for (const char *var : {"QML_IMPORT_PATH", "QML2_IMPORT_PATH"})
        roots += qEnvironmentVariable(var).split(QDir::listSeparator(), Qt::SkipEmptyParts);
    const QString module = toQString(name).replace(QLatin1Char('.'), QLatin1Char('/'));
    for (const QString &root : roots) {
        if (QFile::exists(root + QLatin1Char('/') + module + QStringLiteral("/qmldir")))
            return true;
    }
    return false;
}

void hauler_copy_text(rust::Str text)
{
    QGuiApplication::clipboard()->setText(toQString(text));
}

bool hauler_tray_host_ready()
{
    // The StatusNotifierWatcher is the tray's registry: uQ's bar (or Plasma's panel) owns it.
    const QDBusConnection bus = QDBusConnection::sessionBus();
    return bus.isConnected() && bus.interface()
        && bus.interface()->isServiceRegistered(QStringLiteral("org.kde.StatusNotifierWatcher"));
}
