//! Precision scrolling must not run through the roster on a single short swipe.

use super::*;

/// A 527-device-pixel panel at 125% cannot grow a pixel wider. With combined DPI and
/// zoom, scrolling must place the same snapped column boundary back at the viewport edge.
#[test]
fn fractional_zoom_closes_the_viewport_and_the_scrolled_leading_edge() {
    let scroll = ScrollHandle::new();
    let strip = Strip::fit(vec![132.; 4], 421.6, 1.25, &scroll);
    assert_eq!(
        strip.widths[..3]
            .iter()
            .map(|w| (w * 1.25).round() as i32)
            .sum::<i32>(),
        527
    );
    let scale = 1.0625;
    scroll.set_offset(point(-px(132.), px(0.)));
    let strip = Strip::fit(vec![132.; 5], 425. / scale, scale, &scroll);
    assert_eq!(strip.first, 1);
    assert_eq!(scroll.offset().x, -px(140. / scale));
    assert_eq!(
        strip.widths[1..4]
            .iter()
            .map(|w| (w * scale).round() as i32)
            .sum::<i32>(),
        425
    );
}

/// A burst of small pixel deltas earns one step, and an empty phase event leaves it there.
#[test]
fn touchpad_accumulates_and_zero_does_not_reverse() {
    let scroll = ScrollHandle::new();
    let mut wheel = Wheel::default();
    let strip = Strip::fit(vec![132.; 6], 264., 1., &scroll);
    let delta = |x| ScrollWheelEvent {
        delta: ScrollDelta::Pixels(point(px(x), px(0.))),
        ..Default::default()
    };
    for _ in 0..11 {
        assert_eq!(strip.step(&delta(-11.), &mut wheel), Some(px(0.)));
    }
    assert_eq!(strip.step(&delta(-11.), &mut wheel), Some(-px(132.)));
    scroll.set_offset(point(-px(132.), px(0.)));
    let strip = Strip::fit(vec![132.; 6], 264., 1., &scroll);
    assert_eq!(strip.step(&delta(0.), &mut wheel), Some(-px(132.)));
    let notch = ScrollWheelEvent {
        delta: ScrollDelta::Lines(point(0., 1.)),
        ..Default::default()
    };
    assert_eq!(strip.step(&notch, &mut wheel), Some(px(0.)));
}
