//! Regression coverage for chart view initialization, navigation, and scale behavior.

use super::{ChartView, XZoom, initial_window_ms, should_return_to_live};

/// Return how much live history remains left of the future margin after default initialization.
///
/// Args:
///     width: Plot width in logical pixels.
///     present_hz: Display refresh rate, which must not alter the opening window.
///
/// Returns:
///     Historical duration in milliseconds from the left edge through the live timestamp.
fn default_history_ms(width: f32, present_hz: f32) -> f32 {
    let mut view = ChartView::new(0.0);
    view.ensure_default_window(width, present_hz, None);
    view.resume_live(0.0);
    let (left, _) = view.visible_x(width);
    -left
}

/// Changing `view.rs:DEFAULT_WINDOW_MS` to six viewport hours must fail: the future margin would
/// leave the user with less than six hours of live history.
#[test]
fn default_live_window_keeps_at_least_six_hours_of_history() {
    const SIX_HOURS_MS: f32 = 6.0 * 60.0 * 60.0 * 1000.0;
    const MAX_PHASE_OVERSHOOT_MS: f32 = 2.0 * 60.0 * 1000.0;
    for (width, present_hz) in [
        (1000.0, 60.0),
        (1280.0, 120.0),
        (1920.0, 144.0),
        (2560.0, 60.0),
        (40.300_01, 30.0),
    ] {
        let actual = default_history_ms(width, present_hz);
        assert!(
            actual >= SIX_HOURS_MS,
            "width={width}, hz={present_hz}: history {actual} ms is shorter than six hours"
        );
        assert!(
            actual <= SIX_HOURS_MS + MAX_PHASE_OVERSHOOT_MS,
            "width={width}, hz={present_hz}: phase overshoot is unexpectedly large ({actual} ms)"
        );
    }
}

/// Removing padding or computing the right anchor as the visible edge rather than the chart's
/// internal live anchor must place at least one independently chosen endpoint outside the window.
#[test]
fn historical_trade_interval_is_visible_with_padding() {
    let epoch = 1_700_000_000_000.0;
    let start = epoch + 3_600_000.0;
    let end = start + 900_000.0;
    let width = 1_200.0;
    let mut view = ChartView::new(epoch);

    assert!(view.show_time_range(start, end, width, 0.15));
    let (left_rel, window_ms) = view.visible_x(width);
    let left = epoch + left_rel as f64;
    let right = left + window_ms as f64;
    assert!(left < start, "left padding must precede the entry");
    assert!(right > end, "right padding must follow the exit");
    assert!(
        !view.follow,
        "history focus must remain stable until user navigation"
    );
}

/// Restoring the half-pixel shrink threshold in `view.rs:ensure_default_window` must fail;
/// otherwise a default-mode resize can silently reduce live history below six hours.
#[test]
fn a_subpixel_default_resize_keeps_at_least_six_hours_of_history() {
    const SIX_HOURS_MS: f32 = 6.0 * 60.0 * 60.0 * 1000.0;
    let mut view = ChartView::new(0.0);
    view.ensure_default_window(500.0, 30.0, None);
    view.resume_live(0.0);

    let resized_width = 499.51;
    view.ensure_default_window(resized_width, 30.0, None);
    let (left, _) = view.visible_x(resized_width);

    assert!(
        -left >= SIX_HOURS_MS,
        "subpixel resize left only {} ms of history",
        -left
    );
}

#[test]
fn x_pan_detaches_immediately_even_inside_live_snap_zone() {
    let now = 100_000.0;
    let mut view = ChartView::new(0.0);
    view.ensure_default_window(1000.0, 60.0, None);
    view.resume_live(now);

    view.pan_x_px(1.0, now, 1000.0);

    assert!(!view.follow);
    assert!(view.right_time_ms < now);
    assert!(view.snap_to_live_if_near(now, 1000.0));
    assert!(view.follow);
}

/// Replacing `view.rs:zoom_x_at`'s width-based ceiling with the widened default scale must fail;
/// otherwise users can no longer zoom from the six-hour overview down to the 30-second floor.
///
/// The floor loop used to place the cursor on the now-line, the one position that stays live
/// either way. Deleting the `XZoom::Plain` pin — the short-circuit #670 removed for every zoom —
/// must fail the mid-plot step: one unmodified zoom-in drops Live and the header flips to Pause.
/// The same step with `XZoom::Ctrl` must still let go, and a chart already in history must stay
/// cursor-anchored.
#[test]
fn zoom_in_is_clamped_to_min_window_30s() {
    let now = 100_000.0;
    let width = 1000.0;
    let mut view = ChartView::new(0.0);
    view.ensure_default_window(width, 60.0, None);
    view.resume_live(now);
    assert_eq!(view.right_time_ms, now);
    let (_, window_before) = view.visible_x(width);
    let mid = width * 0.5;

    view.zoom_x_at(2.0, width, mid, now, XZoom::Plain);
    let (_, window_mid) = view.visible_x(width);
    assert!(
        (window_mid - window_before / 2.0).abs() < 1.0,
        "plain zoom-in did not halve the window: {window_before} -> {window_mid}"
    );
    assert!(view.follow, "plain zoom-in at mid-plot dropped Live");
    assert_eq!(
        view.right_time_ms, now,
        "plain zoom-in moved the live edge off now"
    );

    // Zooming back out on that live chart restores the scale and stays at now.
    view.zoom_x_at(0.5, width, mid, now, XZoom::Plain);
    let (_, window_out) = view.visible_x(width);
    assert!(
        (window_out - window_before).abs() < 1.0,
        "plain zoom-out did not restore the window: {window_out} vs {window_before}"
    );
    assert!(view.follow, "plain zoom-out dropped Live");
    assert_eq!(view.right_time_ms, now);

    let live_x = width * (1.0 - view.right_margin_frac);
    for _ in 0..20 {
        view.zoom_x_at(2.0, width, live_x, now, XZoom::Plain);
    }

    let (_, window_ms) = view.visible_x(width);
    assert!(
        (window_ms - 30_000.0).abs() < 1.0,
        "minimum window was {window_ms} ms"
    );
    assert!(view.follow, "zoom at the live edge must keep follow");
    assert_eq!(view.right_time_ms, now);

    let mut ctrl = ChartView::new(0.0);
    ctrl.ensure_default_window(width, 60.0, None);
    ctrl.resume_live(now);
    let before = ctrl.visible_x(width).0 + mid / ctrl.px_per_ms;
    ctrl.zoom_x_at(2.0, width, mid, now, XZoom::Ctrl);
    let after = ctrl.visible_x(width).0 + mid / ctrl.px_per_ms;
    assert!(
        (after - before).abs() < 5.0,
        "ctrl zoom moved the time under the cursor by {} ms",
        after - before
    );
    assert!(!ctrl.follow, "ctrl zoom at mid-plot kept Live");
    assert!(
        ctrl.right_time_ms < now - 1_000.0,
        "ctrl zoom left the anchor at {}",
        ctrl.right_time_ms
    );

    let mut edge = ChartView::new(0.0);
    edge.ensure_default_window(width, 60.0, None);
    edge.resume_live(now);
    edge.zoom_x_at(2.0, width, live_x, now, XZoom::Ctrl);
    assert!(edge.follow, "ctrl zoom on the now-line dropped Live");
    assert_eq!(edge.right_time_ms, now);

    let mut hist = ChartView::new(0.0);
    hist.ensure_default_window(width, 60.0, None);
    hist.resume_live(now);
    hist.pan_x_px(width * 2.0, now, width);
    assert!(!hist.follow, "the history setup did not leave Live");
    let before_h = hist.visible_x(width).0 + mid / hist.px_per_ms;
    hist.zoom_x_at(2.0, width, mid, now, XZoom::Plain);
    let after_h = hist.visible_x(width).0 + mid / hist.px_per_ms;
    assert!(
        (after_h - before_h).abs() < 5.0,
        "plain zoom in history moved the cursor time by {} ms",
        after_h - before_h
    );
    assert!(!hist.follow, "plain zoom in history resumed Live");
}

/// Removing the `default_ppm` initialization branch in `view.rs:ensure_default_window` must fail;
/// otherwise a saved Shift+middle-click scale is overwritten by the six-hour built-in default.
#[test]
fn a_saved_x_scale_wins_during_initialization_and_explicit_reset() {
    let width = 1200.0;
    let saved_ppm = width / 180_000.0;
    let mut view = ChartView::new(0.0);

    view.ensure_default_window(width, 60.0, Some(saved_ppm));
    assert!((view.px_per_ms - saved_ppm).abs() < 1e-9);

    view.zoom_x_at(2.0, width, width * 0.5, 100_000.0, XZoom::Ctrl);
    assert!((view.px_per_ms - saved_ppm).abs() >= 1e-9);
    view.reset_default_window_on_next_prepare();
    view.ensure_default_window(width, 60.0, Some(saved_ppm));
    assert!((view.px_per_ms - saved_ppm).abs() < 1e-9);
}

/// Making `view.rs:reset_default_window_on_next_prepare` a no-op must fail; otherwise reset leaves
/// a manually zoomed chart in place instead of restoring the built-in six-hour-history default.
#[test]
fn explicit_reset_without_a_saved_scale_restores_six_hours_of_history() {
    const SIX_HOURS_MS: f32 = 6.0 * 60.0 * 60.0 * 1000.0;
    let width = 1000.0;
    let mut view = ChartView::new(0.0);
    view.ensure_default_window(width, 60.0, None);
    view.zoom_x_at(2.0, width, width * 0.5, 0.0, XZoom::Ctrl);

    view.reset_default_window_on_next_prepare();
    view.ensure_default_window(width, 60.0, None);
    view.resume_live(0.0);
    let (left, _) = view.visible_x(width);

    assert!(-left >= SIX_HOURS_MS, "reset left only {} ms", -left);
}

