// uq-copy 1.0.0
// "Copy to clipboard" as a Kirigami action, for a Kirigami.InlineMessage that reports an error
// (its `actions`) or any toolbar: puts `copyText` (the whole message with its code or id) on the
// clipboard and shows a tick for a moment. The same job as UqCopy.qml, for apps drawn with
// Kirigami. Vendor it unchanged into the QML module that uses it.
//
//     Kirigami.InlineMessage {
//         type: Kirigami.MessageType.Error
//         actions: [UqCopyAction { copyText: msg.text }]
//     }
import QtQuick
import org.kde.kirigami as Kirigami

Kirigami.Action {
    id: action

    // What goes on the clipboard: the whole message, its code and id, as plain text.
    property string copyText: ""
    // How long the tick shows, in ms.
    property int tickFor: 1500
    // On for a moment after a copy.
    readonly property bool copied: tick.running

    // Put `copyText` on the clipboard now; false when there was nothing to copy.
    function copyNow() {
        if (action.copyText === "")
            return false;
        clip.text = action.copyText;
        clip.selectAll();
        clip.copy();
        clip.text = "";
        tick.restart();
        return true;
    }

    text: copied ? "Copied" : "Copy to clipboard"
    tooltip: text
    icon.name: copied ? "checkmark" : "edit-copy"
    displayHint: Kirigami.DisplayHint.IconOnly
    visible: copyText !== ""
    onTriggered: copyNow()

    readonly property TextEdit clip: TextEdit {
        visible: false
        textFormat: TextEdit.PlainText
    }
    readonly property Timer tick: Timer {
        interval: action.tickFor
    }
}
