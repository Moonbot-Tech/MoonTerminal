//! What ends an open coin list from outside it: a press anywhere else and Escape.

use std::cell::Cell;
use std::rc::Rc;

use super::*;

/// Where the search field stands in the frame that drew it.
///
/// The field and its list are separate elements, so the list alone would take a press on the field
/// for a press outside.
#[derive(Clone, Default)]
pub(crate) struct FieldSpot(Rc<Cell<Bounds<Pixels>>>);

impl FieldSpot {
    /// An invisible element that records the bounds of the `relative` field it is a child of.
    pub(crate) fn probe(&self) -> impl IntoElement + use<> {
        let spot = self.0.clone();
        div()
            .debug_selector(|| "coin-field".into())
            .absolute()
            .inset_0()
            .child(canvas(move |bounds, _, _| spot.set(bounds), |_, _, _, _| ()).size_full())
    }

    /// Whether `at` lies on the field.
    fn holds(&self, at: Point<Pixels>) -> bool {
        self.0.get().contains(&at)
    }
}

/// What the press that closes a list does to the thing under it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClosingPress {
    /// It still does its own work there, except on a chart.
    Passes,
    /// It only closes the list.
    Swallowed,
}

/// The last press in the window of an open list.
#[derive(Clone, Copy, Default)]
struct LastPress {
    /// Its screen position.
    at: Option<(f32, f32)>,
    /// Whether the list has not been drawn since the button went down or up. A key changes nothing
    /// here: it may come after the press that closed the list and before the frame that shows it.
    undrawn: bool,
}

/// Lives for as long as the list is drawn: released with the first frame that has no list.
struct ListWatch {
    _escape: Subscription,
    press: Rc<Cell<LastPress>>,
}

/// Close `list` on a press outside it and its field, and on Escape wherever the focus is.
///
/// `press` says whether the press goes on to what is under it. It never does on a chart, and
/// wherever it lands it leaves the mark on which charts and the rows of the Exchange books panel
/// refuse to trade (`Backend::close_marks`), so the clicks that follow it at once are no order.
///
/// Any other press that ends the list, such as one that picks a coin, leaves that mark as well. It is
/// known by its result: the list was not drawn again after the press. The mark is set with the frame
/// that has no list, so a slow frame does not use up its time.
///
/// Presses are seen in the capture phase, before a popover trigger can stop them, and Escape is
/// intercepted before the hotkeys, where it would close the active chart. An armed Sells-to-zone
/// mode still comes first, as in every window: that press only leaves the mode.
///
/// Args:
///     list: The drawn list, or the box that holds both the list and its field.
///     field: Where the field stands; its default when the field is inside `list`.
///     press: What the closing press does under the list.
///     backend: Shared state naming the chart under the pointer and the armed drawing mode.
///     window: Window the list is drawn in; only its keys close the list.
///     cx: Application context.
///     close: Closes the list and releases the field's keyboard.
///
/// Returns:
///     The same element, armed.
pub(crate) fn dismissible(
    list: Stateful<Div>,
    field: &FieldSpot,
    press: ClosingPress,
    backend: &Entity<Backend>,
    window: &mut Window,
    cx: &mut App,
    close: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> Stateful<Div> {
    let owner = window.window_handle();
    let on_escape = close.clone();
    let armed = backend.clone();
    let marks = backend.clone();
    let watch = window.use_keyed_state("coin-search-watch", cx, move |_, cx| {
        let press = Rc::<Cell<LastPress>>::default();
        cx.on_release(move |watch: &mut ListWatch, cx| {
            if let LastPress {
                at: Some(at),
                undrawn: true,
            } = watch.press.get()
            {
                let now = moon_chart::paint::now_unix_ms();
                marks.update(cx, |b, _| b.close_marks.list_closed(now, at));
            }
        })
        .detach();
        let escape = cx.intercept_keystrokes(move |ev, window, cx| {
            if window.window_handle() != owner
                || crate::shell::editor::gate::is_edited(armed.read(cx), owner)
            {
                return;
            }
            // One press ends one thing: the repeats of the Escape that left the mode below do not
            // go on to the list.
            if ev.is_held && ev.keystroke.key == "escape" {
                cx.stop_propagation();
                return;
            }
            let key = KeyDownEvent {
                keystroke: ev.keystroke.clone(),
                is_held: ev.is_held,
                prefer_character_input: false,
            };
            if crate::hotkeys::escape_leaves_sells_zone(&key, &armed, cx) {
                cx.stop_propagation();
            } else if key.keystroke.key == "escape" && !key.keystroke.modifiers.modified() {
                on_escape(window, cx);
                cx.stop_propagation();
            }
        });
        ListWatch {
            _escape: escape,
            press,
        }
    });
    let pressed = watch.read(cx).press.clone();
    pressed.set(LastPress {
        undrawn: false,
        ..pressed.get()
    });
    let released = pressed.clone();
    let field = field.clone();
    let backend = backend.clone();
    let swallow = Rc::new(Cell::new(false));
    let swallowed = swallow.clone();
    list.on_mouse_down_out(move |ev, window, cx| {
        if field.holds(ev.position) {
            return;
        }
        close(window, cx);
        swallow
            .set(press == ClosingPress::Swallowed || crate::hotkeys::chart_hovered(&backend, cx));
        let now = moon_chart::paint::now_unix_ms();
        let pos = crate::panels::chart::screen_pos(window, ev.position);
        backend.update(cx, |b, _| b.close_marks.list_closed(now, pos));
    })
    // Stopped in the bubble phase: every capture listener of the window still sees the press. The
    // list is painted over what it covers, so this runs before the listeners there.
    .child(crate::window::input_hook::window_mouse_hook(
        move |ev: &MouseDownEvent, phase, window: &mut Window, cx| {
            if phase == DispatchPhase::Capture {
                pressed.set(LastPress {
                    at: Some(crate::panels::chart::screen_pos(window, ev.position)),
                    undrawn: true,
                });
            } else if swallowed.take() {
                cx.stop_propagation();
            }
        },
    ))
    // A button works on the release, and the list may have been drawn while it was held.
    .child(crate::window::input_hook::window_mouse_hook(
        move |_: &MouseUpEvent, phase, _: &mut Window, _| {
            if phase == DispatchPhase::Capture {
                released.set(LastPress {
                    undrawn: true,
                    ..released.get()
                });
            }
        },
    ))
}