/// Removing the manual-scale guard in `view.rs:ensure_default_window` must fail; otherwise resizing
/// after a wheel zoom silently replaces the user's chosen X scale with the six-hour default.
#[test]
fn a_manual_zoom_survives_later_default_window_preparation() {
    let mut view = ChartView::new(0.0);
    view.ensure_default_window(1000.0, 60.0, None);
    view.zoom_x_at(2.0, 1000.0, 500.0, 100_000.0, XZoom::Ctrl);
    let manual_ppm = view.px_per_ms;

    view.ensure_default_window(1600.0, 120.0, None);

    assert!((view.px_per_ms - manual_ppm).abs() < 1e-9);
}

/// Resetting `right_time_ms` inside `view.rs:ensure_default_window` must fail; otherwise preparing
/// a panned chart jumps the user back to the live edge they just left.
#[test]
fn a_manual_pan_position_survives_default_window_preparation() {
    let now = 100_000_000.0;
    let mut view = ChartView::new(0.0);
    view.ensure_default_window(1000.0, 60.0, None);
    view.resume_live(now);
    view.pan_x_px(100.0, now, 1000.0);
    let panned_right = view.right_time_ms;

    view.ensure_default_window(1600.0, 120.0, None);

    assert_eq!(view.right_time_ms, panned_right);
    assert!(!view.follow);
}

/// Dropping follow on a pan and then arming a timed return must fail: a user who dragged into
/// history to inspect a spike would be yanked back to the live edge without asking.
#[test]
fn a_pan_detaches_until_the_user_rejoins() {
    let mut view = live_view(NOW, WIDTH);
    view.pan_x_px(WIDTH * 0.2, NOW, WIDTH);
    assert!(!view.follow, "a pan into history did not leave live");
    let parked = view.right_time_ms;
    assert!(parked < NOW, "the pan did not move the anchor into history");

    // Time passing is not a gesture. The old 3 s hold used to call resume_live from a timer.
    view.follow_edge(NOW + 10_000.0, NOW + 10_000.0);
    assert!(
        !view.follow,
        "follow_edge restored live without a rejoin pan"
    );
    assert_eq!(view.right_time_ms, parked);

    // Dragging back onto the live edge still rejoins — the other half of the request.
    view.pan_x_px(-WIDTH, NOW, WIDTH);
    assert!(view.follow, "a pan back onto the live edge did not rejoin");
}

/// A framed trade window is persistent-manual. Zooming out until `now` sits near the right
/// edge must not rejoin live: that is how the window used to fly off the closed trade.
#[test]
fn snap_to_live_if_near_does_not_rejoin_a_persistent_manual_view() {
    let now = 100_000.0;
    let mut view = ChartView::new(0.0);
    view.ensure_default_window(1000.0, 60.0, None);
    view.set_manual_persistent();
    view.right_time_ms = now;
    assert!(!view.snap_to_live_if_near(now, 1000.0));
    assert!(!view.follow);
}

/// Wall-clock and plot width shared by the navigation cases below; neither is special.
const NOW: f64 = 100_000_000.0;
const WIDTH: f32 = 1000.0;

/// A live view at the built-in default scale.
fn live_view(now: f64, width: f32) -> ChartView {
    let mut view = ChartView::new(0.0);
    view.ensure_default_window(width, 60.0, None);
    view.resume_live(now);
    view
}

/// A manual view parked as far ahead of the live edge as the ceiling allows.
///
/// No pan can get there any more; a framed interval ending near `now` can, and the ceiling and zoom
/// rules below exist for that view. Built directly, and WITHOUT persistent-manual, so the geometry is
/// tested apart from the framing flag that would otherwise short-circuit the rejoin checks.
fn parked_at_the_future_limit(now: f64, width: f32) -> ChartView {
    let mut view = live_view(now, width);
    view.follow = false;
    // Far more than the ceiling allows, so the clamp is what decides where it stops.
    view.right_time_ms = now + 1.0e12;
    view.clamp_future_anchor(now, width);
    view
}

/// A manual view `px` pixels into history from the live edge.
fn in_history(now: f64, width: f32, px: f32) -> ChartView {
    let mut view = live_view(now, width);
    view.pan_x_px(px, now, width);
    assert!(!view.follow, "a {px} px pan did not leave live");
    view
}

/// Where the live edge lands on the plot, in pixels from its left border; negative is off screen.
fn live_edge_px(view: &ChartView, now: f64, width: f32) -> f32 {
    let (left, _) = view.visible_x(width);
    ((now - view.epoch_ms) as f32 - left) * view.px_per_ms
}

/// Settles a live view on `price` with a `±half` band, through the same per-frame path the chart
/// uses, so what is asserted afterwards is whatever that path left behind.
fn settle_y(view: &mut ChartView, now: f64, band: (f32, f32), last: f32) {
    for i in 0..4 {
        view.update_y(now + i as f64 * 16.0, 400.0, Some(band), Some(last));
    }
}

/// Dropping the `min(before.max(now_ms))` bound in `view.rs:pan_x_px` must fail: a pan must never walk
/// past the live edge into empty future chart.
#[test]
fn panning_forward_stops_at_the_live_edge() {
    // From live, a forward pan has nowhere to go and the view stays live where it was.
    let mut live = live_view(NOW, WIDTH);
    live.pan_x_px(-100.0 * WIDTH, NOW, WIDTH);
    assert!(live.follow, "a forward pan detached a live view");
    assert!(
        live.right_time_ms <= NOW,
        "a forward pan left live ahead of now"
    );

    // From history it lands on the live edge and rejoins — the pin catches it.
    let mut manual = in_history(NOW, WIDTH, WIDTH * 2.0);
    manual.pan_x_px(-100.0 * WIDTH, NOW, WIDTH);
    assert!(
        manual.follow,
        "a pan back onto the live edge did not rejoin live"
    );

    // An explicit Live-off may not rejoin, and still stops exactly at now.
    let mut persistent = in_history(NOW, WIDTH, WIDTH * 2.0);
    persistent.set_manual_persistent();
    persistent.pan_x_px(-100.0 * WIDTH, NOW, WIDTH);
    assert!(!persistent.follow);
    assert_eq!(persistent.right_time_ms, NOW);

    // A framed view already ahead may come back, but a forward pan does not push it further.
    let mut parked = parked_at_the_future_limit(NOW, WIDTH);
    parked.set_manual_persistent();
    let ahead = parked.right_time_ms;
    parked.pan_x_px(-WIDTH, NOW, WIDTH);
    assert_eq!(parked.right_time_ms, ahead);
    parked.pan_x_px(WIDTH * 0.25, NOW, WIDTH);
    assert!(parked.right_time_ms < ahead);
}

/// Checking the pull-back only on release — the old `snap_to_live_if_near` call in the input
/// layer's mouse-up — must fail: a pan step that enters the radius rejoins live on that step.
#[test]
fn a_pan_step_toward_now_rejoins_live_inside_the_radius() {
    let radius = ChartView::live_rejoin_px(WIDTH);
    let mut view = in_history(NOW, WIDTH, radius * 2.5);

    view.pan_x_px(-radius, NOW, WIDTH);
    assert!(!view.follow, "rejoined from one and a half radii out");
    view.pan_x_px(-radius, NOW, WIDTH);
    assert!(
        view.follow,
        "a step ending half a radius from now did not rejoin"
    );
}

/// Dropping the `dx < 0.0` gate in `view.rs:pan_x_px` must fail: a step AWAY from now inside the
/// radius would snap straight back to live, and a drag could never leave the radius it starts in.
#[test]
fn a_pan_step_away_from_now_never_rejoins() {
    let mut view = live_view(NOW, WIDTH);

    view.pan_x_px(1.0, NOW, WIDTH);
    view.pan_x_px(1.0, NOW, WIDTH);

    assert!(!view.follow);
}

/// Dropping the `LIVE_REJOIN_MIN_PX` floor in `view.rs:live_rejoin_px` must fail: 5% of a narrow
/// stack pane is a pull-back a drag crosses without feeling it.
#[test]
fn a_narrow_pane_keeps_a_pixel_floor_on_the_rejoin_radius() {
    let narrow = 300.0;
    assert!(ChartView::live_rejoin_px(narrow) > narrow * 0.05);
    assert_eq!(ChartView::live_rejoin_px(WIDTH * 4.0), WIDTH * 4.0 * 0.05);

    let mut view = in_history(NOW, narrow, 60.0);
    view.pan_x_px(-30.0, NOW, narrow);
    assert!(
        view.follow,
        "30 px from now on a 300 px pane did not rejoin"
    );
}

/// Making `view.rs:clamp_future_anchor` a no-op must fail. (That it is CALLED every prepare is a
/// separate claim, and a source-level one, pinned by the `theme_contract` chart suite.)
///
/// The ceiling relates the anchor, the zoom and the plot width, and two of those move without any
/// pan: this reproduces a resize, which halves the window and therefore the ceiling while leaving
/// the anchor where it was. Unclamped, the live edge ends up 450 px off the left of the plot with
/// nothing but empty future on screen.
///
/// The ceiling is stated as a POSITION — the live edge on the left border of the plot — because that
/// is the invariant a user can see, and it holds at every zoom.
#[test]
fn a_narrowed_pane_cannot_push_the_live_edge_off_screen() {
    let mut view = parked_at_the_future_limit(NOW, WIDTH);
    let x_now = live_edge_px(&view, NOW, WIDTH);
    assert!(
        x_now.abs() <= 0.5,
        "the ceiling put the live edge {x_now} px from the left border"
    );

    let narrowed = WIDTH * 0.5;
    assert!(
        view.clamp_future_anchor(NOW, narrowed),
        "nothing was clamped"
    );

    let x_now = live_edge_px(&view, NOW, narrowed);
    assert!(
        x_now >= -0.5,
        "the live edge is {x_now} px off the left border after the resize"
    );
    assert!(
        !view.clamp_future_anchor(NOW, narrowed),
        "the clamp is not idempotent"
    );
}

