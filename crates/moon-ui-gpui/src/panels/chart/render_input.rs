//! Chart-slot input handlers for wheel, buttons, pointer motion, and hover.
//!
//! These free functions use the `(this, event, window, cx)` signature expected by the named
//! `cx.listener` registrations in `render.rs`.

use std::time::{Duration, Instant};

use gpui::*;

use crate::chartdx::input;

/// Smallest gap between two drag-driven `cx.notify()` calls.
///
/// 33 ms is the `chart_render_per_chart` ceiling of 30/s that `firetest/verdict.rs` already holds
/// this panel to — a drag is simply the one gesture the storm phases never produce, so it was
/// running at four times the project's own budget unnoticed.
///
/// Deliberately a constant and not the chart's own present interval, which would read better but
/// could never bind: that pacer is fed from a refresh rate clamped to 30 Hz at the low end, so the
/// two differ by at most a third of a millisecond.
const DRAG_NOTIFY_MIN_INTERVAL: Duration = Duration::from_millis(33);

use super::ChartPanel;
use super::trade::TradeMouseButton;

/// Count one press against the series this panel itself saw, for the trading gestures to match.
///
/// Positions are taken in SCREEN pixels, not window ones: the close mark this consults is shared by
/// every window in the process, and window-local coordinates would make an unrelated press in a
/// detached chart window collide with it.
///
/// Args:
///     this: Panel receiving the press.
///     button: Mouse button pressed.
///     native: Click count the window reported, which pairs presses across every chart in it.
///     position: Press position in window coordinates.
///     window: Window the press arrived in, for its screen origin.
///
/// Returns:
///     The click count belonging to this panel (see [`super::ClickSeries`]), or `None` when the
///     press is left over from closing a chart or a coin list and must not trade at all.
fn press_count(
    this: &mut ChartPanel,
    button: MouseButton,
    native: usize,
    position: Point<Pixels>,
    window: &Window,
    cx: &mut Context<ChartPanel>,
) -> Option<usize> {
    let now = moon_chart::paint::now_unix_ms();
    let pos = super::screen_pos(window, position);
    // A press still parked where a × was clicked belongs to that closing, however many charts the
    // reflow has walked under it since, so no gesture may trade on it — not only the double ones,
    // since a single-press binding placed on the middle button or a modifier would sail past a
    // count check.
    let series = &mut this.click_series;
    this.backend.update(cx, |b, _| {
        series.count(button, native, now, pos, &mut b.close_marks)
    })
}

/// Offers a press to the figure-delete gesture, one call per button.
///
/// Returns whether the press belongs to that gesture and must go no further. Every press it owns is
/// consumed, deleting or not: the second press of a double click finds the figure already gone, and
/// letting it fall through would turn one twitchy double click into a delete plus a live order. A
/// press the gesture does NOT own is never swallowed, however the series it lands in was claimed —
/// Shift+middle after a middle-click delete is still the X-scale sync.
///
/// The delete is attempted on every owned press rather than only the first, so two figures stacked
/// under one spot come off in two clicks instead of waiting out the double-click interval.
fn fig_delete_press(
    this: &mut ChartPanel,
    button: TradeMouseButton,
    e: &MouseDownEvent,
    clicks: Option<usize>,
    pos: (f32, f32),
    cx: &mut Context<ChartPanel>,
) -> bool {
    // `clicks` is required for the same reason every other gesture here requires it: `None` marks a
    // press left over from closing a chart, which may act on nothing.
    let Some(count) = clicks else {
        return false;
    };
    if !this.fig_delete_gesture(button, e.modifiers, count, cx) {
        return false;
    }
    let deleted = this.try_fig_delete_click(button, e.modifiers, count, pos, cx);
    if deleted || this.click_series.claimed() {
        this.click_series.claim();
        return true;
    }
    false
}

/// Offers a press to the order-line grab, one call per button.
///
/// Both counts come from the same event here rather than from three call sites: the panel's own
/// count decides a gesture, the window's native one answers "is this the second press of a pair",
/// and a site that passed one where the other belonged would not be caught by anything.
fn grab_order_line(
    this: &mut ChartPanel,
    button: TradeMouseButton,
    e: &MouseDownEvent,
    clicks: Option<usize>,
    pos: (f32, f32),
    cx: &mut Context<ChartPanel>,
) -> bool {
    let grabbed = clicks
        .is_some_and(|count| this.try_start_order_drag(button, count, e.click_count <= 1, pos, cx));
    if grabbed {
        this.sync_native_cursor(cx);
        cx.notify();
        cx.stop_propagation();
    }
    grabbed
}

/// Ends a drag on the release of the button that owns it, one call per button.
fn release_order_drag(
    this: &mut ChartPanel,
    button: TradeMouseButton,
    release_y: Option<f32>,
    cx: &mut Context<ChartPanel>,
) -> bool {
    let released = this.finish_order_drag(button, release_y, cx);
    if released {
        this.sync_native_cursor(cx);
        cx.notify();
        cx.stop_propagation();
    }
    released
}

/// The wheel's own movement, whichever axis the platform filed it under.
///
/// Windows moves a Shift+wheel onto X, because that is what Shift means to a text view: the fork's
/// `handle_mouse_wheel_msg` puts the whole distance in `x` and leaves `y` at zero (the same value,
/// so the sign needs no repair). Reading `y` alone therefore saw NOTHING for any Shift gesture, and
/// `ChartInput::wheel` returns on a zero delta before it looks at anything else — so Shift+wheel
/// panning never fired on Windows at all, though the built-in list, the tour and the settings page
/// have all promised it. Alt+wheel worked, which is why the broken half stayed hidden: the caption
/// names both in one breath.
///
/// The one thing this cannot tell apart is a REAL horizontal wheel — `WM_MOUSEHWHEEL` from a tilt
/// wheel — pressed with Shift, which reaches us in exactly this shape. Losing that is the price;
/// a documented pan that does nothing is the alternative.
///
/// Worked around here rather than in the fork, per the project's rule about editing MoonUI, and
/// noted in `docs-internal/FORK_BUGS.md`.
fn wheel_delta(x: f32, y: f32, modifiers: Modifiers) -> f32 {
    if wheel_reads_x(y, modifiers) { x } else { y }
}

/// Whether [`wheel_delta`] takes this event's distance from X: a Shift gesture the platform moved
/// there. One rule for both callers, because Windows scales an X delta by a different setting
/// ("characters per notch") and the notch conversion has to know which one it is undoing.
fn wheel_reads_x(y: f32, modifiers: Modifiers) -> bool {
    y == 0.0 && modifiers.shift
}

/// Resolve Ctrl+Shift before the Shift/Alt pan gesture, and Ctrl alone before a plain zoom.
///
/// Ctrl+Shift is the 0.6-second super zoom. Shift or Alt pans, including a Windows
/// wheel that the platform moved onto X. Ctrl without those keys is a cursor-anchored
/// zoom that may leave the live edge. Anything else is the unmodified wheel, which
/// keeps a live chart pinned to now.
///
/// Args:
///     modifiers: Modifiers held with the wheel event.
///
/// Returns:
///     The gesture that should consume this wheel delta.
fn wheel_mode(modifiers: Modifiers) -> input::WheelMode {
    if modifiers.control && modifiers.shift {
        input::WheelMode::SuperZoom
    } else if modifiers.shift || modifiers.alt {
        input::WheelMode::Pan
    } else if modifiers.control {
        input::WheelMode::CtrlZoom
    } else {
        input::WheelMode::Zoom
    }
}

