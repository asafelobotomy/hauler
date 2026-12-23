// The user name and password a server asked for (it answered 401). With "Remember", Hauler keeps
// them in the keyring for that site and uses them by itself next time.
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

Kirigami.PromptDialog {
    id: dialog

    required property var backend
    property int taskId: -1
    property string host: ""

    function openFor(id, url) {
        taskId = id;
        const m = /^https?:\/\/([^/]+)/i.exec(url);
        host = m ? m[1] : "";
        user.text = "";
        password.text = "";
        remember.checked = false;
        open();
    }

    title: qsTr("Log In")
    subtitle: qsTr("%1 asks for a user name and password.").arg(dialog.host.replace(/</g, "<\u2060"))
    standardButtons: Kirigami.Dialog.Ok | Kirigami.Dialog.Cancel
    onOpened: user.forceActiveFocus()
    onAccepted: dialog.backend.login(dialog.taskId, user.text, password.text, remember.checked)

    ColumnLayout {
        spacing: Kirigami.Units.smallSpacing

        QQC2.TextField {
            id: user

            implicitWidth: Kirigami.Units.gridUnit * 20
            placeholderText: qsTr("User name")
            onAccepted: password.forceActiveFocus()
        }
        Kirigami.PasswordField {
            id: password

            Layout.fillWidth: true
            onAccepted: dialog.accept()
        }
        QQC2.CheckBox {
            id: remember

            text: qsTr("Remember for this site (kept in the keyring)")
        }
    }
}