/// The toolbar's Live-off is documented as having no automatic return; a later pan arming the
/// three-second hold anyway must fail, since it would drag the user back to live they switched off.
#[test]
fn an_explicit_live_off_is_not_undone_by_a_pan() {
    let mut view = live_view(NOW, WIDTH);

    view.set_manual_persistent();
    view.pan_x_px(WIDTH * 0.2, NOW, WIDTH);

    assert!(view.right_time_ms < NOW, "the pan did not reach history");
    assert!(!view.follow);
}

/// Restoring the signed comparison in `view.rs:snap_to_live_if_near` must fail: `now - right` is
/// negative for EVERY future anchor, so a view framed one window ahead would read as "near live"
/// and snap back.
#[test]
fn a_view_ahead_of_now_does_not_count_as_near_live() {
    let mut view = parked_at_the_future_limit(NOW, WIDTH);

    assert!(!view.snap_to_live_if_near(NOW, WIDTH));

    // A second ahead of the live edge is genuinely near it, and must still rejoin.
    view.right_time_ms = NOW + 1000.0;
    assert!(view.snap_to_live_if_near(NOW, WIDTH));
    assert!(view.follow);
}

/// Replacing the `right_before.max(now_ms)` bound in `view.rs:zoom_x_at` with the ceiling alone must
/// fail: a zoom would then SCROLL the chart.
///
/// Anywhere left of the right margin the cursor holds its own time while the window grows around it,
/// which walks the anchor forward — measured, one 0.5x notch with the cursor at the left edge moved
/// it 0.42 windows, which accumulates into a chart that drifts off the live edge on nothing but
/// wheel input.
#[test]
fn zooming_out_does_not_walk_the_view_into_the_future() {
    let mut view = live_view(NOW, WIDTH);
    // Two windows back, so several zoom-out steps land in history before the widening window brings
    // the anchor into the rejoin zone and `snap_to_live_if_near` legitimately resumes live.
    view.pan_x_px(WIDTH * 2.0, NOW, WIDTH);
    assert!(view.right_time_ms < NOW, "the pan did not reach history");

    let mut manual_steps = 0;
    while !view.follow && manual_steps < 6 {
        view.zoom_x_at(0.5, WIDTH, 0.0, NOW, XZoom::Ctrl);
        manual_steps += 1;
        assert!(
            view.right_time_ms <= NOW + 1.0,
            "zooming out walked the anchor {} ms past the live edge",
            view.right_time_ms - NOW
        );
    }
    assert!(
        manual_steps >= 2,
        "only {manual_steps} zoom step(s) ran while manual — the drift case is not exercised"
    );

    // The other half of the same bound: a framed view already ahead KEEPS its position through a
    // zoom. A bare `.min(now_ms)` satisfies the loop above and fails here — one wheel notch would
    // drag the framed interval off its place.
    let mut parked = parked_at_the_future_limit(NOW, WIDTH);
    parked.zoom_x_at(0.5, WIDTH, WIDTH * 0.5, NOW, XZoom::Ctrl);
    assert!(
        parked.right_time_ms > NOW,
        "a zoom pulled the parked view {} ms back behind the live edge",
        NOW - parked.right_time_ms
    );
}

/// Dropping the `clamp_future_anchor` call from `view.rs:zoom_x_at` must fail: zooming in shortens
/// the window, so an anchor legal at the old scale can end up further ahead than any pan could reach
/// — asserted as the same visible invariant the resize case uses rather than by re-deriving the
/// formula, which would pass even if that formula were wrong in both places.
#[test]
fn zooming_in_cannot_escape_the_future_ceiling() {
    let mut view = parked_at_the_future_limit(NOW, WIDTH);

    for _ in 0..6 {
        view.zoom_x_at(2.0, WIDTH, WIDTH * 0.5, NOW, XZoom::Ctrl);
        let x_now = live_edge_px(&view, NOW, WIDTH);
        assert!(
            x_now >= -0.5,
            "zooming in left the live edge {x_now} px off the left border"
        );
    }
}

/// Restoring the `.or(last_price)` centre fallback, or the unconditional seed range, in
/// `view.rs:update_y` must fail.
///
/// `None` is what [`super::fit_band`] hands over for a window that holds no data of its own — and
/// off the live edge that is not a chart waiting for its first trade, it is a chart the user panned
/// away from the data. Both the seed range (a thousandth of the price) and the centre fallback would
/// then act, and the branch that runs while X is manual applies them with neither lerp nor
/// hysteresis: measured, a settled range of 24 collapsed to 0.6 in a single frame.
#[test]
fn a_window_with_nothing_to_fit_leaves_the_price_scale_alone() {
    let mut view = live_view(NOW, WIDTH);
    settle_y(&mut view, NOW, (990.0, 1010.0), 1000.0);
    let (center, range) = (view.render_center, view.render_range);
    assert!(range > 10.0, "the settled range is degenerate: {range}");

    // Parked ahead of the live edge, as a framed interval can be.
    view.follow = false;
    view.right_time_ms = NOW + 1.0e12;
    view.clamp_future_anchor(NOW, WIDTH);
    // The price has run since; nothing of it is inside the window being looked at.
    for i in 0..4 {
        view.update_y(NOW + 100.0 + i as f64 * 16.0, 400.0, None, Some(1200.0));
    }

    assert!(
        (view.render_range - range).abs() <= range * 1e-3,
        "the price window was rescaled: {range} -> {}",
        view.render_range
    );
    assert!(
        (view.render_center - center).abs() <= range * 1e-3,
        "the price window was recentred: {center} -> {}",
        view.render_center
    );
}

/// Restoring the plain union in `chartdx/data_state/market.rs` must fail here.
///
/// [`super::fit_band`] is the rule that made the case above REACHABLE: the caller used to union the
/// last price and the order-book band into one span, so a window ahead of the live edge arrived as a
/// zero-width `(last, last)` or the ±0.5% book band — never as `None` — and the fit dutifully sized
/// itself to a reference that is not on screen. The distinction is what the window CONTAINS versus
/// what merely has to stay visible, and only the caller knows which is which.
#[test]
fn a_reference_price_is_something_to_fit_only_while_live() {
    let data = Some((990.0, 1010.0));
    let reference = Some((1200.0, 1200.0));

    // The references are the fallback that lets a market with no trades yet show something.
    assert_eq!(super::fit_band(None, reference, true), reference);
    // Otherwise they are not in the window, and nothing is: keep the scale.
    assert_eq!(super::fit_band(None, reference, false), None);
    // With data present the two are unioned either way — an order line is drawn across the whole
    // window, so its price is on screen even when every trade has scrolled off.
    for use_reference in [true, false] {
        assert_eq!(
            super::fit_band(data, reference, use_reference),
            Some((990.0, 1200.0)),
            "use_reference={use_reference}"
        );
    }
    assert_eq!(super::fit_band(data, None, false), data);
    assert_eq!(super::fit_band(None, None, true), None);
}

/// Restoring the plain union of candles and order lines in `chartdx/data_state/market.rs` must fail
/// here, and so must widening [`super::ORDER_FIT_SLACK`] into uselessness.
///
/// One open order carrying a distant target used to drag the whole price range to itself: measured on
/// a live pane, a `+27%` sell with a `-4.5%` stop stretched the fit far past the candles, squeezed
/// them into a corner, and left the translucent entry-to-sell panic zone covering the pane — which
/// reads as "something painted the chart red" rather than as a scale problem. The candles must keep at
/// least half the pane whatever an order asks for.
#[test]
fn a_distant_order_target_cannot_squash_the_candles() {
    let candles = Some((100.0, 110.0));

    // Far below: the fit grows by the allowance and no further, so the candles keep >= half the pane.
    let bounded = super::admit_order_band(candles, Some((10.0, 10.0)))
        .expect("candles and orders both present must produce a band");
    assert_eq!(bounded, (95.0, 110.0), "a distant order must be clipped");
    assert!(
        (110.0 - 100.0) / (bounded.1 - bounded.0) >= 0.5,
        "the candles must keep at least half the pane, got {bounded:?}"
    );

    // The ORDINARY case is untouched: a target inside the allowance still pulls the range to itself.
    assert_eq!(
        super::admit_order_band(candles, Some((108.0, 112.0))),
        Some((100.0, 112.0)),
        "a nearby order target must still be fitted exactly as before"
    );
    // An order INSIDE the candles may not pull an edge inward.
    assert_eq!(
        super::admit_order_band(candles, Some((104.0, 106.0))),
        candles
    );
    // Either side missing leaves the other alone; that is what the caller's `saw_window_data` test
    // depends on, so `Some`-ness has to follow the plain union exactly.
    assert_eq!(super::admit_order_band(candles, None), candles);
    assert_eq!(
        super::admit_order_band(None, Some((10.0, 10.0))),
        Some((10.0, 10.0))
    );
    assert_eq!(super::admit_order_band(None, None), None);
}

/// A candle span of ZERO must still bound a distant order.
///
/// This is the escape hatch the obvious implementation leaves open: `height == 0` looks degenerate
/// enough to fall back to the plain union, but one flat candle is routine on an illiquid market and is
/// exactly when an unbounded union hands the whole pane to a distant order — the very bug above,
/// reachable through its own special case. [`super::ORDER_FIT_MIN_FRAC`] is the floor that closes it.
#[test]
fn a_flat_candle_span_still_bounds_a_distant_order() {
    let bounded = super::admit_order_band(Some((100.0, 100.0)), Some((10.0, 10.0)))
        .expect("a flat candle span is still a span");
    assert_eq!(
        bounded,
        (99.5, 100.0),
        "a flat candle span must fall back to the price-fraction floor, not to a plain union"
    );
}