/// Whether this LEFT press is the one a Sells-to-zone band is drawn with.
///
/// Called only from `mouse_down_left`, so the button is Left by construction.
///
/// `armed` is the mode. `modifiers.secondary()` is the modifier the band press requires: Ctrl on
/// Windows/Linux and Command on macOS.
///
/// There is no pane test: the band can only be DRAWN on chart space (`figures/mod.rs` refuses
/// outside `chart_gesture_pane_at`), but the press that misses chart space is the one that needs
/// guarding most — under the default `separate_control_zones = true` the order book abuts the
/// plot's right edge, and a Ctrl press aimed at the plot that lands in the book would otherwise
/// fire the default `sell_move_click = LeftCtrl` Move TP against live orders. The mode owns the
/// secondary-modifier left press everywhere, or it owns it nowhere safely.
///
/// The function withholds a left press carrying either the raw `control` bit or the platform's
/// `secondary()` modifier. `secondary()` alone is not enough: `gesture_matches` reads
/// `modifiers.control` directly and never `platform`, and on macOS
/// `set_macos_control_click_as_secondary(false)` (`startup.rs:768`) delivers a genuine Ctrl+Left
/// as Left with `control: true`. So on macOS both Cmd+Left (the band press) and Ctrl+Left
/// (which matches the default `LeftCtrl` bindings) are withheld while armed; on Windows/Linux
/// the two bits are the same key, so the disjunction is a no-op.
///
/// Precedent: `figures/erase.rs` disables the LEFT-bound figure delete while armed with no surface
/// test either — `button == Left && self.sells_zone_armed(cx)`. This function is that same rule,
/// narrowed to the presses that carry the band's modifier.
///
/// Args:
///     armed: Whether Sells-to-zone mode is on.
///     modifiers: The press modifiers. `secondary()` is the band's own press; `control`
///         is the same key off macOS and a trading-only safety net on macOS, where
///         `gesture_matches` still keys `LeftCtrl` off the raw bit.
///
/// Returns:
///     `true` when this left press either belongs to the band or must be withheld from
///         trading anyway.
fn sells_zone_claims_press(armed: bool, modifiers: Modifiers) -> bool {
    armed && (modifiers.control || modifiers.secondary())
}

/// Device-pixel travel that turns a book-zone left press into a chart pan rather than an order
/// click. Same magnitude as the right-button zoom start, so a still click stays a click.
const BOOK_ZONE_PAN_START_PX: f32 = 4.0;

/// A left press in the book zone waiting to see whether it pans or fires as an order click.
pub(super) struct BookZonePress {
    origin: (f32, f32),
    modifiers: Modifiers,
    click_count: usize,
}

/// Whether the pointer has moved far enough from a book-zone press origin to pan the chart.
fn book_zone_press_is_pan(origin: (f32, f32), now: (f32, f32)) -> bool {
    let dx = now.0 - origin.0;
    let dy = now.1 - origin.1;
    dx * dx + dy * dy >= BOOK_ZONE_PAN_START_PX * BOOK_ZONE_PAN_START_PX
}

/// Replay the order-click gestures a book-zone press deferred until it proved not to be a pan.
///
/// Same order as `mouse_down_left`: action click, placement, then the bulk move. The line grab
/// and the start-cross cancel already ran on the press itself.
fn replay_book_zone_order_click(
    this: &mut ChartPanel,
    press: BookZonePress,
    window: &mut Window,
    cx: &mut Context<ChartPanel>,
) -> bool {
    this.input.last_ptr = press.origin;
    this.input.cursor = Some(press.origin);
    this.input.hovered_pane = this.input.pane_at(press.origin.0, press.origin.1);
    if this.try_action_click(
        TradeMouseButton::Left,
        press.modifiers,
        press.click_count,
        window,
        cx,
    ) {
        return true;
    }
    if this.try_place_order_click(
        TradeMouseButton::Left,
        press.modifiers,
        press.click_count,
        press.origin,
        cx,
    ) {
        return true;
    }
    this.try_move_orders_click(
        TradeMouseButton::Left,
        press.modifiers,
        press.click_count,
        press.origin,
        cx,
    )
}

/// Logical pixels of trackpad travel that scroll a label column by one row: about one caption line.
const LABEL_WHEEL_LINE_PX: f32 = 16.0;

/// Scroll the strategy-filter or arbitrage column under the pointer when the wheel carries the
/// binding configured for it; `true` when the event was over such a column and is consumed.
///
/// Over a column the event is consumed even when the column is already at its end, so the chart
/// behind it never pans by surprise; everywhere else the caller's zoom/pan path runs unchanged.
/// One repaint per step that moved the column, never one per event that did not.
fn scroll_label_column(
    this: &mut ChartPanel,
    e: &ScrollWheelEvent,
    pos: (f32, f32),
    dy: f32,
    precise: bool,
    cx: &mut Context<ChartPanel>,
) -> bool {
    let bound = {
        let b = this.backend.read(cx);
        let hk = &b.preview.as_ref().unwrap_or(&b.config).hotkeys;
        hk.label_scroll_wheel
            .matches(e.modifiers.control, e.modifiers.shift, e.modifiers.alt)
    };
    if !bound {
        return false;
    }
    let Some(pane) = this.input.pane_at(pos.0, pos.1) else {
        return false;
    };
    let Some((origin, scale, _)) = this.chart_origin_logical() else {
        return false;
    };
    let Some(row) =
        this.chart
            .label_column_at(pane, pos.0 / scale + origin.0, pos.1 / scale + origin.1)
    else {
        return false;
    };
    if this.label_wheel_target != Some((pane, row)) {
        this.label_wheel_target = Some((pane, row));
        this.label_wheel_accum = 0.0;
    }
    let line_px = LABEL_WHEEL_LINE_PX * this.last_ppp;
    let steps = crate::chartdx::notch_steps(dy, !precise, &mut this.label_wheel_accum, line_px);
    if steps != 0 && this.chart.scroll_label_column(pane, row, steps) {
        cx.notify();
    }
    cx.stop_propagation();
    true
}

