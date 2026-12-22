// uq-changed 1.0.0
// Marks a setting that isn't at its default, the same in every uQ app's settings window as in uQ
// Settings: the row is tinted with a bar at its left edge, and a small button says what the
// default is and puts it back. Vendor this file unchanged (uQ's native/uq-changed/README.md) and
// put one in the row's RowLayout, after the label:
//
//     UqChangedMark {
//         on: Theme.tokens.highlightChanged !== false   // uQ's one switch for all apps
//         changed: App.settings.wrap !== App.defaults.wrap
//         defaultText: "On"
//         accent: Theme.accent
//         onPutBack: App.setSetting("wrap", App.defaults.wrap)
//     }
//
// It takes no room while the setting is at its default. The tint fills the parent item (the
// row) behind its other children.
import QtQuick
import QtQuick.Controls

AbstractButton {
    id: mark

    /// Whether changed settings are marked at all (uq-theme's `highlightChanged`).
    property bool on: true
    /// The setting isn't at its default.
    property bool changed: false
    /// The default in words ("On", "2 seconds"); "" leaves it out.
    property string defaultText: ""
    /// The setting's name, for a screen reader.
    property string settingName: ""
    /// False for a setting that can't be put back from here: the mark shows, the button only
    /// explains.
    property bool canPutBack: true
    property color accent: mark.palette.highlight
    property int radius: 6
    /// How far the tint reaches past the row on the left and right.
    property int overhang: 8

    readonly property bool marked: on && changed
    readonly property string tip: "Changed from the default" + (defaultText !== "" ? " (" + defaultText + ")" : "")

    /// The button was pressed: set the setting to its default.
    signal putBack()

    visible: marked
    z: -1
    implicitWidth: 24
    implicitHeight: 24
    focusPolicy: Qt.TabFocus
    hoverEnabled: true
    Accessible.name: canPutBack ? "Put back the default" + (settingName !== "" ? ": " + settingName : "") : tip
    Accessible.description: tip
    ToolTip.visible: hovered || visualFocus
    ToolTip.delay: 500
    ToolTip.text: tip + (canPutBack ? ". Click to put it back." : "")
    onClicked: {
        if (mark.canPutBack)
            mark.putBack();
    }

    background: Item {
        Rectangle {
            objectName: "changedTint"
            x: -mark.x - mark.overhang
            y: -mark.y
            width: mark.parent ? mark.parent.width + 2 * mark.overhang : 0
            height: mark.parent ? mark.parent.height : 0
            radius: mark.radius
            color: Qt.rgba(mark.accent.r, mark.accent.g, mark.accent.b, 0.09)
            Rectangle {
                width: 3
                radius: 1.5
                anchors.left: parent.left
                anchors.top: parent.top
                anchors.bottom: parent.bottom
                anchors.margins: 0
                anchors.topMargin: 4
                anchors.bottomMargin: 4
                color: mark.accent
            }
        }
        Rectangle {
            anchors.fill: parent
            radius: mark.radius
            color: Qt.rgba(mark.accent.r, mark.accent.g, mark.accent.b, mark.hovered && mark.canPutBack ? 0.22 : 0)
            border.width: mark.visualFocus ? 2 : 0
            border.color: mark.accent
        }
    }

    // An arrow turning back, drawn: an app may have no icon theme and its font no such sign.
    contentItem: Canvas {
        id: arrow
        readonly property color ink: mark.accent
        onInkChanged: requestPaint()
        onPaint: {
            const c = getContext("2d");
            c.reset();
            const s = Math.min(width, height);
            c.translate((width - s) / 2, (height - s) / 2);
            c.scale(s / 24, s / 24);
            c.strokeStyle = arrow.ink;
            c.fillStyle = arrow.ink;
            c.lineWidth = 1.8;
            c.lineCap = "round";
            c.beginPath();
            c.arc(12.5, 12.5, 5, -Math.PI * 0.8, Math.PI * 0.75);
            c.stroke();
            c.beginPath();
            c.moveTo(6, 5.5);
            c.lineTo(6.6, 11.8);
            c.lineTo(12, 8.8);
            c.closePath();
            c.fill();
        }
    }
}