/// Making the fallback depend on whether the view HAS a price must fail here.
///
/// A pane that has never had window data must go on fitting its reference: a chart opened while the
/// toolbar's Live is already off, or a market with an order book and no trades, has no scale to keep
/// and would otherwise sit on the constructor's zero centre. The tempting test — "does the view know
/// a price yet" — is wrong by exactly one frame: the first fit gives it one, the fallback switches
/// off, and the pane latches onto that first hairline band while the price runs away from it. So the
/// caller's test is a fact about the DATA, which this reproduces frame by frame; that prepare really
/// spells it that way is pinned by the `theme_contract` chart suite.
#[test]
fn a_pane_that_never_had_data_keeps_fitting_its_reference() {
    let mut view = live_view(NOW, WIDTH);
    view.set_manual_persistent();

    // Six frames in which nothing is ever drawn inside the window, while the price runs.
    let saw_window_data = false;
    let mut price = 0.0;
    for i in 0..6 {
        price = 1000.0 + i as f32 * 100.0;
        let band = super::fit_band(None, Some((price, price)), view.follow || !saw_window_data);
        view.update_y(NOW + i as f64 * 16.0, 400.0, band, Some(price));
    }

    assert!(
        (view.render_center - price).abs() <= price * 1e-3,
        "the pane stopped following its reference at {} while the price reached {price}",
        view.render_center
    );
}

/// Raising `view.rs:MIN_PX_PER_MS` above the maximum-window scale must fail these assertions;
/// otherwise deep zoom makes the camera and live edge drift away from the order-book boundary.
#[test]
fn deep_zoom_out_keeps_live_edge_anchored() {
    // Regression: at maximum zoom-out, the chart drifted left of the order book. Below the
    // historical 1e-6 ppm floor (a 365-day window), visible_x capped the window but the camera
    // did not, moving the live edge away from its (1-margin) anchor. The guard must be below min ppm.
    let area = 1300.0_f32;
    let now = 7_200_000.0; // 2 hours since the epoch.
    let mut view = ChartView::new(0.0);
    view.ensure_default_window(area, 60.0, None);
    view.resume_live(now);
    let live_x = area * (1.0 - view.right_margin_frac);

    // Zoom out until clamped (min ppm = area / MAX_WINDOW_MS, about 4e-8 < 1e-6).
    for _ in 0..40 {
        view.zoom_x_at(0.5, area, live_x, now, XZoom::Ctrl);
    }
    let lo = area / super::MAX_WINDOW_MS;
    assert!(
        (view.px_per_ms - lo).abs() <= lo * 1e-3,
        "ppm {} did not reach clamp {}",
        view.px_per_ms,
        lo
    );
    assert!(
        view.px_per_ms < 1e-6,
        "test must cover values below the historical floor"
    );
    assert!(view.follow, "zoom at the live edge must keep follow");

    // The old floor does NOT cap the window: it equals area/ppm (365 days), not area/1e-6.
    view.follow_edge(now, now);
    let (_, window_ms) = view.visible_x(area);
    let expected_window = area / view.px_per_ms;
    assert!(
        (window_ms - expected_window).abs() <= expected_window * 1e-3,
        "window {} != area/ppm {}",
        window_ms,
        expected_window
    );
    // The live edge (now) stays at the (1-margin) width anchor and does not drift left.
    let x_now = live_edge_px(&view, now, area);
    let expected_x = area * (1.0 - view.right_margin_frac);
    assert!(
        (x_now - expected_x).abs() <= area * 0.01,
        "live edge is at {} px, expected {} px",
        x_now,
        expected_x
    );

    // Repeated zoom attempts at the limit do not shift the view (no leftward drift).
    let (left_before, _) = view.visible_x(area);
    for _ in 0..5 {
        view.zoom_x_at(0.5, area, live_x, now, XZoom::Ctrl);
    }
    let (left_after, _) = view.visible_x(area);
    assert!(
        (left_after - left_before).abs() <= window_ms * 1e-3,
        "left edge drifted at the zoom limit: {} -> {}",
        left_before,
        left_after
    );
}

#[test]
fn explicit_follow_off_has_no_auto_return() {
    let now = 100_000.0;
    let mut view = ChartView::new(0.0);
    view.resume_live(now);
    // Explicitly disabling Live does not schedule a delayed return.
    view.set_manual_persistent();
    assert!(!view.follow);
    view.follow_edge(now + 10_000.0, now + 10_000.0);
    assert!(!view.follow);
}

/// A live view settled on `price` with a window of `price * pct`, driven through the same
/// per-frame path the chart uses, so the reference the badge divides by is whatever that path left
/// behind rather than a value the test poked in.
fn settled_view(price: f32, pct: f32, now: f64) -> ChartView {
    let mut view = ChartView::new(0.0);
    view.resume_live(now);
    let half = price * pct * 0.5;
    settle_y(&mut view, now, (price - half, price + half), price);
    view.set_scale_percent(pct);
    view.update_y(now + 100.0, 400.0, Some((price, price)), Some(price));
    view
}

/// Catches measuring the visible scale against the CENTRE OF THE VIEWPORT: a vertical drag moves
/// that centre without touching the zoom, so the badge restated a scale that had not changed —
/// drag a 1% chart down far enough and it read 2%.
#[test]
fn vertical_panning_does_not_change_the_reported_scale() {
    let now = 100_000.0;
    let mut view = settled_view(1000.0, 0.01, now);
    let before = view.visible_scale_percent().expect("scale before the pan");

    // Drag the chart by half its price: with the window at 1% of 1000 that is 500 price units,
    // over the `px_per_price` the settled view computed. Under the old formula the same window
    // would then read against 1500 instead of 1000 — 1% becoming 0.67%.
    let dy = 500.0 * view.px_per_price;
    view.pan_y_px(dy, now);
    view.update_y(now + 200.0, 400.0, Some((1000.0, 1000.0)), Some(1000.0));

    let after = view.visible_scale_percent().expect("scale after the pan");
    assert!(
        (after - before).abs() < 1e-3,
        "panning changed the reported scale: {before} -> {after}"
    );
    // And the old formula really would have: the centre now sits at half the price.
    assert!(
        (view.render_center - 1500.0).abs() < 1.0,
        "the pan did not move the centre as intended: {}",
        view.render_center
    );
}

/// Catches a scale reference that keeps following the live price while the user holds a manual Y
/// view: the window is frozen, so the figure must be frozen with it.
#[test]
fn a_frozen_view_reports_a_frozen_scale_while_the_price_moves() {
    let now = 100_000.0;
    let mut view = settled_view(1000.0, 0.01, now);
    view.pan_y_px(1.0, now);
    let before = view.visible_scale_percent().expect("scale while frozen");

    for i in 1..20 {
        let price = 1000.0 + i as f32 * 50.0;
        view.update_y(now + 200.0 + i as f64 * 16.0, 400.0, None, Some(price));
    }

    let after = view
        .visible_scale_percent()
        .expect("scale after the price ran");
    assert!(
        (after - before).abs() < 1e-3,
        "the frozen view's scale followed the live price: {before} -> {after}"
    );
}

/// Catches reporting a confident percentage for a chart that has no price at all: the badge must
/// hide instead of dividing the window by itself and announcing "100%".
#[test]
fn a_chart_without_a_price_reports_no_scale() {
    let view = ChartView::new(0.0);
    assert_eq!(view.scale_ref_price(), None);
    assert_eq!(view.visible_scale_percent(), None);
}

/// Catches floors tuned for major coins: instruments trade down to 1e-8, where an absolute guard
/// like `1e-6` is eighty times the whole price. Every step the toolbar ships is checked, because
/// the tighter ones fail first: 5% and 2% of 1.2e-8 fall under guards that 10% clears.
#[test]
fn every_toolbar_step_reports_its_scale_on_a_micro_priced_instrument() {
    let now = 100_000.0;
    for step in [0.50, 0.20, 0.10, 0.05, 0.02] {
        let view = settled_view(1.2e-8, step, now);
        let pct = view
            .visible_scale_percent()
            .unwrap_or_else(|| panic!("no scale reported for step {step}"));
        let expected = step * 100.0;
        assert!(
            (pct - expected).abs() < expected * 0.1,
            "step {step}: reported {pct}%, expected about {expected}%"
        );
    }
}

/// Catches a comparison-lock follower measuring the ANCHOR's window against its own price: the
/// window handed over belongs to the anchor, so the percentage must be read against the anchor too
/// — otherwise the same lock badges 1% or 20% depending on what the follower showed beforehand.
#[test]
fn a_locked_follower_reports_the_anchors_scale() {
    let now = 100_000.0;
    let mut follower = settled_view(3000.0, 0.05, now);
    follower.set_y_window(60_000.0, 600.0);
    let pct = follower.visible_scale_percent().expect("locked scale");
    assert!((pct - 1.0).abs() < 0.05, "locked follower reported {pct}%");
}

/// Catches the fixed-percent frame path sizing the window off a different reference than the click
/// did: the range set by the step would be overwritten on the next frame, flashing the zoom.
#[test]
fn a_selected_step_survives_the_next_frame() {
    let now = 100_000.0;
    let mut view = settled_view(1000.0, 0.02, now);
    let after_click = view.render_range;
    view.update_y(now + 300.0, 400.0, Some((999.0, 1001.0)), Some(1000.0));
    let next_frame = view.render_range;
    assert!(
        (next_frame - after_click).abs() / after_click < 0.05,
        "the step's range was rewritten by the next frame: {after_click} -> {next_frame}"
    );
}