/// Routes a wheel event to chart zoom/pan or leaves it for the surrounding stack to scroll.
pub(super) fn scroll_wheel(
    this: &mut ChartPanel,
    e: &ScrollWheelEvent,
    _window: &mut Window,
    cx: &mut Context<ChartPanel>,
) {
    if !this.scene_visible {
        return;
    }
    if cx.has_active_drag() {
        return;
    } // Do not interfere with a dock-panel drag/drop operation.
    this.use_track.note_input(Instant::now());
    if this.main_stack_scroll && this.window_pos_in_glass_zone(e.position) {
        return;
    }
    // A book-only broom pane has no plot to zoom: its X window is one pixel wide, so a wheel here
    // moves nothing on screen and only feeds a nonsense scale to whatever reads the view later.
    // Left unconsumed on purpose, so a surrounding stack scrolls instead.
    if this.orderbook_only {
        return;
    }
    // Chart-design factor: the input container lays the panes out with the engine's geometry,
    // which excludes the UI zoom (`render.rs` caches it beside `set_last_ppp`).
    let sf = this.last_ppp;
    let Some((pos, within)) = this.chart_local(e.position) else {
        return;
    };
    // In an AddToChart stack, wheel input over the left price-axis strip scrolls the stack rather
    // than zooming: leave the event unconsumed so it bubbles to MoonVirtualList. Over the graph or
    // book, handle zoom below and stop propagation so the stack does not scroll too.
    if this.num.is_some()
        && within
        && let Some(idx) = this.input.pane_at(pos.0, pos.1)
        && let Some((_, rect)) = this.input.pane_rects.iter().find(|(i, _)| *i == idx)
        && pos.0 <= rect.x + this.stack_scroll_strip_width(idx) * sf
    {
        return;
    }
    // Lines are a mouse wheel, scaled by each platform its own way; the chart zooms and pans by
    // the notches behind them (`input::notches`). Pixels are precise trackpad/Magic Mouse input,
    // delivered as a continuous inertial stream. Preserve the distinction through `precise` so
    // input.wheel scales them differently. The label column keeps reading the raw lines.
    // `amount` is what input.wheel takes: notches for a wheel, pixels when precise.
    let (dy, precise, amount) = match e.delta {
        ScrollDelta::Lines(p) => {
            let lines = wheel_delta(p.x, p.y, e.modifiers);
            let scale = input::notches::platform_line_scale(wheel_reads_x(p.y, e.modifiers));
            (lines, false, input::notches::notches(lines, scale))
        }
        ScrollDelta::Pixels(p) => {
            let px = wheel_delta(f32::from(p.x), f32::from(p.y), e.modifiers);
            (px, true, px)
        }
    };
    this.input.last_ptr = pos;
    this.input.cursor = if within { Some(pos) } else { None };
    this.input.hovered_pane = this.input.pane_at(pos.0, pos.1);
    this.sync_native_cursor(cx);
    if within && scroll_label_column(this, e, pos, dy, precise, cx) {
        return;
    }
    let fb = this.chart.slot_dev_width();
    let changed = {
        let input = &mut this.input;
        this.chart.with_container_mut(|container| {
            input.wheel(
                amount,
                precise,
                wheel_mode(e.modifiers),
                within,
                container,
                fb,
                sf,
            )
        })
    };
    if changed {
        this.mark_input_changed(cx);
        crate::diag::bump(&crate::diag::CHART_INPUT_NOTIFY);
        cx.notify();
    }
    this.sweep_cancel_hold(cx);
    // Stop propagation in the chart zoom zone so the wheel does not also scroll the stack.
    cx.stop_propagation();
}

/// Zooms the time axis under a trackpad pinch: fingers apart zoom in, around the moment under them.
pub(super) fn pinch(
    this: &mut ChartPanel,
    e: &PinchEvent,
    _window: &mut Window,
    cx: &mut Context<ChartPanel>,
) {
    if !this.scene_visible {
        return;
    }
    if cx.has_active_drag() {
        return;
    }
    this.use_track.note_input(Instant::now());
    if matches!(e.phase, TouchPhase::Started | TouchPhase::Ended) {
        this.input.pinch_reset();
    }
    // A book-only broom pane has no plot to zoom, exactly as for the wheel.
    if this.orderbook_only {
        return;
    }
    let sf = this.last_ppp;
    let Some((pos, within)) = this.chart_local(e.position) else {
        return;
    };
    this.input.last_ptr = pos;
    this.input.cursor = if within { Some(pos) } else { None };
    this.input.hovered_pane = this.input.pane_at(pos.0, pos.1);
    let fb = this.chart.slot_dev_width();
    let changed = {
        let input = &mut this.input;
        this.chart
            .with_container_mut(|container| input.pinch(e.delta, within, container, fb, sf))
    };
    if changed {
        this.mark_input_changed(cx);
        crate::diag::bump(&crate::diag::CHART_INPUT_NOTIFY);
        cx.notify();
    }
    cx.stop_propagation();
}

