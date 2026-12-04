// uq-wheel 1.0.0
//
// The mouse wheel only scrolls. Over a control that holds a value (a combo box, slider, spin box,
// dial, tumbler or tab bar) the wheel would change that value, so a page scrolled with the
// pointer passing over its controls changes settings nobody chose. With this guard installed the
// control never sees the wheel: the page under it scrolls instead, as it does beside the control.
// An open drop-down list, a text area and every other scrolling view work as before.
//
// Vendor uqwheel.h with uqwheel_quick.cpp (Qt Quick; needs Qt Core, Gui and Quick) and/or
// uqwheel_widgets.cpp (Qt Widgets) unchanged (see uQ's native/uq-wheel/README.md), and call the
// matching function once, after creating the application object. A second call does nothing.
// A control that must keep the wheel (a player's volume slider) opts out with a property:
//     property bool uqWheelChanges: true              (QML)
//     widget->setProperty("uqWheelChanges", true);    (Widgets)
//
// From Rust (or C) the same two calls have C names, to declare in an `extern "C"` block:
//     unsafe extern "C" { fn uqwheel_guard_quick(); }
#pragma once

namespace uqwheel {
// Qt Quick windows of this application. Defined in uqwheel_quick.cpp.
void guardQuick();
// Qt Widgets of this application. Defined in uqwheel_widgets.cpp.
void guardWidgets();
}

extern "C" {
void uqwheel_guard_quick(void);   // uqwheel::guardQuick()
void uqwheel_guard_widgets(void); // uqwheel::guardWidgets()
}
