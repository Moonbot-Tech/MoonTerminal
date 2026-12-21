//! Precision scrolling must not run through the roster on a single short swipe.

use super::*;

/// A burst of small pixel deltas earns one step, and an empty phase event leaves it there.
#[test]
fn touchpad_accumulates_and_zero_does_not_reverse() {
    let scroll = ScrollHandle::new();
    let mut wheel = Wheel::default();
    let strip = Strip::fit(vec![132.; 6], 264., &scroll);
    let delta = |x| ScrollWheelEvent {
        delta: ScrollDelta::Pixels(point(px(x), px(0.))),
        ..Default::default()
    };
    for _ in 0..11 {
        assert_eq!(strip.step(&delta(-11.), &mut wheel), Some(px(0.)));
    }
    assert_eq!(strip.step(&delta(-11.), &mut wheel), Some(-px(132.)));
    scroll.set_offset(point(-px(132.), px(0.)));
    let strip = Strip::fit(vec![132.; 6], 264., &scroll);
    assert_eq!(strip.step(&delta(0.), &mut wheel), Some(-px(132.)));
    let notch = ScrollWheelEvent {
        delta: ScrollDelta::Lines(point(0., 1.)),
        ..Default::default()
    };
    assert_eq!(strip.step(&notch, &mut wheel), Some(px(0.)));
}