/// Routes left-button down through caption controls, figures, trading, drag, and navigation.
pub(super) fn mouse_down_left(
    this: &mut ChartPanel,
    e: &MouseDownEvent,
    window: &mut Window,
    cx: &mut Context<ChartPanel>,
) {
    if !this.scene_visible {
        return;
    }
    if cx.has_active_drag() {
        return;
    }
    this.book_zone_press = None;
    // A ruler still held here lost its release outside the slot: a new press is a new gesture, and
    // left alive the ruler would claim the drag that follows — an ordinary pan included.
    this.end_ruler(cx);
    this.drop_cut();
    // Count the press against the series THIS panel saw before a trading gesture reads it as a
    // double click; `e.click_count` pairs presses per window, blind to which chart received them.
    // The `<= 1` gates below stay on the NATIVE count: their question is "is this the second press
    // of a pair", which holds however the pair split between charts. The two that change live
    // state — cancelling an entry, grabbing an order line — additionally require a press this
    // panel is allowed to act on at all, because a press left over from a × is none of its
    // business either, however the window happens to count it. The grab carries its native answer
    // as an argument rather than a condition: its built-in half needs the gate, its configured
    // double-click gestures are exactly the presses the gate rejects.
    let previous = this.click_series.main_press();
    let clicks = press_count(
        this,
        MouseButton::Left,
        e.click_count,
        e.position,
        window,
        cx,
    );
    // Chart-design factor: the input container lays the panes out with the engine's geometry,
    // which excludes the UI zoom (`render.rs` caches it beside `set_last_ppp`).
    let sf = this.last_ppp;
    let Some((pos, within)) = this.chart_local(e.position) else {
        return;
    };
    this.input.last_ptr = pos;
    this.input.cursor = if within { Some(pos) } else { None };
    this.input.hovered_pane = if within {
        this.input.pane_at(pos.0, pos.1)
    } else {
        None
    };
    this.sync_native_cursor(cx);
    // The figure layer reacts only in drawing mode and only to the secondary modifier when starting
    // or grabbing a figure. An ordinary unmodified left click makes try_fig_click return false and
    // continues to trading/navigation, matching Moonbot even while drawing mode is enabled. Outside
    // drawing mode it also returns false immediately. secondary() is Command on macOS and Ctrl on
    // Windows/Linux; macOS Ctrl cannot be used because the OS converts Ctrl+left-click to a right
    // click before the drawing event arrives. An active draft continues without a modifier, so
    // Command/Ctrl is required only on the first click.
    // A Sells-to-zone band is the one draft that does NOT relax the modifier for its later clicks:
    // its finishing click sends a live bulk move, and an unmodified left click on a chart is the
    // trading/navigation gesture. Both of its clicks are held to Ctrl/Command — here for the press
    // and in `try_fig_release` for the drag gesture — which is also how Moonbot's own rectangle is
    // drawn.
    //
    // While the MODE is armed the click-count gate lifts for the press that STARTS a band: band
    // after band is drawn in it, and beginning the next one where the last ended lands inside the
    // system's double-click box, which would otherwise send that press to the trading gestures
    // below instead of to the figure layer. It does NOT lift for the press that FINISHES one — that
    // press sends a live bulk move, and an accidental Ctrl+double-click must not be what sends it.
    // Caption controls come before plot gestures: the filters header folds its module, a
    // filter line opens its strategy or blacklist, and a venue name opens the coin there.
    // Falling through a drawn target could place an order under it.
    if within && this.try_toggle_strategy_filters(pos, cx) {
        cx.stop_propagation();
        return;
    }
    if within && this.try_open_filter_line(pos, window, cx) {
        cx.stop_propagation();
        return;
    }
    if within
        && this.try_open_arb_venue(pos, e.position, super::arb_open::ArbOpen::Chart, window, cx)
    {
        cx.notify();
        cx.stop_propagation();
        return;
    }
    // The cut tool in hand owns the whole press over the plot, before figures and trading: a mark
    // starts wherever its piece does, an order line under it included. It reaches no other surface,
    // so the order book goes on trading.
    if within && this.try_start_cut(pos, cx) {
        if this.fig_settings.take().is_some() {
            cx.notify();
        }
        cx.stop_propagation();
        return;
    }
    let sells_zone_mode = this.sells_zone_armed(cx);
    let starting_band = sells_zone_mode && this.fig_draft.is_none();
    let band_claims = sells_zone_claims_press(sells_zone_mode, e.modifiers);
    if within
        && (e.click_count <= 1 || starting_band)
        && this.try_fig_click(
            pos,
            e.modifiers.secondary()
                || this
                    .fig_draft
                    .as_ref()
                    .is_some_and(|draft| !draft.needs_modifier()),
            e.modifiers.secondary(),
            cx,
        )
    {
        cx.notify();
        cx.stop_propagation();
        return;
    }
    // The press was not the figure layer's, so the drag-release gesture must not be measured
    // against it: a draft's `down` says "the figure layer accepted this press and still holds it",
    // and it is written only by an accepted press. Leaving a stale one behind would let a press
    // refused here — over the order book, outside a pane, or a double-click, which skips the figure
    // layer entirely — release into the plot and finish a figure. For a Sells-to-zone band that
    // release sends a live bulk move; for a gesture-completed tool it invents the vertices the drag
    // was never asked for; and the press that WAS accepted meanwhile pans the chart or drags an
    // order line, which is the pointer the preview would otherwise follow.
    if let Some(d) = this.fig_draft.as_mut() {
        d.down = None;
    }
    // The click was not the figure layer's — but it still moves the selection: onto the figure it
    // landed on, or off when it landed on none, which is what every editor does and what the
    // handles left on screen otherwise contradict. Deliberately here rather than inside
    // `try_fig_click`: that path returns early without the modifier, and this must hold for the
    // ordinary clicks that make up most of them.
    // The settings panel swallows its own input, so a click arriving here landed outside it — the
    // dismissal every popup on this chart uses. It CONSUMES the click: the first click outside an
    // open panel closes it and does nothing else, or dismissing the panel could cancel a live
    // order, place one, or start a drag, depending on where it happened to land.
    if within && e.click_count <= 1 && this.fig_settings.take().is_some() {
        cx.notify();
        cx.stop_propagation();
        return;
    }
    if within && e.click_count <= 1 {
        this.fig_select_on_plain_click(pos, cx);
    }
    // A left-bound figure-delete gesture (`hotkeys.fig_delete_click`) acts here: AFTER the drawing
    // layer, which owns the modifier click that places and grabs figures, and before trading. A
    // setting that names the same gesture as drawing therefore keeps drawing — the press is already
    // spoken for by the time it arrives.
    if within && fig_delete_press(this, TradeMouseButton::Left, e, clicks, pos, cx) {
        cx.stop_propagation();
        return;
    }
    // When the toggle grants chart pan inside the book, a miss on every order line waits to see
    // whether the press moves: movement pans, a still release is the order click. The action,
    // place and move layers therefore skip the press here and run from `mouse_up_left` if it
    // stayed still. The line grab and the start-cross cancel still fire on the press — they
    // already know the pointer is on a line.
    let defer_book_click = within
        && !band_claims
        && this.chart_pan_in_book_zone(cx)
        && this.window_pos_in_control_zone(e.position);
    // The click halves of the keyboard slots, before the trading gestures on every button: a bound
    // action is the user's deliberate choice, and a collision with a placement or move gesture is
    // captioned on the settings page rather than settled here by one silently winning. Off only
    // for the band's own press (`sells_zone_claims_press`), same as the trading gestures below.
    if within
        && !band_claims
        && !defer_book_click
        && clicks.is_some_and(|count| {
            this.try_action_click(TradeMouseButton::Left, e.modifiers, count, window, cx)
        })
    {
        cx.stop_propagation();
        return;
    }
    // Second, only the band's own press is withheld (`sells_zone_claims_press`): a press meant
    // for a band must not place or cancel an order instead. The order book, the reserved strip
    // and a broom pane trade as usual because no band can be drawn there, and on the plot every
    // unmodified, Shift and Alt press trades as before. Deliberately narrower than swallowing
    // the press outright: panning and the open-on-Main double click keep working, so reaching
    // the part of the chart the next band belongs on does not need leaving the mode.
    if within
        && !band_claims
        && !defer_book_click
        && clicks.is_some_and(|count| {
            this.try_place_order_click(TradeMouseButton::Left, e.modifiers, count, pos, cx)
        })
    {
        cx.stop_propagation();
        return;
    }
    // Moonbot's Move Open / Move TP: a click that moves a side of the book onto its price. Placed
    // beside placement above because it is the same kind of gesture — the press names a price, not
    // a line — and before the cancel and drag paths, which are about the line under the pointer.
    if within
        && !band_claims
        && !defer_book_click
        && clicks.is_some_and(|count| {
            this.try_move_orders_click(TradeMouseButton::Left, e.modifiers, count, pos, cx)
        })
    {
        cx.stop_propagation();
        return;
    }
    // Clicking the start cross of an unfilled entry cancels it before drag handling, so dragging
    // never starts from that cross.
    if within
        && !band_claims
        && clicks.is_some()
        && e.click_count <= 1
        && this.try_cancel_order_click(pos, cx)
    {
        cx.notify();
        cx.stop_propagation();
        return;
    }
    // The built-in grab: the plain single left press, whatever modifiers ride along with it. Its
    // own gate lives in `try_start_order_drag`, which is why the native click count is passed on
    // rather than checked here. Withheld only for the band press.
    if within && !band_claims && grab_order_line(this, TradeMouseButton::Left, e, clicks, pos, cx) {
        return;
    }
    // The percent ruler (`hotkeys.ruler_drag`, Shift by default): its modifier on a left press over
    // the plot measures instead of panning. LAST of the layers, so it takes only what would have
    // panned: a key half bound to the same press, the start-cross cancel and the order-line grab —
    // which accepts any modifier — all answer first, and the order book never starts it at all.
    // Any click count: measuring ten times in a row lands presses inside the double-click box.
    if within && !band_claims && this.try_start_ruler(pos, e.modifiers, cx) {
        cx.stop_propagation();
        return;
    }
    // Left clicks in the control area (book/reserved strip) do not open-on-Main. When the toggle
    // grants pan inside that zone, park the press: a later move starts pan, a still release is
    // the order click. Off, the zone is orders only and the press ends here.
    if this.window_pos_in_control_zone(e.position) {
        if defer_book_click {
            if let Some(count) = clicks {
                this.book_zone_press = Some(BookZonePress {
                    origin: pos,
                    modifiers: e.modifiers,
                    click_count: count,
                });
            }
            cx.stop_propagation();
        }
        return;
    }
    // On AddToChart tabs, double-clicking the CHART opens its coin on fullscreen Main.
    let open_on_main =
        this.num.is_some() && within && clicks.is_some() && this.click_series.opens_main(previous);
    let fb = this.chart.slot_dev_width();
    let input_changed = {
        let input = &mut this.input;
        this.chart.with_container_mut(|container| {
            input.mouse_button(
                input::Btn::Left,
                true,
                within,
                open_on_main,
                container,
                sf,
                fb,
            )
        })
    };
    let mut opened_to_main = false;
    if let Some((core, market)) = this.input.pending_to_main.take() {
        let workspace_group = this.workspace_group.clone();
        opened_to_main = this.backend.update(cx, |b, bcx| {
            if !b.workspace_action_allows_core(workspace_group.as_deref(), core) {
                return false;
            }
            b.open_on_main((core, market), true);
            bcx.notify();
            true
        });
    }
    if input_changed || opened_to_main {
        crate::diag::bump(&crate::diag::CHART_INPUT_NOTIFY);
        cx.notify();
    }
}

