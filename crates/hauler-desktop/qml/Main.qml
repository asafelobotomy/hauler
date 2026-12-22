import QtQuick
import QtQuick.Controls as QQC2
import Qt.labs.platform as Platform
import org.kde.kirigami as Kirigami
import org.hauler.desktop

Kirigami.ApplicationWindow {
    id: root

    property bool quitting: false
    readonly property var settings: backend.settingsJson ? JSON.parse(backend.settingsJson) : null
    readonly property var network: backend.networkJson ? JSON.parse(backend.networkJson) : null
    readonly property int runningCount: tasks.runningCount
    readonly property real totalSpeed: tasks.totalSpeed
    // The tray mark's colour: the window's text colour, which follows uQ's theme live.
    readonly property color trayColour: Kirigami.Theme.textColor

    // A tray is up to take Hauler's icon. At login uQ's bar can come up after Hauler, so the icon
    // is only made once it is: made earlier, Plasma's tray library gives up on the tray ("SNI
    // unavailable") until the bar appears.
    property bool trayHost: backend.trayHostReady()
    readonly property bool trayAvailable: trayLoader.item ? trayLoader.item.available : false

    title: "Hauler"
    // With --minimized, start in the tray. Without one yet, the window waits for it (trayWait).
    visible: !backend.startHidden
    width: Kirigami.Units.gridUnit * 48
    height: Kirigami.Units.gridUnit * 32
    minimumWidth: Kirigami.Units.gridUnit * 22
    minimumHeight: Kirigami.Units.gridUnit * 16

    // The same object for dialogs built later: there, `backend` would name their own property.
    readonly property alias service: backend

    function showWindow() {
        root.show();
        root.raise();
        root.requestActivate();
    }

    function openAdd(text) {
        addDialog.get().openWith(text ?? "");
    }

    function openSettings() {
        if (pageStack.depth === 1)
            pageStack.push(settingsPage, { backend: backend, settings: root.settings });
    }

    function quit() {
        root.quitting = true;
        Qt.quit();
    }

    // Closing the window keeps downloads going; the tray brings it back.
    onClosing: close => {
        if (root.trayAvailable && !root.quitting) {
            close.accepted = false;
            root.hide();
        } else {
            Qt.quit();
        }
    }

    Backend {
        id: backend

        onTasksReset: json => tasks.reset(JSON.parse(json))
        onTaskChanged: json => tasks.upsert(JSON.parse(json))
        onTaskRemoved: id => tasks.removeId(id)
        onProgress: json => tasks.applyProgress(JSON.parse(json))
        onFailed: message => root.showPassiveNotification(message, "long")
        onDuplicate: (message, paramsJson) => root.showPassiveNotification(qsTr("Already downloaded: %1").arg(message), "long", qsTr("Download Again"), () => {
            const p = JSON.parse(paramsJson);
            p.again = true;
            backend.add(JSON.stringify(p));
        })
        onLaunchedAgain: urls => {
            root.showWindow();
            if (urls !== "")
                root.openAdd(urls);
        }
    }

    // Development aid: with HAULER_DESKTOP_DEMO=<prefix>, save the main view,
    // a details dialog, the add dialog and settings as <prefix>-1…4.png, then
    // the main view and details at a narrow width as -5 and -6, then quit.
    // Run with QT_QPA_PLATFORM=offscreen to keep it off the screen.
    Timer {
        property int step: 0

        interval: 2500
        repeat: true
        running: backend.demoPrefix !== ""
        onTriggered: {
            step++;
            const shot = () => backend.grabWindow(backend.demoPrefix + "-" + step + ".png");
            if (step === 1) {
                shot();
                // Smoke test: links given on the command line get submitted.
                if (backend.initialUrls !== "")
                    addDialog.get().submit();
                // Prefer a running download: its segment map is the interesting one.
                let pick = -1;
                for (let i = 0; i < tasks.count && pick < 0; ++i) {
                    if (tasks.get(i).status === "running")
                        pick = i;
                }
                if (tasks.count > 0)
                    root.pageStack.initialPage.showDetails(tasks.get(Math.max(pick, 0)).taskId);
            } else if (step === 2) {
                shot();
                root.pageStack.initialPage.closeDetails();
                root.openAdd("https://example.com/files/big-file.iso");
            } else if (step === 3) {
                shot();
                addDialog.get().close();
                root.openSettings();
            } else if (step === 4) {
                shot();
                root.pageStack.pop();
                root.width = root.minimumWidth;
            } else if (step === 5) {
                shot();
                if (tasks.count > 0)
                    root.pageStack.initialPage.showDetails(tasks.get(0).taskId);
            } else if (step === 6) {
                shot();
            } else {
                root.quit();
            }
        }
    }

    TaskModel {
        id: tasks
    }

    pageStack.initialPage: TasksPage {
        model: tasks
        backend: backend
        connected: backend.connected
        network: root.network
        totalSpeed: root.totalSpeed
        runningCount: root.runningCount
        onAddRequested: root.openAdd("")
        onSettingsRequested: root.openSettings()
    }
    pageStack.globalToolBar.style: Kirigami.ApplicationHeaderStyle.ToolBar

    Component {
        id: settingsPage

        SettingsPage {}
    }

    // Links passed on the command line (the .desktop file's %U).
    Component.onCompleted: {
        if (backend.initialUrls !== "") {
            showWindow();
            openAdd(backend.initialUrls);
        }
    }

    Lazy {
        id: addDialog
        AddDialog {
            backend: root.service
            settings: root.settings
        }
    }

    // Drop links or text from a browser to queue them.
    DropArea {
        anchors.fill: parent
        onDropped: drop => {
            const text = drop.hasUrls ? drop.urls.map(u => u.toString()).join("\n") : drop.text;
            if (text)
                root.openAdd(text);
        }
    }

    Shortcut {
        sequences: [StandardKey.New]
        onActivated: root.openAdd("")
    }

    Shortcut {
        sequences: [StandardKey.Quit]
        onActivated: root.quit()
    }

    // Look for the tray twice a second for 30 seconds. With --minimized and still no tray by then,
    // the window opens, so Hauler is never left running out of sight.
    Timer {
        id: trayWait

        property int ticks: 0

        interval: 500
        repeat: true
        running: !root.trayHost
        onTriggered: {
            root.trayHost = backend.trayHostReady();
            if (!root.trayHost && ++ticks === 60 && backend.startHidden && !root.visible)
                root.showWindow();
        }
    }

    Loader {
        id: trayLoader

        active: root.trayHost
        sourceComponent: trayIcon
    }

    Component {
        id: trayIcon

        Platform.SystemTrayIcon {
            visible: true
            // Hauler's own mark (a hand truck hauling a stack of downloads) in the theme's text colour,
            // with a badge of how many are running; the themed download icon only if it can't be written.
            readonly property string mark: backend.trayIcon(root.trayColour.toString(),
                Kirigami.Theme.highlightColor.toString(), root.runningCount)
            icon.source: mark
            icon.name: mark ? "" : "folder-download"
            tooltip: root.runningCount > 0
                ? qsTr("Hauler: %1 downloading, %2").arg(root.runningCount).arg(Fmt.speed(root.totalSpeed))
                : qsTr("Hauler")

            onActivated: reason => {
                if (reason === Platform.SystemTrayIcon.Context)
                    return;
                if (root.visible && root.active)
                    root.hide();
                else
                    root.showWindow();
            }

            menu: Platform.Menu {
                // Plasma's tray integration shows the menu's QMenu as a popup whenever this is true,
                // with nothing to anchor it to ("Failed to create grabbing popup" on Wayland). The
                // tray asks for the menu over D-Bus and draws it itself, so it is never shown here.
                visible: false

                Platform.MenuItem {
                    text: qsTr("Open Hauler")
                    onTriggered: root.showWindow()
                }
                Platform.MenuItem {
                    text: qsTr("Hide Window")
                    visible: root.visible
                    onTriggered: root.hide()
                }
                Platform.MenuItem {
                    text: qsTr("Add Download…")
                    onTriggered: {
                        root.showWindow();
                        root.openAdd("");
                    }
                }
                Platform.MenuSeparator {}
                Platform.MenuItem {
                    text: qsTr("Pause All")
                    enabled: backend.connected
                    onTriggered: backend.pauseAll()
                }
                Platform.MenuItem {
                    text: qsTr("Resume All")
                    enabled: backend.connected
                    onTriggered: backend.resumeAll()
                }
                Platform.MenuSeparator {}
                Platform.MenuItem {
                    text: qsTr("Quit")
                    onTriggered: root.quit()
                }
            }
        }
    }
}
