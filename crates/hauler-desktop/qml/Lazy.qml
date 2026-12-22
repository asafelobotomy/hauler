import QtQuick

// A dialog, menu or page that is built the first time it is wanted, so opening the window doesn't
// wait for it: `Lazy { id: about; AboutDialog {} }`, then `about.get().open()`.
// Inside, an unqualified name finds the dialog's and this Loader's own members (`item`, `status`,
// `source`, a Menu's `removeAction`) before an outer id: give such ids another name.
Loader {
    id: lazy
    default property alias wanted: lazy.sourceComponent
    // Built and open right now.
    readonly property bool showing: item !== null && item.visible
    active: false
    function get() {
        active = true;
        return item;
    }
}