/// Routes left-button up to finish a figure/order drag or chart navigation.
pub(super) fn mouse_up_left(
    this: &mut ChartPanel,
    e: &MouseUpEvent,
    window: &mut Window,
    cx: &mut Context<ChartPanel>,
) {
    if !this.scene_visible {
        return;
    }
    // Before every early return below: the release ends the gesture whichever branch takes it.
    settle_paced_drag(this, cx);
    // The ruler's release: it was the press's whole gesture, and nothing it measured is kept.
    if this.end_ruler(cx) {
        this.book_zone_press = None;
        cx.stop_propagation();
        return;
    }
    if release_cut(this, e, window, cx) {
        return;
    }
    // A draw-drag-release gesture (Command/Ctrl down, drag, release) completes a segment/channel
    // without a second click. A stationary click is not a drag gesture and waits for click two.
    let release = this.chart_local(e.position);
    if let Some((pos, within)) = release {
        if this.fig_drag.is_some() {
            this.update_fig_pointer(pos, within, true, e.modifiers.secondary(), cx);
        }
        if this.try_fig_release(pos, e.modifiers.secondary(), cx) {
            this.book_zone_press = None;
            cx.notify();
            cx.stop_propagation();
            return;
        }
    }
    if this.finish_fig_drag(cx) {
        this.book_zone_press = None;
        cx.notify();
        cx.stop_propagation();
        return;
    }
    if release_order_drag(
        this,
        TradeMouseButton::Left,
        release.map(|(pos, _)| pos.1),
        cx,
    ) {
        this.book_zone_press = None;
        return;
    }
    if let Some(press) = this.book_zone_press.take() {
        if replay_book_zone_order_click(this, press, window, cx) {
            cx.notify();
            cx.stop_propagation();
            return;
        }
        // A still press that matched no order gesture is a click, not a pan.
        return;
    }
    // Chart-design factor: the input container lays the panes out with the engine's geometry,
    // which excludes the UI zoom (`render.rs` caches it beside `set_last_ppp`).
    let sf = this.last_ppp;
    let fb = this.chart.slot_dev_width();
    let changed = {
        let input = &mut this.input;
        this.chart.with_container_mut(|container| {
            input.mouse_button(input::Btn::Left, false, false, false, container, sf, fb)
        })
    };
    if changed {
        this.mark_input_changed(cx);
        crate::diag::bump(&crate::diag::CHART_INPUT_NOTIFY);
        cx.notify();
    }
}

/// The cut tool's release, over the chart or anywhere else: the mark is made, and asks what is to
/// become of it.
fn release_cut(
    this: &mut ChartPanel,
    e: &MouseUpEvent,
    window: &mut Window,
    cx: &mut Context<ChartPanel>,
) -> bool {
    if !this.cut_held() {
        return false;
    }
    if let Some((pos, _)) = this.chart_local(e.position) {
        this.update_cut(pos);
    }
    this.finish_cut(window, cx);
    cx.stop_propagation();
    true
}

/// Routes a left-button up outside the slot: a mark drawn past the chart's edge is made there.
pub(super) fn mouse_up_left_out(
    this: &mut ChartPanel,
    e: &MouseUpEvent,
    window: &mut Window,
    cx: &mut Context<ChartPanel>,
) {
    release_cut(this, e, window, cx);
}

/// Routes right-button down through figure/order menus, trading, and chart pan/zoom.
pub(super) fn mouse_down_right(
    this: &mut ChartPanel,
    e: &MouseDownEvent,
    window: &mut Window,
    cx: &mut Context<ChartPanel>,
) {
    if !this.scene_visible {
        return;
    }
    // See `mouse_down_left`: trading matches the presses this panel saw, not the window's.
    let clicks = press_count(
        this,
        MouseButton::Right,
        e.click_count,
        e.position,
        window,
        cx,
    );
    // The flag means "swallow the release paired with THIS press", so a new press starts without
    // one. It is cleared here rather than where a gesture is abandoned: a drag dropped by the
    // pointer leaving the slot gets no release at all, and clearing it there would have to trust
    // the fork's non-client mouse moves, which report no pressed button DURING a live drag.
    this.suppress_rmb_up = false;
    // Chart-design factor: the input container lays the panes out with the engine's geometry,
    // which excludes the UI zoom (`render.rs` caches it beside `set_last_ppp`).
    let sf = this.last_ppp;
    let Some((pos, within)) = this.chart_local(e.position) else {
        return;
    };
    this.input.last_ptr = pos;
    this.input.cursor = if within { Some(pos) } else { None };
    this.input.hovered_pane = if within {
        this.input.pane_at(pos.0, pos.1)
    } else {
        None
    };
    this.sync_native_cursor(cx);
    // Consume both halves of a filter-line press before order gestures or chart menus.
    if within && this.try_open_filter_line(pos, window, cx) {
        this.suppress_rmb_up = true;
        cx.stop_propagation();
        return;
    }
    // The same rectangle as the left button, opening the coin in a COMPARISON tab instead. Checked
    // before the menus for the same reason: the name is not part of the plot they act on.
    if within
        && this.try_open_arb_venue(
            pos,
            e.position,
            super::arb_open::ArbOpen::Compare,
            window,
            cx,
        )
    {
        this.suppress_rmb_up = true;
        cx.notify();
        cx.stop_propagation();
        return;
    }
    // A right-click on a volume block opens its own menu — the period it covers and what it prints.
    // Before the figure and order menus for the same reason the arbitrage name is checked first:
    // the block is a caption over the plot, not part of the plot it sits on.
    if within && this.try_open_volume_menu(pos, e.position, window, cx) {
        this.suppress_rmb_up = true;
        cx.notify();
        cx.stop_propagation();
        return;
    }
    // A right-bound figure-delete gesture runs BEFORE the figure menu, which would otherwise
    // swallow every right press over a figure and leave the setting unreachable. Nothing is bound
    // to the right button by default, so the plain right click still opens the menu.
    if within && fig_delete_press(this, TradeMouseButton::Right, e, clicks, pos, cx) {
        this.suppress_rmb_up = true;
        cx.stop_propagation();
        return;
    }
    // The click halves of the keyboard slots, before both menus: nothing is bound to the right
    // button by default, so the plain right click still opens them.
    if within
        && clicks.is_some_and(|count| {
            this.try_action_click(TradeMouseButton::Right, e.modifiers, count, window, cx)
        })
    {
        this.suppress_rmb_up = true;
        cx.stop_propagation();
        return;
    }
    // Right-clicking a drawn figure in drawing mode opens its Alert/Delete menu. This has highest
    // priority; suppress_rmb_up consumes the paired release so fullscreen remains intact.
    if within && this.try_open_figure_menu(pos, e.position, window, cx) {
        this.suppress_rmb_up = true;
        cx.stop_propagation();
        return;
    }
    // A move gesture bound to the right button acts BEFORE the order menu, which would otherwise
    // swallow every right press over a line. Nothing is bound to the right button by default, so
    // the menu keeps the plain right click. A right DOUBLE-click gesture stays out of reach over a
    // line: press one opens the menu, whose overlay consumes press two — the menu is the older
    // contract and a gesture nobody has bound is not worth deferring it for.
    if within
        && clicks.is_some_and(|count| {
            this.try_move_orders_click(TradeMouseButton::Right, e.modifiers, count, pos, cx)
        })
    {
        this.suppress_rmb_up = true;
        cx.stop_propagation();
        return;
    }
    // Right-clicking a Buy or Sell order line opens its side-specific menu before placement or
    // zoom. Other line kinds fall through to normal right-button routing. Suppress the paired
    // release when the menu opens so a parent does not exit fullscreen or perform another action.
    if within && this.try_open_order_menu(pos, e.position, window, cx) {
        this.suppress_rmb_up = true;
        cx.stop_propagation();
        return;
    }
    // An auto line's menu after the order menu: a trading line under the same point is the one
    // a right click is for, and an auto line is never more than a reading aid. With the kind's
    // "lines only with Ctrl" on, a bare press finds no line and reaches the right-button drag below.
    if within && this.try_open_auto_figure_menu(pos, e.position, e.modifiers, window, cx) {
        this.suppress_rmb_up = true;
        cx.stop_propagation();
        return;
    }
    if within
        && clicks.is_some_and(|count| {
            this.try_place_order_click(TradeMouseButton::Right, e.modifiers, count, pos, cx)
        })
    {
        this.suppress_rmb_up = true;
        cx.stop_propagation();
        return;
    }
    // Right clicks in the control area are only for trading/order menus. Suppress chart
    // right-button pan/zoom there; main_stack.rs owns fullscreen toggling.
    if this.window_pos_in_control_zone(e.position) {
        return;
    }
    let fb = this.chart.slot_dev_width();
    let changed = {
        let input = &mut this.input;
        this.chart.with_container_mut(|container| {
            input.mouse_button(input::Btn::Right, true, within, false, container, sf, fb)
        })
    };
    if changed {
        crate::diag::bump(&crate::diag::CHART_INPUT_NOTIFY);
        cx.notify();
    }
}