/// Weakening `view.rs:apply_frame_request` to accept a one-pixel plot, or dropping retained
/// requests, must fail: an old trade opens blank or a resized trade silently widens its span.
#[test]
fn frame_requests_wait_for_real_width_reframe_on_resize_and_yield_to_user_navigation() {
    let epoch = 1_700_000_000_000.0;
    let start = epoch + 60_000.0;
    let end = start + 120_000.0;
    let mut view = ChartView::new(epoch);
    assert!(view.request_time_range(start, end, 0.0));
    assert!(!view.follow);
    assert!(!view.apply_frame_request(1.0));
    assert!(view.apply_frame_request(900.0));
    let (_, span_900) = view.visible_x(900.0);
    assert!((span_900 - (end - start) as f32).abs() < 0.1);
    assert!(view.apply_frame_request(1400.0));
    let (_, span_1400) = view.visible_x(1400.0);
    assert!((span_1400 - span_900).abs() < 0.1);
    assert!(!view.apply_frame_request(1400.0));
    view.pan_x_px(10.0, epoch + 1_000_000.0, 1400.0);
    let anchor_after_pan = view.right_time_ms;
    assert!(!view.apply_frame_request(900.0));
    assert_eq!(view.right_time_ms, anchor_after_pan);
}

/// Removing the super floor or applying the plain floor below 30 s loses spike detail.
#[test]
fn super_zoom_floor_and_plain_escape_work_at_every_width() {
    for width in [180.0, 760.0, 1900.0] {
        let now = 1_700_000_000_000.0;
        let mut view = ChartView::new(now);
        view.ensure_default_window(width, 60.0, None);
        view.zoom_x_at(1_000_000.0, width, width * 0.5, now, XZoom::Ctrl);
        assert!((view.visible_x(width).1 - 30_000.0).abs() < 0.1);
        view.zoom_x_at(2.0, width, width * 0.5, now, XZoom::Super);
        assert!((view.visible_x(width).1 - 15_000.0).abs() < 0.1);
        view.zoom_x_at(2.0, width, width * 0.5, now, XZoom::Ctrl);
        assert!((view.visible_x(width).1 - 15_000.0).abs() < 0.1);
        view.zoom_x_at(1_000_000.0, width, width * 0.5, now, XZoom::Super);
        assert!((view.visible_x(width).1 - 600.0).abs() < 0.1);
        view.zoom_x_at(2.0, width, width * 0.5, now, XZoom::Ctrl);
        assert!((view.visible_x(width).1 - 600.0).abs() < 0.1);
        view.zoom_x_at(0.5, width, width * 0.5, now, XZoom::Ctrl);
        assert!((view.visible_x(width).1 - 1_200.0).abs() < 0.1);
        view.zoom_x_at(0.025, width, width * 0.5, now, XZoom::Ctrl);
        assert!((view.visible_x(width).1 - 48_000.0).abs() < 0.1);
        view.zoom_x_at(2.0, width, width * 0.5, now, XZoom::Ctrl);
        assert!((view.visible_x(width).1 - 30_000.0).abs() < 0.1);
    }
}

/// Losing the manual cursor anchor in super mode would move the spike being inspected.
#[test]
fn super_zoom_preserves_manual_cursor_time() {
    let width = 900.0;
    let now = 1_700_000_000_000.0;
    let mut view = ChartView::new(now - 100_000.0);
    view.ensure_default_window(width, 60.0, None);
    view.set_manual_persistent();
    view.zoom_x_at(1_000_000.0, width, width * 0.4, now, XZoom::Super);
    let before = view.visible_x(width).0 + width * 0.4 / view.px_per_ms;
    view.zoom_x_at(0.5, width, width * 0.4, now, XZoom::Super);
    let after = view.visible_x(width).0 + width * 0.4 / view.px_per_ms;
    assert!((after - before).abs() < 1.0);
    assert!(!view.is_live(now));
}

/// Super-zoom used to share the unmodified wheel's live pin and throw the cursor away. Zooming
/// into a spike a minute old then needed a Pause click first. Ctrl+Shift still lets go: the
/// cursor time must hold, and Live must drop, the way a pan already does. An unmodified wheel
/// does not — that pin is `zoom_in_is_clamped_to_min_window_30s`.
#[test]
fn zoom_on_a_live_chart_keeps_the_cursor_time_and_lets_go() {
    let width = 900.0;
    let now = 1_700_000_000_000.0;
    let mut view = ChartView::new(now - 100_000.0);
    view.ensure_default_window(width, 60.0, None);
    view.resume_live(now);
    assert!(view.follow);

    let cursor_x = width * 0.4;
    let before = view.visible_x(width).0 + cursor_x / view.px_per_ms;
    view.zoom_x_at(2.0, width, cursor_x, now, XZoom::Super);
    let after = view.visible_x(width).0 + cursor_x / view.px_per_ms;
    assert!(
        (after - before).abs() < 1.0,
        "super zoom moved the time under the cursor by {} ms",
        after - before
    );
    assert!(!view.follow, "super zoom at the cursor kept Live");
    assert!(!view.is_live(now));
}

/// Zooming with the pointer on the live edge must stay live: that is the no-regression half of
/// letting go when the pointer is in history.
#[test]
fn zoom_at_the_live_edge_stays_live() {
    let mut view = live_view(NOW, WIDTH);
    let live_x = WIDTH * (1.0 - view.right_margin_frac);
    view.zoom_x_at(2.0, WIDTH, live_x, NOW, XZoom::Super);
    assert!(view.follow, "super zoom at the live edge dropped Live");
    view.zoom_x_at(0.5, WIDTH, live_x, NOW, XZoom::Ctrl);
    assert!(view.follow, "plain zoom at the live edge dropped Live");
}

/// The super-zoom hotkey has no pointer, so it zooms at the plot centre. On a live chart that
/// centre is in history, and Live must drop the same way Ctrl+Shift+wheel does.
#[test]
fn zoom_at_the_plot_centre_on_a_live_chart_lets_go() {
    let mut view = live_view(NOW, WIDTH);
    view.zoom_x_at(2.0, WIDTH, WIDTH * 0.5, NOW, XZoom::Super);
    assert!(!view.follow, "a centre-anchored super zoom kept Live");
}

/// Moonbot's Ctrl+Right: a dragged, paused chart comes back to the price in ONE frame, on the scale
/// it had picked, rather than easing there over dozens of ticks or keeping the percent parked.
///
/// Plausible breakage: dropping only `manual_price` and letting `update_y` catch up — after a
/// 500-unit drag the `TICK_LERP` slide takes seconds and reads as the chart wandering on its own.
#[test]
fn center_on_price_snaps_a_dragged_paused_chart_back_in_one_frame() {
    let now = 100_000.0;
    let mut view = settled_view(1000.0, 0.01, now);
    let dy = 500.0 * view.px_per_price;
    view.pan_y_px(dy, now);
    view.set_manual_persistent();
    assert!(view.manual_price && !view.follow);

    view.center_on_price(now + 300.0);
    view.update_y(now + 316.0, 400.0, Some((1000.0, 1000.0)), Some(1000.0));

    assert!(!view.manual_price, "the manual Y view survived the return");
    assert!(view.follow, "the explicit pause survived the return");
    assert!(
        (view.render_center - 1000.0).abs() < 1e-3,
        "the centre eased instead of jumping: {}",
        view.render_center
    );
    assert!(!view.auto_price, "the picked percent turned into Auto");
    assert!(
        (view.scale_percent - 0.01).abs() < 1e-6,
        "the picked percent changed: {}",
        view.scale_percent
    );
}

/// #1071, Moonbot's `yZoom`: a right-button zoom is a multiplier on the picked scale, and Ctrl+Right
/// keeps it — only the vertical offset and the live edge are reset. A scale pick drops it.
///
/// Plausible breakage: clearing the zoom together with `manual_price`, which sized the next frame
/// from the bare percent again and read as a reset to the default scale.
#[test]
fn center_on_price_keeps_the_right_button_zoom_on_the_picked_scale() {
    let now = 100_000.0;
    let mut view = settled_view(1000.0, 0.01, now);
    let base = view.render_range;
    // Up by one doubling distance: zoom out to twice the picked window.
    view.rmb_zoom(view.render_center, view.render_range, 1.0, -150.0, now);
    view.pan_y_px(200.0 * view.px_per_price, now);

    view.center_on_price(now + 300.0);
    view.update_y(now + 316.0, 400.0, Some((1000.0, 1000.0)), Some(1000.0));
    assert!(
        (view.render_range - base * 2.0).abs() < base * 1e-3,
        "the zoom was dropped: {} against a picked {}",
        view.render_range,
        base
    );
    assert!(
        (view.render_center - 1000.0).abs() < 1e-3,
        "the offset survived"
    );

    view.set_scale_percent(0.01);
    view.update_y(now + 332.0, 400.0, Some((1000.0, 1000.0)), Some(1000.0));
    assert!(
        (view.render_range - base).abs() < base * 1e-3,
        "a scale pick kept the zoom: {}",
        view.render_range
    );
}

