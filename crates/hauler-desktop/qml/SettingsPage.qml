import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Dialogs
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.hauler.desktop

Kirigami.ScrollablePage {
    id: page

    required property var backend
    required property var settings

    title: qsTr("Settings")

    actions: [
        Kirigami.Action {
            icon.name: "dialog-ok-apply"
            text: qsTr("Apply")
            onTriggered: {
                page.backend.saveSettings(JSON.stringify({
                    max_active: maxActive.value,
                    connections: connections.value,
                    global_limit: limit.value * 1024,
                    download_dir: dirField.text,
                    pause_on_metered: metered.checked,
                    scan_downloads: antivirus.checked,
                    handoff_apps: appsMode.currentValue,
                    handoff_browser: browserMode.currentValue,
                    categories: categories.checked,
                    quiet_hours: quietHours.text.trim(),
                    quiet_limit: quietLimit.value * 1024,
                    proxy: proxyField.text.trim(),
                    extract: extract.checked,
                    when_done: whenDone.currentValue
                }));
                applicationWindow().pageStack.pop();
            }
        }
    ]

    // Grey help text under a setting.
    component Hint: QQC2.Label {
        Layout.fillWidth: true
        Layout.maximumWidth: Kirigami.Units.gridUnit * 20
        font: Kirigami.Theme.smallFont
        color: Kirigami.Theme.disabledTextColor
        wrapMode: Text.Wrap
    }

    Kirigami.FormLayout {
        Kirigami.Separator {
            Kirigami.FormData.isSection: true
            Kirigami.FormData.label: qsTr("Downloads")
        }
        RowLayout {
            Kirigami.FormData.label: qsTr("Save to:")
            Layout.fillWidth: true

            QQC2.TextField {
                id: dirField

                Layout.fillWidth: true
                Layout.preferredWidth: Kirigami.Units.gridUnit * 14
                text: page.settings.download_dir
            }
            QQC2.Button {
                icon.name: "document-open-folder"
                text: qsTr("Browse…")
                display: page.width < Kirigami.Units.gridUnit * 26 ? QQC2.AbstractButton.IconOnly : QQC2.AbstractButton.TextBesideIcon
                QQC2.ToolTip.text: text
                QQC2.ToolTip.visible: hovered && display === QQC2.AbstractButton.IconOnly
                onClicked: folderDialog.open()
            }
        }
        QQC2.SpinBox {
            id: maxActive

            Kirigami.FormData.label: qsTr("Downloads at once:")
            from: 1
            to: 50
            value: page.settings.max_active
        }
        Hint {
            text: qsTr("Others wait in the queue, highest priority first.")
        }
        QQC2.Switch {
            id: categories

            Kirigami.FormData.label: qsTr("Sort by type:")
            text: qsTr("Videos, music, pictures and documents to their folders")
            checked: page.settings.categories !== false
        }
        Hint {
            text: qsTr("What you add goes to your Videos, Music, Pictures or Documents folder by its type. Everything else, and what apps hand over, goes to the folder above.")
        }

        QQC2.Switch {
            id: extract

            Kirigami.FormData.label: qsTr("Archives:")
            text: qsTr("Unpack when finished")
            checked: page.settings.extract === true
        }
        Hint {
            text: qsTr("Zip, 7z, rar and tar files you add are unpacked into a folder beside them, after oysterAV's scan when that is on. The archive stays.")
        }
        QQC2.ComboBox {
            id: whenDone

            Kirigami.FormData.label: qsTr("When all are done:")
            textRole: "text"
            valueRole: "value"
            model: [
                { value: "", text: qsTr("Do nothing") },
                { value: "suspend", text: qsTr("Suspend the computer") },
                { value: "poweroff", text: qsTr("Power off the computer") }
            ]
            Component.onCompleted: currentIndex = Math.max(0, indexOfValue(page.settings.when_done ?? ""))
        }
        Hint {
            text: qsTr("Once only: a minute after the last download finishes, with a notification first. It goes back to Do nothing afterwards.")
        }

        Kirigami.Separator {
            Kirigami.FormData.isSection: true
            Kirigami.FormData.label: qsTr("Downloads from elsewhere")
        }
        HandoffBox {
            id: appsMode

            Kirigami.FormData.label: qsTr("From other apps:")
            ask: false
            current: page.settings.handoff_apps ?? "headless"
        }
        Hint {
            text: qsTr("Apps such as Bindle, romforge and appOFholding hand their downloads to Hauler. They run beside the queue, so they never wait behind big downloads.")
        }
        HandoffBox {
            id: browserMode

            Kirigami.FormData.label: qsTr("From the browser:")
            ask: true
            current: page.settings.handoff_browser ?? "headless"
        }
        Hint {
            text: qsTr("Hauler's extension in Firefox and Chromium browsers hands their downloads over. Off leaves them to the browser and takes the extension out.")
        }

        Kirigami.Separator {
            Kirigami.FormData.isSection: true
            Kirigami.FormData.label: qsTr("Speed")
        }
        QQC2.SpinBox {
            id: connections

            Kirigami.FormData.label: qsTr("Connections per download:")
            from: 1
            to: 32
            value: page.settings.connections
        }
        Hint {
            text: qsTr("More connections are often faster. If a server turns some away, the rest carry on.")
        }
        QQC2.SpinBox {
            id: limit

            Kirigami.FormData.label: qsTr("Total speed limit:")
            from: 0
            to: 1000000
            stepSize: 256
            editable: true
            value: Math.round(page.settings.global_limit / 1024)
            textFromValue: v => v === 0 ? qsTr("None") : qsTr("%1 KiB/s").arg(v)
            valueFromText: t => parseInt(t) || 0
        }
        Hint {
            text: qsTr("Shared by all downloads. Each download can have its own limit as well.")
        }
        QQC2.TextField {
            id: quietHours

            Kirigami.FormData.label: qsTr("Quiet hours:")
            placeholderText: qsTr("e.g. 23:00-07:00")
            text: page.settings.quiet_hours ?? ""
            validator: RegularExpressionValidator {
                regularExpression: /^$|^([01][0-9]|2[0-3]):[0-5][0-9]-([01][0-9]|2[0-3]):[0-5][0-9]$/
            }
        }
        QQC2.SpinBox {
            id: quietLimit

            Kirigami.FormData.label: qsTr("Speed in quiet hours:")
            enabled: quietHours.text !== ""
            from: 0
            to: 1000000
            stepSize: 256
            editable: true
            value: Math.round((page.settings.quiet_limit ?? 0) / 1024)
            textFromValue: v => v === 0 ? qsTr("Hold downloads") : qsTr("%1 KiB/s").arg(v)
            valueFromText: t => parseInt(t) || 0
        }
        Hint {
            text: qsTr("During these hours downloads slow to this speed, or wait until they end. Downloads from apps still run.")
        }

        Kirigami.Separator {
            Kirigami.FormData.isSection: true
            Kirigami.FormData.label: qsTr("Network")
        }
        QQC2.Switch {
            id: metered

            Kirigami.FormData.label: qsTr("Metered connections:")
            text: qsTr("Pause downloads")
            checked: page.settings.pause_on_metered
        }
        Hint {
            text: qsTr("Downloads continue by themselves once you are on an unmetered network again.")
        }
        QQC2.TextField {
            id: proxyField

            Kirigami.FormData.label: qsTr("Proxy:")
            Layout.preferredWidth: Kirigami.Units.gridUnit * 14
            placeholderText: qsTr("System proxy")
            text: page.settings.proxy ?? ""
        }
        Hint {
            text: qsTr("Empty follows the system. none goes direct. Or an address like socks5h://127.0.0.1:9050 or http://proxy:3128; socks5h also sends name lookups through the proxy.")
        }

        Kirigami.Separator {
            Kirigami.FormData.isSection: true
            Kirigami.FormData.label: qsTr("Security")
        }
        QQC2.Switch {
            id: antivirus

            Kirigami.FormData.label: qsTr("Antivirus:")
            text: qsTr("Scan downloads with oysterAV")
            checked: page.settings.scan_downloads === true
        }
        Hint {
            text: qsTr("Each download is scanned when it completes. oysterAV only looks: a flagged file stays where it is, and you decide what happens to it. Needs oysterAV installed.")
        }
    }

    FolderDialog {
        id: folderDialog

        currentFolder: dirField.text ? Fmt.fileUrl(dirField.text) : ""
        onAccepted: dirField.text = decodeURIComponent(selectedFolder.toString().replace(/^file:\/\//, ""))
    }
}