/// Routes right-button up or consumes it after a context-menu action or handled trading gesture.
pub(super) fn mouse_up_right(
    this: &mut ChartPanel,
    e: &MouseUpEvent,
    _window: &mut Window,
    cx: &mut Context<ChartPanel>,
) {
    if !this.scene_visible {
        return;
    }
    // A right-button drag zooms Y and is paced like any other, but `mouse_button(Right, false, ..)`
    // always reports unchanged, so this release would otherwise never settle what the pacer owed.
    settle_paced_drag(this, cx);
    // When right-button down opened a figure/order menu or handled a trading gesture, consume its
    // paired release instead of letting a parent exit the Main stack's fullscreen mode.
    if this.suppress_rmb_up {
        this.suppress_rmb_up = false;
        cx.stop_propagation();
        return;
    }
    if this.window_pos_in_control_zone(e.position) {
        return;
    }
    // Chart-design factor: the input container lays the panes out with the engine's geometry,
    // which excludes the UI zoom (`render.rs` caches it beside `set_last_ppp`).
    let sf = this.last_ppp;
    let fb = this.chart.slot_dev_width();
    let changed = {
        let input = &mut this.input;
        this.chart.with_container_mut(|container| {
            input.mouse_button(input::Btn::Right, false, false, false, container, sf, fb)
        })
    };
    if changed {
        this.view_dirty = true;
        crate::diag::bump(&crate::diag::CHART_INPUT_NOTIFY);
        cx.notify();
    }
}

/// Routes middle-button down to the figure-delete gesture, trading, or window-local X-scale
/// synchronization.
pub(super) fn mouse_down_middle(
    this: &mut ChartPanel,
    e: &MouseDownEvent,
    window: &mut Window,
    cx: &mut Context<ChartPanel>,
) {
    if !this.scene_visible {
        return;
    }
    // See `mouse_down_left`: trading matches the presses this panel saw, not the window's.
    let clicks = press_count(
        this,
        MouseButton::Middle,
        e.click_count,
        e.position,
        window,
        cx,
    );
    let Some((pos, within)) = this.chart_local(e.position) else {
        return;
    };
    this.input.last_ptr = pos;
    this.input.cursor = if within { Some(pos) } else { None };
    this.input.hovered_pane = if within {
        this.input.pane_at(pos.0, pos.1)
    } else {
        None
    };
    this.sync_native_cursor(cx);
    // The figure-delete gesture (`hotkeys.fig_delete_click`, middle by default) is offered before
    // the trading gestures for the same reason the figure menu comes before the right-click
    // fullscreen toggle: a press landing within a figure's hit threshold is aimed at that figure,
    // not at the price under it. It refuses at once unless the setting names THIS press, so a
    // gesture bound elsewhere costs the trading path nothing.
    //
    if within && fig_delete_press(this, TradeMouseButton::Middle, e, clicks, pos, cx) {
        cx.stop_propagation();
        return;
    }
    // The click halves of the keyboard slots, before the trading gestures.
    if within
        && clicks.is_some_and(|count| {
            this.try_action_click(TradeMouseButton::Middle, e.modifiers, count, window, cx)
        })
    {
        cx.stop_propagation();
        return;
    }
    if within
        && clicks.is_some_and(|count| {
            this.try_place_order_click(TradeMouseButton::Middle, e.modifiers, count, pos, cx)
        })
    {
        cx.stop_propagation();
        return;
    }
    // A move gesture bound to the middle button, before the X-scale synchronization below claims
    // Shift+middle for itself.
    if within
        && clicks.is_some_and(|count| {
            this.try_move_orders_click(TradeMouseButton::Middle, e.modifiers, count, pos, cx)
        })
    {
        cx.stop_propagation();
        return;
    }
    // Shift+middle-click on the graph synchronizes the time X scale across charts in THIS window,
    // matching Moonbot. A trading gesture bound to Shift+middle-click takes priority above. Never
    // from a book-only broom pane: its plot is floored at one pixel, so `ensure_default_window` has
    // already rebuilt `px_per_ms` for a one-pixel window, and publishing THAT would rescale every
    // chart in the window to a span of months.
    if within && !this.orderbook_only && e.modifiers.shift && this.sync_x_scale_window(window, cx) {
        cx.stop_propagation();
    }
}

/// Routes a side (thumb) button press to the figure-delete gesture, a key's click half, order
/// placement, or a bulk move — whichever binding names `Mouse 4` / `Mouse 5`.
///
/// Registered for both `Navigate` directions, which is why the button comes from the event. The
/// layers are the middle button's in the same order, minus the X-scale sync, which belongs to
/// Shift+middle alone. Like every other button, the press is counted and moves the panel's cursor
/// before the bindings are asked; one nobody bound is then left unconsumed. No mouse-up is needed:
/// none of these layers starts a drag.
///
/// On macOS the platform layer also reports a horizontal SWIPE (`NSEventTypeSwipe`, how some mice
/// and a trackpad set to swipe between pages send it) as this same `Navigate` press, and nothing
/// in the event tells the two apart — so there a swipe over the book fires a side-button binding.
pub(super) fn mouse_down_side(
    this: &mut ChartPanel,
    e: &MouseDownEvent,
    window: &mut Window,
    cx: &mut Context<ChartPanel>,
) {
    if !this.scene_visible {
        return;
    }
    let button = match e.button {
        MouseButton::Navigate(NavigationDirection::Back) => TradeMouseButton::Back,
        MouseButton::Navigate(NavigationDirection::Forward) => TradeMouseButton::Forward,
        _ => return,
    };
    // See `mouse_down_left`: trading matches the presses this panel saw, not the window's.
    let clicks = press_count(this, e.button, e.click_count, e.position, window, cx);
    let Some((pos, within)) = this.chart_local(e.position) else {
        return;
    };
    this.input.last_ptr = pos;
    this.input.cursor = if within { Some(pos) } else { None };
    this.input.hovered_pane = if within {
        this.input.pane_at(pos.0, pos.1)
    } else {
        None
    };
    this.sync_native_cursor(cx);
    if within && fig_delete_press(this, button, e, clicks, pos, cx) {
        cx.stop_propagation();
        return;
    }
    if within
        && clicks.is_some_and(|count| this.try_action_click(button, e.modifiers, count, window, cx))
    {
        cx.stop_propagation();
        return;
    }
    if within
        && clicks
            .is_some_and(|count| this.try_place_order_click(button, e.modifiers, count, pos, cx))
    {
        cx.stop_propagation();
        return;
    }
    if within
        && clicks
            .is_some_and(|count| this.try_move_orders_click(button, e.modifiers, count, pos, cx))
    {
        cx.stop_propagation();
    }
}