/// The zoom compounds across drags with no total cap; only one gesture is limited to 4x either way.
///
/// Plausible breakage: clamping the multiplier itself (two doubling drags stop at some cap), or
/// forgetting the press-time zoom, which makes the second drag's multiplier start from 1 again
/// and jump the window on its first pixel.
#[test]
fn right_button_zoom_compounds_across_drags_without_a_total_cap() {
    let now = 100_000.0;
    let mut view = settled_view(1000.0, 0.01, now);
    let base = view.render_range;
    let drag = |view: &mut ChartView, dy: f32| {
        let (c, r, z) = (view.render_center, view.render_range, view.price_zoom());
        view.rmb_zoom(c, r, z, dy, now);
    };
    for _ in 0..3 {
        drag(&mut view, -150.0);
    }
    assert!(
        (view.price_zoom() - 8.0).abs() < 1e-4,
        "{}",
        view.price_zoom()
    );
    assert!((view.render_range - base * 8.0).abs() < base * 1e-3);

    // Back down by three doubling distances — two gestures, one may not exceed 4x — lands on the
    // picked window again.
    drag(&mut view, 300.0);
    drag(&mut view, 150.0);
    assert!(
        (view.render_range - base).abs() < base * 1e-3,
        "the drag did not continue from the previous one: {}",
        view.render_range
    );

    // One long gesture still stops at 4x of its own press window.
    drag(&mut view, -1000.0);
    assert!(
        (view.price_zoom() - 4.0).abs() < 1e-4,
        "{}",
        view.price_zoom()
    );
}

/// Zoomed in past the window floor, the kept multiplier must match the window drawn, so Center
/// chart returns to that narrow window rather than to an unrelated default.
///
/// Plausible breakage: storing the multiplier apart from the floored window — it keeps shrinking
/// with every drag, Center chart then fits below the floor, and the degenerate-range fallback
/// replaces the view with a tenth of the price.
#[test]
fn a_zoom_past_the_floor_survives_center_chart_at_the_floor() {
    let now = 100_000.0;
    let mut view = settled_view(1000.0, 0.01, now);
    for _ in 0..12 {
        let (c, r, z) = (view.render_center, view.render_range, view.price_zoom());
        view.rmb_zoom(c, r, z, 300.0, now);
    }
    let floored = view.render_range;
    assert!(
        floored < 0.01,
        "the drags did not reach the floor: {floored}"
    );

    view.center_on_price(now + 300.0);
    view.update_y(now + 316.0, 400.0, Some((1000.0, 1000.0)), Some(1000.0));
    assert!(
        (view.render_range - floored).abs() <= floored * 1e-3,
        "Center chart left the floored window: {} instead of {}",
        view.render_range,
        floored
    );
}

/// A gesture that lands after the request — the drag still in progress when Ctrl+Right was pressed,
/// or the comparison lock re-asserting the anchor's window — cancels the pending snap, so it cannot
/// fire later on an Auto pick that asked for no jump.
#[test]
fn a_gesture_or_a_lock_after_center_on_price_cancels_the_pending_snap() {
    let now = 100_000.0;
    let mut view = settled_view(1000.0, 0.01, now);
    view.center_on_price(now + 300.0);
    view.pan_y_px(1.0, now + 300.0);
    assert!(view.manual_price && !view.center_snap_pending);

    view.center_on_price(now + 400.0);
    view.rmb_zoom(1000.0, 10.0, 1.0, 20.0, now + 400.0);
    assert!(view.manual_price && !view.center_snap_pending);

    view.center_on_price(now + 500.0);
    assert!(view.set_y_window(1200.0, 12.0));
    assert!(view.manual_price && !view.center_snap_pending);
}

/// A pane that has no price yet holds the snap for the frame that can honour it, and an ordinary
/// live tick afterwards eases as before — the snap is one-shot, not a mode.
#[test]
fn center_on_price_waits_for_a_price_and_then_snaps_once() {
    let now = 100_000.0;
    let mut view = settled_view(1000.0, 0.01, now);
    view.pan_y_px(500.0 * view.px_per_price, now);
    view.center_on_price(now + 300.0);

    // Nothing to fit yet: the request must survive this frame.
    view.update_y(now + 316.0, 400.0, None, None);
    assert!(view.center_snap_pending);

    view.update_y(now + 332.0, 400.0, Some((1000.0, 1000.0)), Some(1000.0));
    assert!(!view.center_snap_pending);
    assert!((view.center_price - 1000.0).abs() < 1e-3);

    // A later tick far outside the centre buffer eases rather than jumping.
    view.update_y(now + 348.0, 400.0, Some((1100.0, 1100.0)), Some(1100.0));
    assert!(
        view.center_price > 1000.0 && view.center_price < 1100.0,
        "a plain tick snapped instead of easing: {}",
        view.center_price
    );
}

/// Six hours of history plus a 10% future margin is 24_000_000 ms. Returning the six-hour
/// history figure itself, or treating a missing memory as zero, must fail: the first chart of a
/// run would then open shorter than today's default.
#[test]
fn a_missing_zoom_memory_keeps_the_built_in_opening_window() {
    const SIX_HOUR_WINDOW_MS: f32 = 24_000_000.0;
    assert_eq!(initial_window_ms(None), SIX_HOUR_WINDOW_MS);
    assert_eq!(initial_window_ms(Some(f32::NAN)), SIX_HOUR_WINDOW_MS);
    assert_eq!(initial_window_ms(Some(0.0)), SIX_HOUR_WINDOW_MS);
    assert_eq!(initial_window_ms(Some(-60_000.0)), SIX_HOUR_WINDOW_MS);
}

/// Dropping the clamp to the 30-second plain floor must fail: a remembered 3s super-zoom
/// window would open the next chart below the floor a plain wheel is allowed to use.
#[test]
fn a_remembered_width_is_clamped_to_the_plain_floor_and_the_max_window() {
    assert_eq!(initial_window_ms(Some(1_000.0)), 30_000.0);
    assert_eq!(initial_window_ms(Some(3_000.0)), 30_000.0);
    assert_eq!(initial_window_ms(Some(10_000.0)), 30_000.0);
    assert_eq!(initial_window_ms(Some(30_000.0)), 30_000.0);
    assert_eq!(initial_window_ms(Some(120_000.0)), 120_000.0);
    assert_eq!(initial_window_ms(Some(40_000_000_000.0)), 31_536_000_000.0);
}

/// Seeding a new view from a remembered two-minute window must open that amount of history, not
/// the six-hour built-in default. Skipping `apply_opening_window` would leave every new chart at
/// 24_000_000 ms regardless of what the user just zoomed to.
#[test]
fn a_remembered_width_opens_a_new_chart_at_that_history() {
    const WIDTH: f32 = 1000.0;
    const REMEMBERED_MS: f32 = 120_000.0;
    let mut view = ChartView::new(0.0);
    view.apply_opening_window(Some(REMEMBERED_MS));
    view.ensure_default_window(WIDTH, 60.0, None);
    view.resume_live(0.0);
    let (_, window_ms) = view.visible_x(WIDTH);
    assert!(
        window_ms >= REMEMBERED_MS,
        "opening window {window_ms} ms is shorter than the remembered {REMEMBERED_MS} ms"
    );
    assert!(
        window_ms < REMEMBERED_MS + 60_000.0,
        "opening window {window_ms} ms overshot the remembered width toward the six-hour default"
    );
}

/// A super-zoom memory of 3s must open the next chart at the 30-second plain floor, not at 3s.
/// Super-zoom then reaches its own 0.6-second floor on the opened chart.
/// Opening below that floor would put a chart the user has not super-zoomed into the super-zoom
/// band, where a later plain wheel cannot use the 30-second floor as its in-stop.
#[test]
fn a_super_zoom_memory_opens_at_the_plain_wheel_floor() {
    const WIDTH: f32 = 1600.0;
    let mut view = ChartView::new(0.0);
    view.apply_opening_window(Some(3_000.0));
    view.ensure_default_window(WIDTH, 60.0, None);
    let (_, window_ms) = view.visible_x(WIDTH);
    assert!(
        window_ms >= 30_000.0,
        "super-zoom memory opened below the plain floor at {window_ms} ms"
    );
    assert!(
        window_ms < 30_001.0,
        "super-zoom memory overshot the plain floor toward the six-hour default ({window_ms} ms)"
    );
    view.zoom_x_at(2.0, WIDTH, WIDTH * 0.5, 0.0, XZoom::Ctrl);
    let (_, after_plain) = view.visible_x(WIDTH);
    assert!(
        (after_plain - 30_000.0).abs() < 1.0,
        "plain wheel in-stop on the opened chart was {after_plain} ms, not 30s"
    );
    for _ in 0..8 {
        view.zoom_x_at(2.0, WIDTH, WIDTH * 0.5, 0.0, XZoom::Super);
    }
    let (_, after_super) = view.visible_x(WIDTH);
    assert!(
        (after_super - 600.0).abs() < 1.0,
        "super-zoom on the opened chart did not reach 0.6s ({after_super} ms)"
    );
}

/// Shift+middle-click ppm is an explicit per-window scale and must still win over a remembered
/// width during initialization. Dropping that branch would make a zoom on another chart discard
/// the scale the user synced onto this window.
#[test]
fn a_saved_x_scale_still_wins_over_a_remembered_width() {
    let width = 1200.0;
    let saved_ppm = width / 180_000.0;
    let mut view = ChartView::new(0.0);
    view.apply_opening_window(Some(60_000.0));
    view.ensure_default_window(width, 60.0, Some(saved_ppm));
    assert!((view.px_per_ms - saved_ppm).abs() < 1e-9);
}

/// Applying a remembered width after the first prepared frame must leave the chart alone.
/// Honouring it on every prepare would jump an already-open default-scale chart the moment the
/// user zoomed a different coin.
#[test]
fn a_later_zoom_memory_does_not_jump_an_already_open_chart() {
    const WIDTH: f32 = 1000.0;
    const SIX_HOURS_MS: f32 = 6.0 * 60.0 * 60.0 * 1000.0;
    let mut view = ChartView::new(0.0);
    view.ensure_default_window(WIDTH, 60.0, None);
    view.apply_opening_window(Some(60_000.0));
    view.ensure_default_window(1600.0, 60.0, None);
    view.resume_live(0.0);
    let (left, _) = view.visible_x(1600.0);
    assert!(
        -left >= SIX_HOURS_MS,
        "an already-open chart jumped to the later memory: history {} ms",
        -left
    );
}

