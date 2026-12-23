import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.hauler.desktop

QQC2.ItemDelegate {
    id: item

    // The row under names nothing else has: in the menu and the question, which are built later,
    // `item` is the Loader's own and `removeAction` a Menu function.
    readonly property var row: item
    readonly property var removing: removeAction

    required property var backend
    required property int index
    required property int taskId
    required property string url
    required property string dir
    required property string fileName
    required property string status
    required property real size
    required property real received
    required property real speed
    required property int connections
    required property bool resumable
    required property string error
    required property string source
    required property string via
    required property string scanState
    required property string scanDetail

    readonly property string displayName: fileName || url
    readonly property real fraction: size > 0 ? Math.min(1, received / size) : 0
    readonly property string path: dir + "/" + fileName
    // Narrow rows fold the secondary buttons into a menu and say less.
    readonly property bool compact: width < Kirigami.Units.gridUnit * 26
    readonly property bool wide: width >= Kirigami.Units.gridUnit * 36

    signal detailsRequested(int taskId)

    width: ListView.view.width
    onClicked: detailsRequested(taskId)

    TaskState {
        id: taskState

        status: item.status
        speed: item.speed
        received: item.received
    }

    function amountText() {
        if (size <= 0)
            return Fmt.bytes(received);
        return compact ? Fmt.bytes(received) : qsTr("%1 of %2").arg(Fmt.bytes(received)).arg(Fmt.bytes(size));
    }

    // The grey part of the status line, after the coloured state word.
    function detailText() {
        const parts = [];
        switch (status) {
        case "running":
            if (taskState.stalled) {
                if (received > 0)
                    parts.push(amountText());
                break;
            }
            if (!compact || size <= 0)
                parts.push(amountText());
            parts.push(Fmt.speed(speed));
            if (size > 0)
                parts.push(qsTr("%1 left").arg(Fmt.eta((size - received) / speed)));
            if (wide && via === "")
                parts.push(connections === 1 ? qsTr("1 connection") : qsTr("%1 connections").arg(connections));
            break;
        case "queued":
        case "paused":
        case "waiting":
            if (received > 0)
                parts.push(amountText());
            if (status === "paused" && !resumable)
                parts.push(qsTr("will restart"));
            // Turned away by the server, and asked again later.
            if (status === "queued" && error !== "")
                parts.push(error);
            break;
        case "completed":
            parts.push(Fmt.bytes(size > 0 ? size : received));
            if (!compact)
                parts.push(Fmt.host(url));
            if (scanText() !== "")
                parts.push(scanText());
            break;
        case "failed":
            parts.push(error);
            break;
        }
        // Which app handed it over, so its downloads can be told from yours.
        if (via !== "" && !compact)
            parts.push(qsTr("%1 via %2").arg(Fmt.appName(source)).arg(via));
        else if (source !== "" && !compact)
            parts.push(source === "browser" ? qsTr("from the browser") : qsTr("from %1").arg(Fmt.appName(source)));
        return parts.join(" · ");
    }

    // What oysterAV found, when it was asked ("" otherwise).
    function scanText() {
        switch (scanState) {
        case "scanning":
            return qsTr("scanning…");
        case "clean":
            return qsTr("no threats found");
        case "threat":
            return qsTr("THREAT: %1").arg(scanDetail || qsTr("found by oysterAV"));
        case "error":
            return qsTr("couldn't be scanned");
        }
        return "";
    }

    // The one button every row shows: what you most likely want next.
    readonly property var primary: status === "completed" ? openAction
        : status === "paused" || status === "failed" ? resumeAction
        : pauseAction

    Kirigami.Action {
        id: pauseAction

        icon.name: "media-playback-pause"
        text: qsTr("Pause")
        visible: item.status === "running" || item.status === "queued" || item.status === "waiting"
        onTriggered: item.backend.pause(item.taskId)
    }
    Kirigami.Action {
        id: resumeAction

        icon.name: item.status === "failed" ? "view-refresh" : "media-playback-start"
        text: item.status === "failed" ? qsTr("Retry") : qsTr("Resume")
        visible: item.status === "paused" || item.status === "failed"
        onTriggered: item.backend.resume(item.taskId)
    }
    Kirigami.Action {
        id: openAction

        icon.name: "document-open"
        text: qsTr("Open")
        visible: item.status === "completed"
        onTriggered: Qt.openUrlExternally(Fmt.fileUrl(item.path))
    }
    Kirigami.Action {
        id: openFolderAction

        icon.name: "document-open-folder"
        text: qsTr("Open Folder")
        onTriggered: Qt.openUrlExternally(Fmt.fileUrl(item.dir))
    }
    Kirigami.Action {
        id: scanAction

        icon.name: "security-medium"
        text: item.scanState === "" ? qsTr("Scan with oysterAV") : qsTr("Scan Again")
        visible: item.status === "completed" && item.scanState !== "scanning" && item.via === ""
        onTriggered: item.backend.scan(item.taskId)
    }
    Kirigami.Action {
        id: removeAction

        icon.name: "edit-delete"
        text: qsTr("Remove…")
        onTriggered: confirmRemove.get().open()
    }

    // The keyboard: Tab reaches the row, and the Menu key or Shift+F10 opens its menu.
    focusPolicy: Qt.StrongFocus
    Keys.onPressed: event => {
        if (event.key === Qt.Key_Menu || (event.key === Qt.Key_F10 && (event.modifiers & Qt.ShiftModifier))) {
            menu.get().popup(item, Kirigami.Units.gridUnit, item.height / 2);
            event.accepted = true;
        }
    }
    // uq-nav: the Menu key or Shift+F10 on the row opens the same menu (Keys.onPressed above)
    TapHandler {
        acceptedButtons: Qt.RightButton
        onTapped: menu.get().popup()
    }
// uq-nav: a long press is the touch screen's right-click: Menu or Shift+F10 on the keyboard
    TapHandler {
        acceptedDevices: PointerDevice.TouchScreen
        onLongPressed: menu.get().popup()
    }

    contentItem: RowLayout {
        spacing: Kirigami.Units.largeSpacing

        FileIcon {
            Layout.alignment: Qt.AlignVCenter
            size: Kirigami.Units.iconSizes.medium
            source: item.fileName ? item.backend.iconForFile(item.fileName) : "folder-download"
            emblem: taskState.emblem
        }

        ColumnLayout {
            Layout.fillWidth: true
            spacing: Kirigami.Units.smallSpacing

            RowLayout {
                Layout.fillWidth: true
                spacing: Kirigami.Units.smallSpacing

                QQC2.Label {
                    Layout.fillWidth: true
                    textFormat: Text.PlainText
                    text: item.displayName
                    elide: Text.ElideMiddle
                    font.weight: Font.DemiBold
                }
                QQC2.Label {
                    visible: item.size > 0 && item.status !== "completed" && item.status !== "failed"
                    textFormat: Text.PlainText
                    text: Fmt.percent(item.fraction)
                    font.features: { "tnum": 1 }
                    color: Kirigami.Theme.disabledTextColor
                }
            }

            ProgressStrip {
                Layout.fillWidth: true
                visible: item.size > 0 && item.status !== "completed" && (item.status === "running" || item.received > 0)
                value: item.fraction
                fillColor: taskState.barColor
            }

            RowLayout {
                Layout.fillWidth: true
                spacing: Kirigami.Units.smallSpacing

                QQC2.Label {
                    textFormat: Text.PlainText
                    text: taskState.label
                    font: Kirigami.Theme.smallFont
                    color: taskState.color
                }
                QQC2.Label {
                    id: details

                    Layout.fillWidth: true
                    readonly property string detail: item.detailText()

                    visible: detail !== ""
                    textFormat: Text.PlainText
                    text: "· " + detail
                    elide: Text.ElideRight
                    font.pointSize: Kirigami.Theme.smallFont.pointSize
                    font.features: { "tnum": 1 }
                    color: item.status === "failed" || item.scanState === "threat" ? Kirigami.Theme.negativeTextColor : Kirigami.Theme.disabledTextColor
                    opacity: item.status === "failed" ? 0.8 : 1

                    // "<" + U+2060: this control would take text that looks like HTML as HTML.
                    QQC2.ToolTip.text: (item.error || "").replace(/</g, "<\u2060")
                    QQC2.ToolTip.visible: item.status === "failed" && truncated && hoverHandler.hovered
                    QQC2.ToolTip.delay: Kirigami.Units.toolTipDelay

                    HoverHandler {
                        id: hoverHandler
                    }
                }
                // A failed download's whole error, with its address, for a search or a report.
                QQC2.ToolButton {
                    objectName: "copyError"
                    visible: item.status === "failed" && item.error !== ""
                    display: QQC2.AbstractButton.IconOnly
                    implicitHeight: details.implicitHeight + Kirigami.Units.smallSpacing
                    implicitWidth: implicitHeight
                    action: UqCopyAction { copyText: item.status === "failed" ? item.displayName + "\n" + item.url + "\n" + item.error : "" }
                    QQC2.ToolTip.text: action.text
                    QQC2.ToolTip.visible: hovered
                    QQC2.ToolTip.delay: Kirigami.Units.toolTipDelay
                }
                Item {
                    visible: !details.visible
                    Layout.fillWidth: true
                }
            }
        }

        RowLayout {
            Layout.alignment: Qt.AlignVCenter
            spacing: 0

            QQC2.ToolButton {
                action: item.primary
                display: QQC2.AbstractButton.IconOnly
                QQC2.ToolTip.text: text
                QQC2.ToolTip.visible: hovered
                QQC2.ToolTip.delay: Kirigami.Units.toolTipDelay
            }
            QQC2.ToolButton {
                visible: !item.compact && item.status === "completed"
                action: openFolderAction
                display: QQC2.AbstractButton.IconOnly
                QQC2.ToolTip.text: text
                QQC2.ToolTip.visible: hovered
                QQC2.ToolTip.delay: Kirigami.Units.toolTipDelay
            }
            QQC2.ToolButton {
                visible: !item.compact
                icon.name: "edit-delete"
                text: qsTr("Remove")
                display: QQC2.AbstractButton.IconOnly
                QQC2.ToolTip.text: text
                QQC2.ToolTip.visible: hovered
                QQC2.ToolTip.delay: Kirigami.Units.toolTipDelay
                onClicked: confirmRemove.get().open()
            }
            QQC2.ToolButton {
                id: overflow

                visible: item.compact
                icon.name: "overflow-menu"
                text: qsTr("More")
                display: QQC2.AbstractButton.IconOnly
                down: menu.showing
                QQC2.ToolTip.text: text
                QQC2.ToolTip.visible: hovered && !menu.showing
                QQC2.ToolTip.delay: Kirigami.Units.toolTipDelay
                onPressed: menu.get().popup(overflow, 0, overflow.height)
            }
        }
    }

    Lazy {
        id: menu
        QQC2.Menu {
            QQC2.MenuItem {
                action: pauseAction
                visible: pauseAction.visible
                height: visible ? implicitHeight : 0
            }
            QQC2.MenuItem {
                action: resumeAction
                visible: resumeAction.visible
                height: visible ? implicitHeight : 0
            }
            QQC2.MenuItem {
                action: openAction
                visible: openAction.visible
                height: visible ? implicitHeight : 0
            }
            QQC2.MenuItem {
                action: openFolderAction
            }
            QQC2.MenuItem {
                action: scanAction
                visible: scanAction.visible
                height: visible ? implicitHeight : 0
            }
            QQC2.MenuItem {
                icon.name: "documentinfo"
                text: qsTr("Details")
                onTriggered: row.detailsRequested(row.taskId)
            }
            QQC2.MenuItem {
                icon.name: "edit-copy"
                text: qsTr("Copy Link")
                onTriggered: row.backend.copyText(row.url)
            }
            QQC2.MenuSeparator {}
            QQC2.MenuItem {
                action: row.removing
            }
        }
    }

    Lazy {
        id: confirmRemove
        Kirigami.PromptDialog {
            id: removeBox

            parent: QQC2.Overlay.overlay
            title: qsTr("Remove Download?")
            // "<" + U+2060: this control would take text that looks like HTML as HTML.
            subtitle: row.displayName.replace(/</g, "<\u2060")
            standardButtons: QQC2.Dialog.Cancel
            customFooterActions: Kirigami.Action {
                icon.name: "edit-delete"
                text: qsTr("Remove")
                onTriggered: {
                    row.backend.remove(row.taskId, deleteFiles.checked);
                    removeBox.close();
                }
            }

            ColumnLayout {
                QQC2.Label {
                    visible: row.via !== ""
                    textFormat: Text.PlainText
                    text: row.status === "completed" || row.status === "failed" ? qsTr("Its files stay where %1 put them.").arg(Fmt.appName(row.source))
                        : qsTr("%1 stops it; its files stay.").arg(Fmt.appName(row.source))
                }
                QQC2.CheckBox {
                    id: deleteFiles

                    visible: row.via === ""
                    text: row.status === "completed" ? qsTr("Also delete the downloaded file") : qsTr("Also delete the partial file")
                    checked: row.status !== "completed"
                }
            }
        }
    }
}
