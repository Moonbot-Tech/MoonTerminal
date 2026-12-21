//! The window's limits, and what a zoom, a pan and a new bar do to it.

use super::*;

const LEN: f64 = 500.0;
const M5: i64 = 300_000;

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// The slot a point of the plot shows, counted from the newest bar's end (negative is history).
fn slot_at(v: Viewport, anchor: f64) -> f64 {
    v.right() - (1.0 - anchor) * v.shown()
}

/// The share is of the PLOT, not of the bars: 60 bars at 40 % blank are 100 slots. Mutation:
/// `bars * (1 + share)`.
#[test]
fn the_newest_bars_open_with_a_share_of_the_plot_blank() {
    let v = Viewport::latest(60.0, 0.4, LEN);
    assert!(close(v.shown(), 100.0) && close(v.right(), 40.0), "{v:?}");
}

/// A short history fills the plot it is given instead of huddling at its right. Mutation: drop the
/// `min(len)`.
#[test]
fn a_short_series_is_shown_whole() {
    let v = Viewport::latest(200.0, 0.0, 41.0);
    assert!(close(v.shown(), 41.0), "{v:?}");
}

/// Mutation: take the blank slots of the width before the zoom limit cut it — 100 bars asked for at
/// 60 % then open with three quarters of the plot empty.
#[test]
fn the_blank_share_holds_at_the_zoom_limits() {
    let wide = Viewport::latest(100.0, 0.6, 100.0);
    assert!(
        close(wide.shown(), 200.0) && close(wide.right(), 120.0),
        "{wide:?}"
    );
    let short = Viewport::latest(5.0, 0.4, 5.0);
    assert!(
        close(short.shown(), MIN_SHOWN) && close(short.right(), 8.0),
        "{short:?}"
    );
}

/// Mutation: anchor at an edge, or apply the factor to `right`.
#[test]
fn a_zoom_keeps_the_slot_under_the_pointer() {
    let v = Viewport::latest(200.0, 0.2, LEN).pan(120.0, LEN);
    for anchor in [0.0, 0.3, 1.0] {
        for factor in [0.7, 1.2] {
            let z = v.zoom(factor, anchor, LEN);
            assert!(close(z.shown(), v.shown() * factor));
            assert!(
                close(slot_at(z, anchor), slot_at(v, anchor)),
                "{anchor} {factor}"
            );
        }
    }
}

/// The anchor holds at the closest zoom too: a wheel turned on past it must not creep sideways.
/// Mutation: move the edge by the asked factor instead of the one that took effect.
#[test]
fn a_zoom_past_the_limit_moves_nothing() {
    let v = Viewport::latest(MIN_SHOWN, 0.0, LEN).pan(100.0, LEN);
    assert_eq!(v.zoom(0.5, 0.2, LEN), v);
    let wide = v.zoom(1e9, 0.5, LEN);
    assert!(close(wide.shown(), 2.0 * LEN), "{wide:?}");
}

/// Neither end lets the bars leave the plot. Mutation: clamp to the series length alone (the
/// history end shows an empty plot), or drop the blank limit.
#[test]
fn a_pan_stops_where_bars_would_leave_the_plot() {
    let v = Viewport::latest(100.0, 0.0, LEN);
    let oldest = v.pan(1e9, LEN);
    assert!(close(oldest.right(), MIN_SHOWN - LEN), "{oldest:?}");
    let newest = v.pan(-1e9, LEN);
    assert!(close(newest.right(), 100.0 * MAX_BLANK_SHARE), "{newest:?}");
}

/// Fewer bars than the closest zoom: the clamp's ends must not cross (`f64::clamp` panics).
#[test]
fn a_series_shorter_than_the_closest_zoom_is_no_panic() {
    for len in [0.0, 1.0, 5.0] {
        let v = Viewport::latest(100.0, 0.4, len)
            .zoom(3.0, 0.5, len)
            .pan(50.0, len);
        assert!(close(v.shown(), MIN_SHOWN) && v.right() >= 0.0, "{v:?}");
    }
}

/// Mutation: move the edge at the live edge too, or never.
#[test]
fn a_new_bar_scrolls_the_live_edge_and_leaves_history_in_place() {
    let live = Viewport::latest(100.0, 0.2, LEN);
    assert_eq!(live.follow(3.0, LEN + 3.0), live);

    let history = live.pan(200.0, LEN);
    let before = history.time_window(0.0, M5);
    let after = history
        .follow(3.0, LEN + 3.0)
        .time_window(3.0 * M5 as f64, M5);
    assert!(close(before.0, after.0) && close(before.1, after.1));
}

/// A series replaced by a much shorter one pulls the window back over it. Mutation: skip the clamp
/// in `follow`.
#[test]
fn a_replaced_series_pulls_the_window_back() {
    let v = Viewport::latest(200.0, 0.0, LEN)
        .pan(300.0, LEN)
        .follow(0.0, 60.0);
    assert!(v.shown() <= 120.0 && v.right() >= MIN_SHOWN - 60.0, "{v:?}");
}

/// Garbage from an event leaves the window as it was. Mutation: multiply without the check — a NaN
/// window then never recovers.
#[test]
fn a_non_finite_gesture_changes_nothing() {
    let v = Viewport::latest(100.0, 0.2, LEN);
    assert_eq!(v.zoom(f64::NAN, 0.5, LEN), v);
    assert_eq!(v.zoom(0.0, 0.5, LEN), v);
    assert_eq!(v.pan(f64::INFINITY, LEN), v);
}

/// A hole of three buckets counts as three slots: the axis is time. Mutation: `bars.len()`.
#[test]
fn the_length_counts_the_holes() {
    let bar = |slot: i64| ChartCandle {
        t_open_ms: (slot * M5) as f64,
        open: 1.0,
        high: 1.0,
        low: 1.0,
        close: 1.0,
        volume: 0.0,
        quote_volume: 0.0,
    };
    assert_eq!(series_slots(&[bar(10), bar(11), bar(15)], M5), 6.0);
    assert_eq!(series_slots(&[], M5), 0.0);
    assert_eq!(series_slots(&[bar(10)], 0), 0.0);
}
