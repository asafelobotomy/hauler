// hauler's downloads widget for uQ's bar (docs/integrating.md in the uQ repository).
// The icon: a download arrow, with a progress ring around it while anything downloads (a
// spinning arc while the total size is unknown). Clicking it opens what downloads now and the
// last files that finished.
// Every string goes through ctx.UqText as plain text. Everything else goes through ctx.dbus,
// which reaches only what widget.toml lists on org.hauler.Hauler1.
import QtQuick

Item {
    id: widget

    property var ctx
    property int active: 0
    property int queued: 0
    property real bytesDone: 0
    property real bytesTotal: 0
    // Unfinished downloads from Queue(), in order: [{id, name, state, received, size, speed}].
    property var queue: []
    // The last completed downloads from Recent(), newest first: [{id, name, size, finished, harmful}].
    property var recent: []
    property string problem: ""
    // Unix seconds, kept current while the popup is open, for "5 min ago".
    property real now: Date.now() / 1000

    // The popup lists this many unfinished downloads; the rest are counted.
    readonly property int queueShown: 5
    readonly property bool busy: active > 0 || queued > 0
    // 0-1, or -1 while the total size is unknown.
    readonly property real fraction: bytesTotal > 0 ? Math.min(1, bytesDone / bytesTotal) : -1

    function apply(p) {
        if (!p)
            return;
        if (p.ActiveCount !== undefined)
            active = Number(p.ActiveCount);
        if (p.QueuedCount !== undefined)
            queued = Number(p.QueuedCount);
        if (p.BytesDone !== undefined)
            bytesDone = Number(p.BytesDone);
        if (p.BytesTotal !== undefined)
            bytesTotal = Number(p.BytesTotal);
    }

    function refreshQueue() {
        ctx.dbus.call("Queue", [], function (r) {
            if (r.error) {
                widget.problem = String(r.error);
                return;
            }
            widget.problem = "";
            widget.queue = widget.entries(r.value);
        });
    }

    // A haulerd from before Recent() (updated but not restarted yet) answers an error: no list then.
    function refreshRecent() {
        ctx.dbus.call("Recent", [], function (r) {
            widget.recent = r.error ? [] : widget.entries(r.value);
        });
    }

    // The entries of a reply keyed "000", "001", …, in that order.
    function entries(reply) {
        var map = reply || {};
        return Object.keys(map).sort().map(function (k) { return map[k]; });
    }

    function callAll(method) {
        ctx.dbus.call(method, [], function (r) {
            widget.problem = r.error ? String(r.error) : "";
            widget.refreshQueue();
        });
    }

    function sizeText(bytes) {
        var units = ["B", "KiB", "MiB", "GiB", "TiB"];
        var n = Number(bytes), i = 0;
        while (n >= 1024 && i < units.length - 1) {
            n /= 1024;
            i++;
        }
        return (i === 0 ? n.toFixed(0) : n.toFixed(1)) + " " + units[i];
    }

    function entryLine(e) {
        var size = Number(e.size), got = Number(e.received);
        var parts = [String(e.state)];
        if (size > 0)
            parts.unshift(Math.floor(got * 100 / size) + "%");
        if (e.state === "running" && Number(e.speed) > 0)
            parts.push(sizeText(e.speed) + "/s");
        return parts.join(" · ");
    }

    function agoText(then) {
        var s = Math.max(0, now - then);
        if (s < 60)
            return "just now";
        if (s < 3600)
            return Math.floor(s / 60) + " min ago";
        if (s < 86400)
            return Math.floor(s / 3600) + " h ago";
        var days = Math.floor(s / 86400);
        return days === 1 ? "1 day ago" : days + " days ago";
    }

    function recentLine(e) {
        var parts = [];
        if (Number(e.size) > 0)
            parts.push(sizeText(e.size));
        if (Number(e.finished) > 0)
            parts.push(agoText(Number(e.finished)));
        if (e.harmful === true)
            parts.push("may be harmful");
        return parts.join(" · ");
    }

    Component.onCompleted: {
        ctx.dbus.get(function (r) {
            if (r.error)
                widget.problem = String(r.error);
            else
                widget.apply(r.value);
        });
        ctx.dbus.onProps(function (changed) { widget.apply(changed); });
        ctx.dbus.onSignal(function (member, args) {
            if (member === "Finished")
                widget.refreshQueue();
            // "history": a download left the list, or was scanned.
            if (member === "Finished" || (member === "Changed" && args && args[0] === "history"))
                widget.refreshRecent();
        });
    }

    onBusyChanged: ring.requestPaint()
    onFractionChanged: ring.requestPaint()

    Rectangle {
        anchors.fill: parent
        radius: widget.ctx ? Math.max(0, widget.ctx.Theme.radius - 2) : 4
        color: mouse.containsMouse && widget.ctx ? widget.ctx.Theme.overlay : "transparent"
    }

    // The ring, and the arrow inside it.
    Canvas {
        id: ring
        anchors.centerIn: parent
        width: 20
        height: 20
        property real spin

        onPaint: {
            var g = getContext("2d");
            g.reset();
            if (!widget.ctx)
                return;
            var t = widget.ctx.Theme, c = width / 2, r = c - 1.5;
            g.lineWidth = 2;
            g.lineCap = "round";
            if (widget.busy) {
                g.strokeStyle = String(t.overlay);
                g.beginPath();
                g.arc(c, c, r, 0, 2 * Math.PI);
                g.stroke();
                g.strokeStyle = String(t.accent);
                g.beginPath();
                if (widget.fraction >= 0) {
                    var start = -Math.PI / 2;
                    g.arc(c, c, r, start, start + 2 * Math.PI * Math.max(0.02, widget.fraction));
                } else {
                    g.arc(c, c, r, spin, spin + Math.PI / 2);
                }
                g.stroke();
            }
            // The arrow: a stem and a head over a tray.
            g.strokeStyle = String(widget.busy ? t.accent : t.text);
            g.lineWidth = 1.5;
            g.beginPath();
            g.moveTo(c, c - 5);
            g.lineTo(c, c + 2);
            g.moveTo(c - 3.5, c - 1.5);
            g.lineTo(c, c + 2);
            g.lineTo(c + 3.5, c - 1.5);
            g.moveTo(c - 4.5, c + 5);
            g.lineTo(c + 4.5, c + 5);
            g.stroke();
        }

        NumberAnimation on spin {
            running: widget.busy && widget.fraction < 0
            from: 0
            to: 2 * Math.PI
            duration: 1200
            loops: Animation.Infinite
        }
        onSpinChanged: requestPaint()
    }

// uq-nav: uQ's bar walk (Super+B, or a controller) reaches a bar widget's and its popup's MouseAreas and presses them
    MouseArea {
        id: mouse
        anchors.fill: parent
        hoverEnabled: true
        onClicked: {
            widget.now = Date.now() / 1000;
            widget.refreshQueue();
            widget.refreshRecent();
            widget.ctx.openPopup();
        }
    }

    // A line of plain text, as wide as `width`.
    component Line: Loader {
        id: line
        property var ctx
        property string text
        property color color: ctx ? ctx.Theme.text : "white"
        property bool bold: false
        property int elide: Text.ElideRight
        sourceComponent: ctx ? ctx.UqText : null
        onLoaded: {
            item.width = Qt.binding(function () { return line.width; });
            item.text = Qt.binding(function () { return line.text; });
            item.color = Qt.binding(function () { return line.color; });
            item.elide = Qt.binding(function () { return line.elide; });
            item.font.bold = line.bold;
        }
    }

    // What downloads now and the last files that finished, under the bar icon.
    property Component popup: Component {
        Item {
            id: pop
            property var ctx
            readonly property color muted: ctx ? ctx.Theme.textMuted : "gray"
            readonly property color error: ctx ? ctx.Theme.error : "red"
            implicitWidth: 300
            implicitHeight: column.implicitHeight + 16

            Timer {
                interval: 1000
                running: true
                repeat: true
                onTriggered: {
                    widget.now = Date.now() / 1000;
                    widget.refreshQueue();
                }
            }

            Column {
                id: column
                x: 8
                y: 8
                width: pop.width - 16
                spacing: 6

                Line {
                    objectName: "summary"
                    ctx: pop.ctx
                    width: column.width
                    bold: true
                    text: {
                        if (!widget.busy)
                            return "Downloads";
                        var s = widget.active + " running";
                        if (widget.queued > 0)
                            s += ", " + widget.queued + " queued";
                        if (widget.bytesTotal > 0)
                            s += " · " + widget.sizeText(widget.bytesDone) + " of " + widget.sizeText(widget.bytesTotal);
                        return s;
                    }
                }
                Line {
                    objectName: "note"
                    ctx: pop.ctx
                    width: column.width
                    visible: widget.queue.length === 0 || widget.problem !== ""
                    color: pop.muted
                    text: widget.problem !== "" ? widget.problem : "Nothing downloading"
                }

                Repeater {
                    model: widget.queue.slice(0, widget.queueShown)
                    delegate: Column {
                        id: row
                        required property var modelData
                        objectName: "current"
                        width: column.width
                        spacing: 2

                        Line {
                            ctx: pop.ctx
                            width: row.width
                            elide: Text.ElideMiddle
                            text: String(row.modelData.name)
                        }
                        Rectangle {
                            width: row.width
                            height: 3
                            radius: 1.5
                            color: pop.ctx ? pop.ctx.Theme.overlay : "gray"
                            Rectangle {
                                readonly property real size: Number(row.modelData.size)
                                width: size > 0 ? parent.width * Math.min(1, Number(row.modelData.received) / size) : 0
                                height: parent.height
                                radius: parent.radius
                                color: row.modelData.state === "failed" ? pop.error
                                    : pop.ctx ? pop.ctx.Theme.accent : "white"
                            }
                        }
                        Line {
                            ctx: pop.ctx
                            width: row.width
                            color: pop.muted
                            text: widget.entryLine(row.modelData)
                        }
                    }
                }
                Line {
                    objectName: "more"
                    ctx: pop.ctx
                    width: column.width
                    visible: widget.queue.length > widget.queueShown
                    color: pop.muted
                    text: "and " + (widget.queue.length - widget.queueShown) + " more"
                }

                Row {
                    spacing: 6
                    Repeater {
                        model: [
                            { label: "Pause all", method: "PauseAll" },
                            { label: "Resume all", method: "ResumeAll" }
                        ]
                        delegate: Rectangle {
                            id: button
                            objectName: "button"
                            required property var modelData
                            width: caption.width + 16
                            height: 24
                            radius: pop.ctx ? Math.max(0, pop.ctx.Theme.radius - 4) : 4
                            color: pop.ctx ? (press.containsMouse ? pop.ctx.Theme.overlay : pop.ctx.Theme.surfaceAlt)
                                           : "gray"
                            Loader {
                                id: caption
                                anchors.centerIn: parent
                                sourceComponent: pop.ctx ? pop.ctx.UqText : null
                                onLoaded: item.text = button.modelData.label
                            }
// uq-nav: uQ's bar walk (Super+B, or a controller) reaches a bar widget's and its popup's MouseAreas and presses them
                            MouseArea {
                                id: press
                                anchors.fill: parent
                                hoverEnabled: true
                                onClicked: widget.callAll(button.modelData.method)
                            }
                        }
                    }
                }

                Rectangle {
                    width: column.width
                    height: 1
                    visible: widget.recent.length > 0
                    color: pop.ctx ? pop.ctx.Theme.overlay : "gray"
                }
                Line {
                    objectName: "recent-title"
                    ctx: pop.ctx
                    width: column.width
                    visible: widget.recent.length > 0
                    bold: true
                    text: "Last downloaded"
                }
                Repeater {
                    model: widget.recent
                    delegate: Column {
                        id: done
                        required property var modelData
                        objectName: "recent"
                        width: column.width

                        Line {
                            ctx: pop.ctx
                            width: done.width
                            elide: Text.ElideMiddle
                            text: String(done.modelData.name)
                        }
                        Line {
                            ctx: pop.ctx
                            width: done.width
                            color: done.modelData.harmful === true ? pop.error : pop.muted
                            text: widget.recentLine(done.modelData)
                        }
                    }
                }
            }
        }
    }
}
