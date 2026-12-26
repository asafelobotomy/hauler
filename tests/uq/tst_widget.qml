// Hauler's bar widget (uq/widgets/hauler) with a stand-in ctx: what its popup lists, and what its
// buttons call.
import QtQuick
import QtTest

Item {
    id: root
    width: 400
    height: 700

    property var calls: []
    property var replies: ({})
    property var signalHandler: null

    Component {
        id: plainText
        Text { textFormat: Text.PlainText }
    }

    readonly property var ctx: ({
        Theme: { text: "#eeeeee", textMuted: "#999999", accent: "#3daee9", overlay: "#333333", surfaceAlt: "#222222",
                 error: "#ff5555", radius: 8 },
        UqText: plainText,
        openPopup: function () { popup.sourceComponent = widget.item.popup; popup.item.ctx = root.ctx; },
        dbus: {
            get: function (cb) { cb({ value: root.replies.props || {} }); },
            onProps: function (cb) {},
            onSignal: function (cb) { root.signalHandler = cb; },
            call: function (method, args, cb) {
                root.calls = root.calls.concat([method]);
                cb(root.replies[method] === undefined ? { error: "UnknownMethod" } : { value: root.replies[method] });
            }
        }
    })

    Loader {
        id: widget
        width: 26
        height: 26
    }
    Loader {
        id: popup
        y: 40
    }

    TestCase {
        name: "HaulerWidget"
        when: windowShown

        function init() {
            root.calls = [];
            root.replies = { Queue: {}, Recent: {} };
        }
        function cleanup() {
            popup.sourceComponent = undefined;
            widget.source = "";
        }

        function open() {
            widget.setSource("../../uq/widgets/hauler/Widget.qml", { ctx: root.ctx });
            compare(widget.status, Loader.Ready);
            mouseClick(widget);
            verify(popup.item);
        }
        function all(item, name) {
            var out = [];
            for (var i = 0; i < item.children.length; i++) {
                var c = item.children[i];
                if (c.objectName === name && c.visible)
                    out.push(c);
                out = out.concat(all(c, name));
            }
            return out;
        }
        function texts(item) {
            var out = [];
            for (var i = 0; i < item.children.length; i++) {
                var c = item.children[i];
                if (c.textFormat !== undefined && c.visible)
                    out.push(c.text);
                else
                    out = out.concat(texts(c));
            }
            return out;
        }
        function ago(seconds) {
            return Math.floor(Date.now() / 1000) - seconds;
        }
        function done(name, seconds, harmful) {
            return { id: "1", name: name, size: 2 * 1024 * 1024, finished: ago(seconds), harmful: harmful === true };
        }

        function test_current_and_recent() {
            root.replies = {
                props: { ActiveCount: 1, QueuedCount: 0, BytesDone: 25, BytesTotal: 100 },
                Queue: { "000": { id: "9", name: "now.iso", state: "running", received: 25, size: 100, speed: 1024 } },
                // The keys give the order, whatever order they come in.
                Recent: { "001": done("b.zip", 7200), "000": done("<b>a</b>.zip", 300), "002": done("c.zip", 90000, true) }
            };
            open();
            compare(texts(all(popup.item, "current")[0]), ["now.iso", "25% · running · 1.0 KiB/s"]);
            var recent = all(popup.item, "recent").map(texts);
            compare(recent, [["<b>a</b>.zip", "2.0 MiB · 5 min ago"], ["b.zip", "2.0 MiB · 2 h ago"],
                             ["c.zip", "2.0 MiB · 1 day ago · may be harmful"]]);
            compare(all(popup.item, "note").length, 0);
            compare(all(popup.item, "recent-title").length, 1);
        }

        function test_long_queue_is_counted() {
            var q = {};
            for (var i = 0; i < 8; i++)
                q["00" + i] = { id: String(i), name: i + ".bin", state: "queued", received: 0, size: 0, speed: 0 };
            root.replies = { Queue: q, Recent: { "000": done("a.zip", 5) } };
            open();
            compare(all(popup.item, "current").length, 5);
            compare(texts(all(popup.item, "more")[0]), ["and 3 more"]);
            compare(texts(all(popup.item, "recent")[0])[1], "2.0 MiB · just now");
        }

        function test_nothing_yet() {
            open();
            compare(texts(all(popup.item, "note")[0]), ["Nothing downloading"]);
            compare(all(popup.item, "recent-title").length, 0);
        }

        // Updated, but the haulerd from before the update still runs.
        function test_older_haulerd() {
            root.replies = { Queue: {} };
            open();
            compare(texts(all(popup.item, "note")[0]), ["Nothing downloading"]);
            compare(all(popup.item, "recent-title").length, 0);
        }

        function test_follows_signals() {
            open();
            root.replies = { Queue: {}, Recent: { "000": done("new.zip", 1) } };
            root.signalHandler("Changed", ["settings"]);
            compare(all(popup.item, "recent").length, 0);
            root.signalHandler("Finished", ["1", "new.zip", true]);
            tryVerify(function () { return all(popup.item, "recent").length === 1; });
            root.replies = { Queue: {}, Recent: {} };
            root.signalHandler("Changed", ["history"]);
            tryVerify(function () { return all(popup.item, "recent").length === 0; });
        }

        function test_buttons() {
            open();
            root.replies = { Queue: {}, Recent: {}, PauseAll: null, ResumeAll: null };
            var buttons = all(popup.item, "button");
            compare(buttons.length, 2);
            tryVerify(function () { return buttons[1].x > buttons[0].width; });
            mouseClick(buttons[0]);
            mouseClick(buttons[1]);
            verify(root.calls.indexOf("PauseAll") >= 0 && root.calls.indexOf("ResumeAll") > root.calls.indexOf("PauseAll"));
        }
    }
}
