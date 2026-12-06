import QtQuick
import QtQuick.Controls as QQC2

// What happens when an app or the browser hands Hauler a download (the daemon's handoff_*
// settings): Off (it downloads itself), In the background, Open Hauler, and Ask first (browser only).
QQC2.ComboBox {
    id: box

    // Whether "Ask first" is offered: only for downloads a person started.
    required property bool ask
    required property string current

    textRole: "text"
    valueRole: "value"
    model: [
        { value: "off", text: qsTr("Off: it downloads itself") },
        { value: "headless", text: qsTr("In the background") },
        { value: "window", text: qsTr("In the background and open Hauler") }
    ].concat(box.ask ? [{ value: "ask", text: qsTr("Ask first, with the Add dialog") }] : [])
    Component.onCompleted: currentIndex = Math.max(0, indexOfValue(box.current))
}