/// Three minutes of wall time, the idle auto-return the product asked for. Named here rather than
/// read from the production constant so a drift of that constant turns these tests red.
const THREE_MINUTES_MS: f64 = 3.0 * 60.0 * 1000.0;

/// A live chart must stay live: auto-return is a leave-Live repair, not a heartbeat.
///
/// Breakage: dropping the `follow` early-return in `should_return_to_live` would flip Live on
/// every idle tick even when the user is already following.
#[test]
fn a_live_view_does_not_auto_return() {
    assert!(!should_return_to_live(
        Some(0.0),
        THREE_MINUTES_MS,
        true,
        false,
        1
    ));
}

/// A pan-parked chart returns to Live at three idle minutes and not one millisecond sooner.
///
/// Breakage: shrinking `AUTO_RESUME_LIVE_MS` would yank a parked chart back while the user is
/// still reading it; dropping the idle check would leave it frozen until they press Live.
#[test]
fn a_pan_parked_view_returns_after_three_idle_minutes() {
    let last = 1_000.0;
    assert!(!should_return_to_live(
        Some(last),
        last + THREE_MINUTES_MS - 1.0,
        false,
        false,
        1,
    ));
    assert!(should_return_to_live(
        Some(last),
        last + THREE_MINUTES_MS,
        false,
        false,
        1,
    ));
}

/// A later pan or zoom restarts the three-minute clock, so Live does not jump under the hand.
///
/// Breakage: comparing against the first stamp instead of the newest would auto-return while the
/// user is still navigating.
#[test]
fn a_later_interaction_restarts_the_idle_timer() {
    let first = 1_000.0;
    let second = first + THREE_MINUTES_MS;
    assert!(!should_return_to_live(
        Some(second),
        second + THREE_MINUTES_MS - 1.0,
        false,
        false,
        1,
    ));
}

/// The toolbar/Space Pause must not be undone by the idle timer while any chart is still open.
///
/// Breakage: ignoring `manual_persistent` would turn Live back on under a user who parked on
/// purpose.
#[test]
fn a_deliberate_pause_is_not_revived_while_charts_remain() {
    assert!(!should_return_to_live(
        Some(0.0),
        THREE_MINUTES_MS,
        false,
        true,
        1,
    ));
}

/// Closing every live chart drops leftover Pause, even a deliberate one, so the next open starts Live.
///
/// Breakage: keeping `follow == false` across an empty population would open the next chart paused.
#[test]
fn closing_every_chart_drops_stale_not_live_state() {
    assert!(should_return_to_live(Some(0.0), 0.0, false, true, 0));
    assert!(should_return_to_live(None, 0.0, false, false, 0));
    assert!(!should_return_to_live(None, 0.0, true, false, 0));
}

/// A parked chart with no gesture stamp is not timer-resumed: that leave cannot be proven a pan.
///
/// Breakage: treating `None` as "idle since forever" would revive a chart whose Pause origin is
/// unknown.
#[test]
fn a_park_without_an_interaction_stamp_does_not_timer_resume() {
    assert!(!should_return_to_live(
        None,
        THREE_MINUTES_MS,
        false,
        false,
        1
    ));
}

/// Pan, zoom and Y-drag are the gestures that count as "reading this chart"; a tick is not.
///
/// Breakage: dropping `note_interaction` from those methods would leave the idle clock stuck at
/// the first pan, so a later zoom would not postpone auto-return.
#[test]
fn pan_zoom_and_y_drag_count_as_chart_interaction() {
    let mut view = live_view(NOW, WIDTH);
    view.pan_x_px(WIDTH, NOW, WIDTH);
    assert_eq!(view.last_interaction_ms, Some(NOW));

    view.zoom_x_at(0.5, WIDTH, WIDTH / 2.0, NOW + 10.0, XZoom::Ctrl);
    assert_eq!(view.last_interaction_ms, Some(NOW + 10.0));

    view.pan_y_px(8.0, NOW + 20.0);
    assert_eq!(view.last_interaction_ms, Some(NOW + 20.0));

    view.rmb_zoom(100.0, 10.0, 1.0, 20.0, NOW + 30.0);
    assert_eq!(view.last_interaction_ms, Some(NOW + 30.0));
}

/// Restoring per-frame history range assignment makes all 200 updates change scale instead of
/// retaining it; removing the clipping escape loses the sudden wider band on a short plot.
#[test]
fn history_auto_y_retains_scale_without_clipping() {
    for height in [40.0, 400.0, 1600.0] {
        let mut view = in_history(NOW, WIDTH, WIDTH);
        view.auto_price = true;
        view.update_y(NOW, height, Some((990.0, 1010.0)), None);
        let mut changes = 0;
        for i in 1..=200 {
            let now = NOW + i as f64 * 16.0;
            view.pan_x_px(1.0, now, WIDTH);
            let half = 10.0 + (i % 13) as f32 * 0.02;
            let center = 1000.0 + i as f32 * 0.002;
            let previous = view.px_per_price;
            view.update_y(now, height, Some((center - half, center + half)), None);
            changes += usize::from(previous != view.px_per_price);
            assert!(center - half >= view.render_center - view.render_range * 0.5);
            assert!(center + half <= view.render_center + view.render_range * 0.5);
            assert!(!view.is_live(now));
        }
        assert!(
            changes <= 4,
            "height={height}: {changes} scale changes in 200 pans"
        );
        // The fitted target is still inside the 15% range threshold, but the data exceeds
        // the retained range. At 40 px, its centre drift also stays below the 8 px threshold.
        view.update_y(NOW + 4000.0, height, Some((991.0, 1013.0)), None);
        assert!(view.render_center - view.render_range * 0.5 <= 991.0);
        assert!(view.render_center + view.render_range * 0.5 >= 1013.0);
        let expanded = view.render_range;
        view.update_y(NOW + 4016.0, height, Some((998.0, 1002.0)), None);
        assert!(
            view.render_range < expanded,
            "a large contraction must shrink"
        );
    }
}

/// Applying automatic hysteresis to manual Y would swallow subpixel drags and RMB zoom steps;
/// applying centre hysteresis to a pending explicit snap would leave its old centre behind.
/// Removing history's target/render synchronization makes the first drag jump and rescale.
#[test]
fn history_manual_y_and_explicit_center_snap_remain_exact() {
    let mut view = in_history(NOW, WIDTH, WIDTH);
    view.auto_price = true;
    view.update_y(NOW, 400.0, Some((990.0, 1010.0)), None);
    let before_center = view.render_center;
    let before_scale = view.px_per_price;
    view.update_y(NOW + 8.0, 400.0, Some((989.2, 1011.2)), None);
    view.pan_y_px(0.25, NOW + 16.0);
    let dragged = view.render_center;
    assert!(((dragged - before_center) * before_scale - 0.25).abs() < 0.001);
    view.update_y(NOW + 32.0, 400.0, Some((900.0, 1100.0)), None);
    assert_eq!(view.px_per_price, before_scale, "a Y pan must not zoom");
    assert_eq!(view.render_center, dragged);
    assert_eq!(view.render_center, view.center_price);
    view.rmb_zoom(
        view.center_price,
        view.price_range,
        view.price_zoom(),
        0.25,
        NOW + 48.0,
    );
    let zoomed = view.render_range;
    view.update_y(NOW + 64.0, 400.0, Some((900.0, 1100.0)), None);
    assert_eq!(view.render_range, zoomed);
    view.manual_price = false;
    view.center_snap_pending = true;
    view.update_y(NOW + 80.0, 400.0, Some((990.01, 1010.01)), None);
    assert_eq!(view.render_center, (990.01 + 1010.01) * 0.5);
    assert!(!view.center_snap_pending);
}

/// A source whose trade clock runs ahead of the PC clock (#727): every live anchor must use it.
const SOURCE_AHEAD_MS: f64 = 2_000.0;

#[test]
fn live_anchors_follow_the_source_clock_offset() {
    let mut view = live_view(NOW, WIDTH);
    view.set_live_offset_ms(SOURCE_AHEAD_MS);
    view.resume_live(NOW);
    assert_eq!(view.right_time_ms, NOW + SOURCE_AHEAD_MS);

    // A small drag toward the corrected edge rejoins live, measured against that edge.
    view.pan_x_px(20.0, NOW, WIDTH);
    assert!(!view.follow);
    view.pan_x_px(-15.0, NOW, WIDTH);
    assert!(
        view.follow,
        "a drag back to the corrected edge must rejoin live"
    );
    assert_eq!(view.right_time_ms, NOW + SOURCE_AHEAD_MS);
}

#[test]
fn the_future_ceiling_is_measured_from_the_corrected_edge() {
    let mut plain = parked_at_the_future_limit(NOW, WIDTH);
    let mut shifted = live_view(NOW, WIDTH);
    shifted.set_live_offset_ms(SOURCE_AHEAD_MS);
    shifted.follow = false;
    shifted.right_time_ms = NOW + 1.0e12;
    shifted.clamp_future_anchor(NOW, WIDTH);
    plain.clamp_future_anchor(NOW, WIDTH);
    assert_eq!(shifted.right_time_ms, plain.right_time_ms + SOURCE_AHEAD_MS);
}