/// Routes pointer motion through retained cursor/hover updates and active drags.
pub(super) fn mouse_move(
    this: &mut ChartPanel,
    e: &MouseMoveEvent,
    window: &mut Window,
    cx: &mut Context<ChartPanel>,
) {
    if !this.scene_visible {
        return;
    }
    if cx.has_active_drag() {
        return;
    } // Do not intercept pointer motion during a dock-panel drag.
    // A timestamp only, no repaint: this runs at mousemove rate.
    this.use_track.note_input(Instant::now());
    let Some((pos, within)) = this.chart_local(e.position) else {
        return;
    };
    crate::diag::bump(&crate::diag::CHART_MOUSE_MOVE);
    if within {
        if this.resume_hover && !this.use_track.pointer_over {
            hover(this, &true, window, cx);
        }
        this.note_pointer_move(cx);
    }
    if e.pressed_button.is_none() {
        this.book_zone_press = None;
        if this.order_drag.take().is_some() {
            this.apply_order_visual(cx);
            this.sync_native_cursor(cx);
            cx.notify();
        }
        // Same for a figure drag whose mouse-up was lost (a window switch, a capture steal): a
        // stranded drag would move the figure on the next press and, until then, keep its fill
        // suppressed. Only from motion INSIDE the chart: the Windows fork reports a non-client
        // mouse move with no pressed button, which happens during a perfectly live drag.
        if within && this.fig_drag.is_some() {
            this.finish_fig_drag(cx);
        }
        // Same for a ruler whose release landed outside the slot: no button, no ruler. Leaving the
        // slot does NOT end it — measuring up to the plot's edge routinely overshoots it, and
        // coming back with the button still held picks the ruler up again.
        if within {
            this.end_ruler(cx);
            this.drop_cut();
        }
        // No button held means no press held either, including one whose mouse-up never reached a
        // handler — released outside the slot, or stolen with the capture. A draft's `down` is the
        // figure layer's record of an accepted, still-held press, so it recovers here the same way
        // `sync_pressed` recovers the chart's own drag state, rather than staying true until the
        // next press happens to overwrite it.
        if let Some(d) = this.fig_draft.as_mut() {
            d.down = None;
        }
        crate::diag::bump(&crate::diag::CHART_MOUSE_MOVE_FAST);
        // A move with no button held normally means the drag is over — including one whose release
        // landed outside this slot and so reached no handler at all, both being hitbox-gated. Only
        // from motion INSIDE the chart, for the same reason the figure-drag rescue just above is:
        // the Windows fork reports non-client mouse moves with no pressed button DURING a live
        // drag, and settling on those would reset the pacer on every one of them and restore the
        // full event-rate notify this exists to stop.
        if within {
            settle_paced_drag(this, cx);
        }
        let prev_cursor = this.input.cursor;
        let prev_hovered = this.input.hovered_pane;
        this.input.cursor = if within { Some(pos) } else { None };
        this.input.hovered_pane = if within {
            this.input.pane_at(pos.0, pos.1)
        } else {
            None
        };
        let cursor_changed =
            prev_cursor != this.input.cursor || prev_hovered != this.input.hovered_pane;
        if cursor_changed && this.sync_native_cursor(cx) {
            crate::diag::bump(&crate::diag::CHART_CURSOR_UPDATE);
        }
        // Update figure-draft preview under the cursor and figure hover highlighting.
        this.update_fig_pointer(pos, within, false, e.modifiers.secondary(), cx);
        // News marks: one Y comparison unless the pointer is in the marks' row along the bottom
        // edge. Repaints only while the Ctrl card is on screen.
        this.note_news_modifiers(e.modifiers, cx);
        this.note_warn_modifiers(e.modifiers, cx);
        if this.sync_news_hover(pos, within, cx) {
            cx.notify();
        }
        if this.sync_warn_hover(pos, within, cx) {
            cx.notify();
        }
        // Trade arrows: gated by the same movement threshold, then a plot-bounds test that fails
        // for almost every pointer position before anything scans the clusters.
        if this.sync_trade_hover(pos, within, cx) {
            cx.notify();
        }
        // Auto lines: same threshold; the hit test reads the lines the pane last drew. Repaints
        // only when the hovered line, and so the card, changes.
        if this.sync_auto_hover(pos, within, cx) {
            cx.notify();
        }
        let order_hover_changed = if within {
            let changed = this.sync_order_hover(pos, cx);
            this.sweep_cancel_hold(cx);
            changed
        } else {
            // On leaving the chart, clear the threshold probe so returning within the same <1 px
            // neighborhood still recomputes hover instead of getting stuck.
            this.order_hover_probe = None;
            this.fig_hover_probe = None;
            this.fig_draft_probe = None;
            this.set_order_interaction(None, cx)
        };
        if order_hover_changed {
            // One notify here re-renders the WHOLE window: `mark_view_dirty` marks every ancestor,
            // and a re-rendered root sets `refreshing`, which bypasses each descendant's view
            // cache. Counted because the existing mouse counters do not instrument this branch at
            // all — the harness gates "mouse-move must not wake the scene" on counters blind to it.
            crate::diag::bump(&crate::diag::CHART_HOVER_NOTIFY);
            cx.notify();
        }
        if within {
            crate::diag::bump(&crate::diag::CHART_MOUSE_FAST_STOP);
            cx.stop_propagation();
        }
        return;
    }
    crate::diag::bump(&crate::diag::CHART_MOUSE_MOVE_ENTITY);
    // Chart-design factor: the input container lays the panes out with the engine's geometry,
    // which excludes the UI zoom (`render.rs` caches it beside `set_last_ppp`).
    let sf = this.last_ppp;
    this.input.sync_pressed(
        e.pressed_button == Some(MouseButton::Left),
        e.pressed_button == Some(MouseButton::Right),
    );
    // The ruler and the cut tool own the pointer while the left button holds them: the crosshair
    // follows, the chart does not pan. A modifier may be let go mid-drag — the press already chose
    // the gesture.
    if (this.ruler_held() || this.cut_held()) && e.pressed_button == Some(MouseButton::Left) {
        this.input.cursor = within.then_some(pos);
        this.input.hovered_pane = if within {
            this.input.pane_at(pos.0, pos.1)
        } else {
            None
        };
        this.sync_native_cursor(cx);
        this.update_ruler(pos, e.modifiers, cx);
        this.update_cut(pos);
        cx.stop_propagation();
        return;
    }
    if this.fig_drag.is_some() {
        this.update_fig_pointer(pos, within, true, e.modifiers.secondary(), cx);
        cx.stop_propagation();
        return;
    }
    // A draft under a held LEFT button is a press-drag-release gesture, and without this its
    // preview froze at the press: the fast path above runs only for a move with no button down,
    // and the branch just above only for a drag of an EXISTING figure. Deliberately without an
    // early return of its own — the crosshair, the native cursor and the chart's own navigation are
    // the common path's below, and a draft, unlike a figure drag, does not own the pointer.
    // Gated on the left button specifically: a draft outlives its clicks, and the right button
    // meanwhile zooms price, which is not this gesture. And on the draft holding a press — its own
    // record that the figure layer accepted the one being held — because a press the layer REFUSED
    // (the order-book strip, a double-click) drags an order line or pans the chart, and this would
    // otherwise paint a preview following that same pointer.
    if this.fig_draft.as_ref().is_some_and(|d| d.down.is_some())
        && e.pressed_button == Some(MouseButton::Left)
    {
        this.update_fig_pointer(pos, within, true, e.modifiers.secondary(), cx);
    }
    if this.order_drag.is_some() {
        this.update_order_drag(pos, cx);
        cx.stop_propagation();
        return;
    }
    if this
        .book_zone_press
        .as_ref()
        .is_some_and(|press| book_zone_press_is_pan(press.origin, pos))
    {
        this.book_zone_press = None;
        let fb = this.chart.slot_dev_width();
        let _ = {
            let input = &mut this.input;
            this.chart.with_container_mut(|container| {
                input.mouse_button(input::Btn::Left, true, true, false, container, sf, fb)
            })
        };
    }
    let prev_cursor = this.input.cursor;
    let prev_hovered = this.input.hovered_pane;
    this.input.cursor = if within { Some(pos) } else { None };
    this.input.hovered_pane = if within {
        this.input.pane_at(pos.0, pos.1)
    } else {
        None
    };
    let fb = this.chart.slot_dev_width();
    let dragging = {
        let input = &mut this.input;
        this.chart
            .with_container_mut(|container| input.pointer_drag(pos.0, pos.1, container, sf, fb))
    };
    if dragging {
        this.mark_input_changed(cx);
    }
    let cursor_changed =
        prev_cursor != this.input.cursor || prev_hovered != this.input.hovered_pane;
    if cursor_changed && this.sync_native_cursor(cx) {
        crate::diag::bump(&crate::diag::CHART_CURSOR_UPDATE);
    }
    // Dragging changes cameras/axes and GPUI-side controls. Cursor-only motion remains in retained
    // gpu_canvas, which presents the crosshair/readout without cx.notify().
    //
    // PACED, because one notify here is not one repaint of this panel: `mark_view_dirty` marks
    // every ancestor and a re-rendered root bypasses each descendant's view cache, so it repaints
    // the WHOLE window. Measured under a drag, `shell_render` tracked `chart_render` exactly, both
    // at the mouse-event rate — around 110 a second. The chart's own pass cannot show more than
    // `present_rate_hz` anyway, so anything above that is a window repaint nobody can see. The
    // camera itself is NOT paced: the drag has already moved it above, and the own-pass presents it
    // on its own tick without the GPUI tree.
    if dragging {
        // The rate this yields is the event rate quantized DOWN to the grid, not exactly the
        // grid — the stamp restarts at each notify rather than advancing by a whole interval. The
        // undershoot is in the direction we want and it never bursts after a pause.
        let interval = DRAG_NOTIFY_MIN_INTERVAL;
        let now = Instant::now();
        if this
            .drag_notify_at
            .is_none_or(|last| now.duration_since(last) >= interval)
        {
            this.drag_notify_at = Some(now);
            this.drag_notify_pending = false;
            crate::diag::bump(&crate::diag::CHART_INPUT_NOTIFY);
            cx.notify();
        } else {
            crate::diag::bump(&crate::diag::CHART_INPUT_NOTIFY_PACED);
            this.drag_notify_pending = true;
        }
    }
}

