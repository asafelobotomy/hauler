// uq-wheel 1.0.0 (see uqwheel.h)
#include "uqwheel.h"

#include <algorithm>

#include <QCoreApplication>
#include <QEvent>
#include <QList>
#include <QPointF>
#include <QQuickItem>
#include <QQuickWindow>
#include <QVariant>
#include <QWheelEvent>

namespace uqwheel {
namespace {

// Qt Quick Controls' types that take the wheel to change their value. Styles subclass them in
// QML, so match by C++ base class.
bool holdsValue(const QObject *item)
{
    static const char *const kinds[] = {
        "QQuickComboBox", "QQuickSlider", "QQuickRangeSlider", "QQuickSpinBox",
        "QQuickDial",     "QQuickTumbler", "QQuickTabBar",
    };
    for (const char *kind : kinds) {
        if (item->inherits(kind))
            return !item->property("uqWheelChanges").toBool();
    }
    return false;
}

enum class Found { Nothing, Control, View };

// Who would get a wheel event at `scenePos`, asked in the order Qt offers it: the items on top
// first, children before their parent. `Control`: a value control (in `*control`), which is
// asked before anything inside it, so a tab bar's own list doesn't count as a view. `View`: a
// scrolling view or a popup, which keeps the wheel as it always did.
Found wheelTaker(QQuickItem *item, QPointF scenePos, QQuickItem **control)
{
    if (!item->isVisible())
        return Found::Nothing;
    const bool inside = item->contains(item->mapFromScene(scenePos));
    if (!inside && item->clip())
        return Found::Nothing;
    if (inside && holdsValue(item)) {
        *control = item;
        return Found::Control;
    }
    QList<QQuickItem *> children = item->childItems();
    std::stable_sort(children.begin(), children.end(),
                     [](const QQuickItem *a, const QQuickItem *b) { return a->z() < b->z(); });
    for (auto it = children.crbegin(); it != children.crend(); ++it) {
        const Found found = wheelTaker(*it, scenePos, control);
        if (found != Found::Nothing)
            return found;
    }
    if (inside && item->isEnabled() && (item->inherits("QQuickFlickable") || item->inherits("QQuickPopupItem")))
        return Found::View;
    return Found::Nothing;
}

class QuickGuard : public QObject
{
public:
    using QObject::QObject;

protected:
    bool eventFilter(QObject *watched, QEvent *event) override
    {
        if (event->type() != QEvent::Wheel || m_sending)
            return false;
        auto *window = qobject_cast<QQuickWindow *>(watched);
        if (!window)
            return false;
        auto *wheel = static_cast<QWheelEvent *>(event);
        QQuickItem *control = nullptr;
        if (wheelTaker(window->contentItem(), wheel->position(), &control) != Found::Control)
            return false;
        // Hand the wheel to the views the control sits in, innermost first, as Qt would have
        // had the control ignored it. With none (or none that can move), the wheel does nothing.
        m_sending = true;
        for (QQuickItem *i = control->parentItem(); i; i = i->parentItem()) {
            if (!i->inherits("QQuickFlickable") || !i->isEnabled())
                continue;
            QWheelEvent copy(i->mapFromScene(wheel->position()), wheel->globalPosition(), wheel->pixelDelta(),
                             wheel->angleDelta(), wheel->buttons(), wheel->modifiers(), wheel->phase(),
                             wheel->inverted(), wheel->source(), wheel->pointingDevice());
            copy.setTimestamp(wheel->timestamp());
            copy.ignore();
            QCoreApplication::sendEvent(i, &copy);
            if (copy.isAccepted())
                break;
        }
        m_sending = false;
        wheel->accept();
        return true;
    }

private:
    bool m_sending = false;
};

} // namespace

void guardQuick()
{
    QCoreApplication *app = QCoreApplication::instance();
    if (!app || app->property("uqWheelQuickGuard").toBool())
        return;
    app->setProperty("uqWheelQuickGuard", true);
    app->installEventFilter(new QuickGuard(app));
}

} // namespace uqwheel

void uqwheel_guard_quick(void)
{
    uqwheel::guardQuick();
}