/// An invalid scale broadcast must leave a follower's time scale and position usable.
/// Existing view tests never call the external X-scale synchronization entry point.
#[test]
fn x_sync_rejects_invalid_broadcasts_after_a_valid_scale() {
    for ppm in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.0, -0.25] {
        let mut view = ChartView::new(1000.0);
        assert!(view.set_px_per_ms_sync(0.25, 2000.0));
        assert!(!view.set_px_per_ms_sync(ppm, 3000.0));
        assert_eq!(view.px_per_ms, 0.25);
        assert_eq!(view.right_time_ms, 2000.0);
    }
}

/// A historical follower accepts a changed scale without being pulled to the live edge.
/// Existing pan tests do not exercise synchronization while browsing history.
#[test]
fn x_sync_preserves_history_and_stops_rebroadcasting_an_unchanged_scale() {
    let mut view = ChartView::new(1000.0);
    view.set_manual_persistent();
    assert!(view.set_px_per_ms_sync(0.25, 2000.0));
    assert_eq!(view.px_per_ms, 0.25);
    assert_eq!(view.right_time_ms, 1000.0);
    assert!(!view.follow);
    assert!(!view.set_px_per_ms_sync(0.25, 3000.0));
}

/// A live scale broadcast follows the source clock and replaces retained interval framing.
/// Existing framing tests cover local gestures, not an external synchronized zoom.
#[test]
fn x_sync_tracks_the_live_clock_and_supersedes_retained_framing() {
    let mut view = ChartView::new(1000.0);
    view.set_live_offset_ms(-250.0);
    assert!(view.set_px_per_ms_sync(0.25, 3000.0));
    assert_eq!(view.right_time_ms, 2750.0);
    assert!(view.follow);

    assert!(view.request_time_range(100.0, 500.0, 0.0));
    assert!(view.apply_frame_request(800.0));
    assert!(view.set_px_per_ms_sync(0.25, 4000.0));
    assert!(!view.apply_frame_request(1200.0));
    view.ensure_default_window(1200.0, 60.0, None);
    assert_eq!(view.px_per_ms, 0.25);
}

/// Process launch for the #688 tests: hours before `NOW_688`, as after a long session.
const LAUNCH_688: f64 = 1_700_000_000_000.0;
/// Wall clock for the #688 tests, six hours after launch.
const NOW_688: f64 = LAUNCH_688 + 6.0 * 3_600_000.0;

/// One pixel of time at the view's current scale: the anchor is quantized to whole pixels.
fn one_px_ms(view: &ChartView) -> f64 {
    1.0 / view.px_per_ms as f64
}

/// Catches `park_at_live_edge` parking a never-prepared view where it stands (#688): a chart
/// opened while the toolbar shows Pause would open at the process-launch timestamp, hours behind
/// the market on an empty plot, and could never rejoin on its own.
#[test]
fn pause_parks_a_never_prepared_view_at_now_not_at_launch() {
    let mut view = ChartView::new(LAUNCH_688);
    view.park_at_live_edge(NOW_688);
    assert!(!view.follow);
    assert!(
        view.manual_persistent(),
        "the application-wide Pause stays sticky"
    );
    assert!((view.right_time_ms - NOW_688).abs() <= one_px_ms(&view));
}

/// Catches `park_at_live_edge` dragging a view the user had already panned into history back to
/// `now`: only a following view is pinned, a parked one keeps its position.
#[test]
fn pause_leaves_a_view_in_history_where_it_was() {
    let mut view = ChartView::new(LAUNCH_688);
    view.resume_live(NOW_688);
    view.pan_x_px(5_000.0, NOW_688, 1_000.0);
    let parked_at = view.right_time_ms;
    assert!(parked_at < NOW_688 - 1_000.0);
    view.park_at_live_edge(NOW_688 + 60_000.0);
    assert_eq!(view.right_time_ms, parked_at);
}

/// Catches the per-chart Pause stamping a manual park (#688): a chart at the live edge must stay
/// "at the edge, clock stopped" — following, rejoin-able, not walking — pinned at the Pause's `now`.
#[test]
fn per_chart_pause_freezes_the_clock_without_a_manual_park() {
    let mut view = ChartView::new(LAUNCH_688);
    view.resume_live(NOW_688);
    assert!(view.set_clock_frozen(true, NOW_688));
    assert!(view.follow, "a frozen chart is still at the edge");
    assert!(!view.manual_persistent());
    assert!(!view.is_live(NOW_688), "nothing may walk a frozen anchor");
    let pinned = view.right_time_ms;
    view.follow_edge(NOW_688 + 30_000.0, NOW_688 + 30_000.0);
    assert_eq!(
        view.right_time_ms, pinned,
        "the anchor advanced under Pause"
    );
    assert!(!view.set_clock_frozen(true, NOW_688 + 1.0), "idempotent");
}

/// Catches a chart opened under the per-chart Pause freezing at the launch timestamp (#688).
#[test]
fn per_chart_pause_pins_a_never_prepared_view_at_now() {
    let mut view = ChartView::new(LAUNCH_688);
    view.set_clock_frozen(true, NOW_688);
    assert!((view.right_time_ms - NOW_688).abs() <= one_px_ms(&view));
    assert!(view.follow);
}

/// Catches the per-chart Live failing to re-anchor a chart the user had panned into history:
/// MoonBot's button brings every chart back to `now` (#688).
#[test]
fn per_chart_live_reanchors_a_panned_view_to_now() {
    let mut view = ChartView::new(LAUNCH_688);
    view.resume_live(NOW_688);
    view.set_clock_frozen(true, NOW_688);
    view.pan_x_px(5_000.0, NOW_688, 1_000.0);
    assert!(!view.follow);
    let later = NOW_688 + 90_000.0;
    assert!(view.set_clock_frozen(false, later));
    assert!(view.follow && view.is_live(later));
    assert_eq!(view.right_time_ms, later);
}

/// Catches the plain wheel walking a frozen chart's anchor to `now` (#688, #680): on a chart at the
/// edge it stays a scale-only gesture, and the clock it scales under is stopped.
#[test]
fn plain_wheel_on_a_frozen_view_scales_only() {
    let mut view = ChartView::new(LAUNCH_688);
    view.ensure_default_window(1_000.0, 60.0, None);
    view.resume_live(NOW_688);
    view.set_clock_frozen(true, NOW_688);
    let pinned = view.right_time_ms;
    view.zoom_x_at(1.25, 1_000.0, 500.0, NOW_688 + 45_000.0, XZoom::Plain);
    assert!(view.follow, "plain wheel keeps a chart at the edge");
    assert_eq!(view.right_time_ms, pinned);
}

/// Catches the per-chart idle auto-return firing early, on a toolbar Pause, or on a chart that never
/// left the edge: only a pan/zoom leave idle for `AUTO_RESUME_LIVE_MS` is due (#657, #688).
#[test]
fn idle_return_is_due_only_after_an_idle_pan_leave() {
    let mut view = ChartView::new(LAUNCH_688);
    view.resume_live(NOW_688);
    assert!(!view.idle_return_due(NOW_688 + super::AUTO_RESUME_LIVE_MS));
    view.pan_x_px(5_000.0, NOW_688, 1_000.0);
    assert!(!view.idle_return_due(NOW_688 + super::AUTO_RESUME_LIVE_MS - 1.0));
    assert!(view.idle_return_due(NOW_688 + super::AUTO_RESUME_LIVE_MS));
    view.set_manual_persistent();
    assert!(!view.idle_return_due(NOW_688 + 10.0 * super::AUTO_RESUME_LIVE_MS));
}

/// Catches a time-scale sync from another chart walking an anchor the per-chart Pause froze (#688).
#[test]
fn x_sync_keeps_a_frozen_anchor() {
    let mut view = ChartView::new(LAUNCH_688);
    view.resume_live(NOW_688);
    view.set_clock_frozen(true, NOW_688);
    let pinned = view.right_time_ms;
    assert!(view.set_px_per_ms_sync(view.px_per_ms * 2.0, NOW_688 + 60_000.0));
    assert_eq!(
        view.right_time_ms, pinned,
        "the sync resumed a paused chart"
    );
}

/// The interval told is the interval drawn: before a width is known, once it is, and after a zoom.
/// A strip under the chart draws its frame from it.
#[test]
fn the_shown_range_is_what_is_framed_and_then_what_is_drawn() {
    let hour = 3_600_000.0;
    let mut view = ChartView::new(0.0);
    assert!(view.request_time_range(10.0 * hour, 12.0 * hour, 0.25));
    let framed = (9.0 * hour, 13.0 * hour);
    assert_eq!(view.shown_range(1.0), Some(framed), "no width yet");
    assert!(view.apply_frame_request(1_000.0));
    let (from, to) = view.shown_range(1_000.0).expect("a plot");
    assert!((from - framed.0).abs() < 1_000.0 && (to - framed.1).abs() < 1_000.0);
    view.zoom_x_at(2.0, 1_000.0, 500.0, 100.0 * hour, XZoom::Ctrl);
    let (from, to) = view.shown_range(1_000.0).expect("a plot");
    assert!((from - 10.0 * hour).abs() < 1_000.0 && (to - 12.0 * hour).abs() < 1_000.0);
    assert_eq!(view.shown_range(1.0), None, "no plot to speak of");
}

/// A month from the epoch an hour is still drawn evenly and a minute is not.
#[test]
fn the_epoch_is_too_far_for_a_close_look_only() {
    let day = 86_400_000.0;
    let mut view = ChartView::new(0.0);
    view.show_time_range(30.0 * day, 30.0 * day + 3_600_000.0, 1_000.0, 0.0);
    assert!(!view.epoch_too_far(1_000.0));
    view.show_time_range(30.0 * day, 30.0 * day + 60_000.0, 1_000.0, 0.0);
    assert!(view.epoch_too_far(1_000.0));
    view.epoch_ms = 30.0 * day;
    assert!(!view.epoch_too_far(1_000.0));
}
