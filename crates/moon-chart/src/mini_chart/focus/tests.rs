//! The bars a chart opens on for a level.

use super::*;

fn level(since: f64, ranked_atr: f64) -> Option<FocusLevel> {
    Some(FocusLevel { since, ranked_atr })
}

/// A level first touched a hundred bars ago: the reference finds a span of 170 bars and shows two thirds
/// of it, which still holds the first touch. Mutation: the room taken off the span instead of added,
/// or the whole span shown.
#[test]
fn a_level_is_seen_from_its_first_touch() {
    assert_eq!(focus_bars(level(100.0, 0.5)), 113.0);
    assert_eq!(focus_bars(level(400.0, -0.5)), 413.0);
}

/// Mutation: drop either clamp — a level born on the last bar opens on twenty bars, one born a week
/// ago on candles a fraction of a pixel wide.
#[test]
fn the_view_stays_between_its_limits() {
    assert_eq!(focus_bars(level(1.0, 0.0)), 80.0);
    assert_eq!(focus_bars(level(5_000.0, 0.0)), 533.0);
}

/// Without a level near, on either side, the chart opens wide. Mutation: compare the signed distance.
#[test]
fn a_far_level_opens_the_widest_view() {
    assert_eq!(focus_bars(None), 533.0);
    assert_eq!(focus_bars(level(100.0, 8.0)), 113.0);
    assert_eq!(focus_bars(level(100.0, -8.1)), 533.0);
}

/// Mutation: `clamp` on a NaN — it stays one, and so does the view.
#[test]
fn a_level_without_numbers_opens_the_widest_view() {
    assert_eq!(focus_bars(level(f64::NAN, 1.0)), 533.0);
    assert_eq!(focus_bars(level(100.0, f64::NAN)), 533.0);
}
