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

    // What a new Hauler starts with. A line whose control says something else is marked the way
    // uQ Settings marks it, with a button that sets the control back; Apply saves it.
    readonly property var standard: JSON.parse(backend.defaultSettings())
    readonly property bool highlight: backend.highlightChanged()

    component Line: RowLayout {
        id: line
        property var value
        property var standard
        property string defaultText: ""
        default property alias content: body.data
        signal putBack()

        RowLayout {
            id: body
        }
        UqChangedMark {
            on: page.highlight
            changed: line.value !== undefined && line.value !== line.standard
            defaultText: line.defaultText
            settingName: line.Kirigami.FormData.label.replace(/:$/, "")
            accent: Kirigami.Theme.highlightColor
            overhang: Kirigami.Units.smallSpacing
            onPutBack: line.putBack()
        }
    }
    // A line with a list, and one with a switch.
    component ListLine: Line {
        property QQC2.ComboBox box
        value: box.currentValue
        defaultText: box.model.find(m => m.value === standard)?.text ?? ""
        onPutBack: box.currentIndex = box.indexOfValue(standard)
    }
    component SwitchLine: Line {
        property QQC2.Switch box
        value: box.checked
        defaultText: standard ? qsTr("On") : qsTr("Off")
        onPutBack: box.checked = standard
    }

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
        Line {
            Kirigami.FormData.label: qsTr("Save to:")
            Layout.fillWidth: true
            value: dirField.text
            standard: page.standard.download_dir
            defaultText: standard
            onPutBack: dirField.text = standard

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
        Line {
            Kirigami.FormData.label: qsTr("Downloads at once:")
            value: maxActive.value
            standard: page.standard.max_active
            defaultText: maxActive.textFromValue(standard, maxActive.locale)
            onPutBack: maxActive.value = standard
            QQC2.SpinBox {
                id: maxActive

                from: 1
                to: 50
                value: page.settings.max_active
            }
        }
        Hint {
            text: qsTr("Others wait in the queue, highest priority first.")
        }
        SwitchLine {
            Kirigami.FormData.label: qsTr("Sort by type:")
            box: categories
            standard: page.standard.categories
            QQC2.Switch {
                id: categories

                text: qsTr("Videos, music, pictures and documents to their folders")
                checked: page.settings.categories !== false
            }
        }
        Hint {
            text: qsTr("What you add goes to your Videos, Music, Pictures or Documents folder by its type. Everything else, and what apps hand over, goes to the folder above.")
        }

        SwitchLine {
            Kirigami.FormData.label: qsTr("Archives:")
            box: extract
            standard: page.standard.extract
            QQC2.Switch {
                id: extract

                text: qsTr("Unpack when finished")
                checked: page.settings.extract === true
            }
        }
        Hint {
            text: qsTr("Zip, 7z, rar and tar files you add are unpacked into a folder beside them, after oysterAV's scan when that is on. The archive stays.")
        }
        ListLine {
            Kirigami.FormData.label: qsTr("When all are done:")
            box: whenDone
            standard: page.standard.when_done
            QQC2.ComboBox {
                id: whenDone

                textRole: "text"
                valueRole: "value"
                model: [
                    { value: "", text: qsTr("Do nothing") },
                    { value: "suspend", text: qsTr("Suspend the computer") },
                    { value: "poweroff", text: qsTr("Power off the computer") }
                ]
                Component.onCompleted: currentIndex = Math.max(0, indexOfValue(page.settings.when_done ?? ""))
            }
        }
        Hint {
            text: qsTr("Once only: a minute after the last download finishes, with a notification first. It goes back to Do nothing afterwards.")
        }

        Kirigami.Separator {
            Kirigami.FormData.isSection: true
            Kirigami.FormData.label: qsTr("Downloads from elsewhere")
        }
        ListLine {
            Kirigami.FormData.label: qsTr("From other apps:")
            box: appsMode
            standard: page.standard.handoff_apps
            HandoffBox {
                id: appsMode

                ask: false
                current: page.settings.handoff_apps ?? "headless"
            }
        }
        Hint {
            text: qsTr("Apps such as Bindle, romforge and appOFholding hand their downloads to Hauler. They run beside the queue, so they never wait behind big downloads.")
        }
        ListLine {
            Kirigami.FormData.label: qsTr("From the browser:")
            box: browserMode
            standard: page.standard.handoff_browser
            HandoffBox {
                id: browserMode

                ask: true
                current: page.settings.handoff_browser ?? "headless"
            }
        }
        Hint {
            text: qsTr("Hauler's extension in Firefox and Chromium browsers hands their downloads over. Off leaves them to the browser and takes the extension out.")
        }

        Kirigami.Separator {
            Kirigami.FormData.isSection: true
            Kirigami.FormData.label: qsTr("Speed")
        }
        Line {
            Kirigami.FormData.label: qsTr("Connections per download:")
            value: connections.value
            standard: page.standard.connections
            defaultText: connections.textFromValue(standard, connections.locale)
            onPutBack: connections.value = standard
            QQC2.SpinBox {
                id: connections

                from: 1
                to: 32
                value: page.settings.connections
            }
        }
        Hint {
            text: qsTr("More connections are often faster. If a server turns some away, the rest carry on.")
        }
        Line {
            Kirigami.FormData.label: qsTr("Total speed limit:")
            value: limit.value
            standard: page.standard.global_limit / 1024
            defaultText: limit.textFromValue(standard, limit.locale)
            onPutBack: limit.value = standard
            QQC2.SpinBox {
                id: limit

                from: 0
                to: 1000000
                stepSize: 256
                editable: true
                value: Math.round(page.settings.global_limit / 1024)
                textFromValue: v => v === 0 ? qsTr("None") : qsTr("%1 KiB/s").arg(v)
                valueFromText: t => parseInt(t) || 0
            }
        }
        Hint {
            text: qsTr("Shared by all downloads. Each download can have its own limit as well.")
        }
        Line {
            Kirigami.FormData.label: qsTr("Quiet hours:")
            value: quietHours.text.trim()
            standard: page.standard.quiet_hours
            defaultText: qsTr("None")
            onPutBack: quietHours.text = standard
            QQC2.TextField {
                id: quietHours

                placeholderText: qsTr("e.g. 23:00-07:00")
                text: page.settings.quiet_hours ?? ""
                validator: RegularExpressionValidator {
                    regularExpression: /^$|^([01][0-9]|2[0-3]):[0-5][0-9]-([01][0-9]|2[0-3]):[0-5][0-9]$/
                }
            }
        }
        Line {
            Kirigami.FormData.label: qsTr("Speed in quiet hours:")
            value: quietLimit.value
            standard: page.standard.quiet_limit / 1024
            defaultText: quietLimit.textFromValue(standard, quietLimit.locale)
            onPutBack: quietLimit.value = standard
            QQC2.SpinBox {
                id: quietLimit

                enabled: quietHours.text !== ""
                from: 0
                to: 1000000
                stepSize: 256
                editable: true
                value: Math.round((page.settings.quiet_limit ?? 0) / 1024)
                textFromValue: v => v === 0 ? qsTr("Hold downloads") : qsTr("%1 KiB/s").arg(v)
                valueFromText: t => parseInt(t) || 0
            }
        }
        Hint {
            text: qsTr("During these hours downloads slow to this speed, or wait until they end. Downloads from apps still run.")
        }

        Kirigami.Separator {
            Kirigami.FormData.isSection: true
            Kirigami.FormData.label: qsTr("Network")
        }
        SwitchLine {
            Kirigami.FormData.label: qsTr("Metered connections:")
            box: metered
            standard: page.standard.pause_on_metered
            QQC2.Switch {
                id: metered

                text: qsTr("Pause downloads")
                checked: page.settings.pause_on_metered
            }
        }
        Hint {
            text: qsTr("Downloads continue by themselves once you are on an unmetered network again.")
        }
        Line {
            Kirigami.FormData.label: qsTr("Proxy:")
            value: proxyField.text.trim()
            standard: page.standard.proxy
            defaultText: proxyField.placeholderText
            onPutBack: proxyField.text = standard
            QQC2.TextField {
                id: proxyField

                Layout.preferredWidth: Kirigami.Units.gridUnit * 14
                placeholderText: qsTr("System proxy")
                text: page.settings.proxy ?? ""
            }
        }
        Hint {
            text: qsTr("Empty follows the system. none goes direct. Or an address like socks5h://127.0.0.1:9050 or http://proxy:3128; socks5h also sends name lookups through the proxy.")
        }

        Kirigami.Separator {
            Kirigami.FormData.isSection: true
            Kirigami.FormData.label: qsTr("Security")
        }
        SwitchLine {
            Kirigami.FormData.label: qsTr("Antivirus:")
            box: antivirus
            standard: page.standard.scan_downloads
            QQC2.Switch {
                id: antivirus

                text: qsTr("Scan downloads with oysterAV")
                checked: page.settings.scan_downloads === true
            }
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
