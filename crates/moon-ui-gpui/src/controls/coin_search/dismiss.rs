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

/// Keeps the Escape interceptor alive for as long as the list is drawn.
struct EscapeWatch(#[allow(dead_code)] Subscription);

/// Close `list` on a press outside it and its field, and on Escape wherever the focus is.
///
/// The press still does its own work, except where a click is an order: there it only closes the
/// list. A press on a chart goes no further. A press on a book of the Exchange books panel leaves
/// the mark both surfaces refuse to trade on (`Backend::last_chart_close`).
///
/// Presses are seen in the capture phase, before a popover trigger can stop them, and Escape is
/// intercepted before the hotkeys, where it would close the active chart. An armed Sells-to-zone
/// mode still comes first, as in every window: that press only leaves the mode.
///
/// Args:
///     list: The drawn list, or the box that holds both the list and its field.
///     field: Where the field stands; its default when the field is inside `list`.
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
    backend: &Entity<Backend>,
    window: &mut Window,
    cx: &mut App,
    close: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> Stateful<Div> {
    let owner = window.window_handle();
    let on_escape = close.clone();
    let armed = backend.clone();
    window.use_keyed_state("coin-search-escape", cx, move |_, cx| {
        EscapeWatch(cx.intercept_keystrokes(move |ev, window, cx| {
            if window.window_handle() != owner {
                return;
            }
            let key = KeyDownEvent {
                keystroke: ev.keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            };
            if crate::hotkeys::escape_leaves_sells_zone(&key, &armed, cx) {
                cx.stop_propagation();
            } else if key.keystroke.key == "escape" && !key.keystroke.modifiers.modified() {
                on_escape(window, cx);
                cx.stop_propagation();
            }
        }))
    });
    let field = field.clone();
    let backend = backend.clone();
    let swallow = Rc::new(Cell::new(false));
    let swallowed = swallow.clone();
    list.on_mouse_down_out(move |ev, window, cx| {
        if field.holds(ev.position) {
            return;
        }
        close(window, cx);
        if crate::hotkeys::chart_hovered(&backend, cx) {
            swallow.set(true);
        } else {
            let mark = crate::panels::chart::click_series::list_close_mark(
                moon_chart::paint::now_unix_ms(),
                crate::panels::chart::screen_pos(window, ev.position),
            );
            backend.update(cx, |b, _| b.last_chart_close = Some(mark));
        }
    })
    // Stopped in the bubble phase: every capture listener of the window still sees the press. The
    // list is painted over the charts, so this runs before theirs.
    .child(crate::window::input_hook::window_mouse_hook(
        move |_: &MouseDownEvent, phase, _: &mut Window, cx| {
            if phase == DispatchPhase::Bubble && swallowed.take() {
                cx.stop_propagation();
            }
        },
    ))
}