/// Settle a drag move the pacer dropped, at the end of the gesture that owed it.
///
/// Called from EVERY release path, before their own early exits. The debt is not this panel's
/// alone: compare-lock followers take their locked Y from an observer on this entity's notify
/// (`chart_tabs/main_stack.rs`), with no render path that would catch up later, so a swallowed
/// final move leaves sibling charts on a stale scale.
fn settle_paced_drag(this: &mut ChartPanel, cx: &mut Context<ChartPanel>) {
    this.drag_notify_at = None;
    if std::mem::take(&mut this.drag_notify_pending) {
        crate::diag::bump(&crate::diag::CHART_INPUT_NOTIFY);
        cx.notify();
    }
}

/// Tracks chart-slot enter/leave state and clears cursor/order interaction on leave.
pub(super) fn hover(
    this: &mut ChartPanel,
    hovered: &bool,
    window: &mut Window,
    cx: &mut Context<ChartPanel>,
) {
    // A hit from the old frame must not re-arm a chart a keyboard step just removed.
    if !this.scene_visible
        || crate::shell::editor::gate::is_edited(this.backend.read(cx), window.window_handle())
    {
        return;
    }
    if !*hovered {
        leave(this, false, cx);
        return;
    }
    this.resume_hover = false;
    this.use_track.pointer_over = true;
    this.use_track.note_input(Instant::now());
    let weak = cx.entity().downgrade();
    let window_handle = window.window_handle();
    this.backend.update(cx, |b, _| {
        b.hovered_chart = Some(weak.clone());
        // Shots remember the last chart of their own window, even after the pointer leaves.
        // Detach and gather reuse a live panel. Its old window must no longer own the
        // screenshot or receive the pointer guard when this chart is hidden.
        b.last_chart
            .retain(|_, chart| chart.entity_id() != weak.entity_id() && chart.upgrade().is_some());
        b.last_chart.insert(window_handle, weak);
    });
}

/// A release on another tab cannot finish a press on this chart. Preserve a drawing's first
/// point, but discard held gestures and any pending book click before unmounting the slot.
pub(super) fn hide(this: &mut ChartPanel, cx: &mut Context<ChartPanel>) {
    this.input.sync_pressed(false, false);
    this.book_zone_press = None;
    if let Some(draft) = this.fig_draft.as_mut() {
        draft.down = None;
    }
    this.order_hover_probe = None;
    this.fig_hover_probe = None;
    this.fig_draft_probe = None;
    this.end_ruler(cx);
    this.drop_cut();
    let had_hover = this.fig_hover.take().is_some();
    if !this.finish_fig_drag(cx) && had_hover {
        this.sync_fig_visual(cx);
    }
    if this.use_track.pointer_over
        || this.input.cursor.is_some()
        || this.input.hovered_pane.is_some()
        || this.order_drag.is_some()
        || this.order_hover.is_some()
        || this.drag_notify_pending
    {
        leave(this, true, cx);
    }
}

/// A chart hidden under a stationary pointer gets no leave event. Retire its trading target
/// and local interaction just as on a real leave, without disturbing another window's hover.
fn leave(this: &mut ChartPanel, hidden: bool, cx: &mut Context<ChartPanel>) {
    this.pointer_rest.cancel();
    this.use_track.pointer_over = false;
    this.use_track.note_input(Instant::now());
    let self_id = cx.entity_id();
    this.backend.update(cx, |b, bcx| {
        if b.hovered_chart.as_ref().map(|w| w.entity_id()) == Some(self_id) {
            b.hovered_chart = None;
            if hidden
                && let Some(window) = b
                    .last_chart
                    .iter()
                    .find_map(|(window, chart)| (chart.entity_id() == self_id).then_some(*window))
            {
                b.chart_pointer_guard.switched(window, true);
                bcx.emit(crate::hotkeys::ChartHoverLost(window));
            }
        }
    });

    // A release outside the slot reaches neither mouse-up nor mouse-move. Finish any repaint
    // still owed by a gesture and drop the order preview without submitting that gesture.
    settle_paced_drag(this, cx);
    let had_order_drag = this.order_drag.take().is_some();
    let had_order_hover = this.order_hover.take().is_some();
    if had_order_drag || had_order_hover {
        this.apply_order_visual(cx);
        cx.notify();
    }
    if this.clear_news_hover(cx) {
        cx.notify();
    }
    if this.clear_warn_hover(cx) {
        cx.notify();
    }
    if this.clear_auto_hover() {
        cx.notify();
    }
    if this.clear_trade_hover(cx) {
        cx.notify();
    }
    if this.input.clear_pointer() {
        this.sync_native_cursor(cx);
    }
}

#[cfg(test)]
mod tests;
