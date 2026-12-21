//! Pixels against prices and times, and the range the plot is scaled to.

use super::*;
use crate::mini_chart::test_bars::{M5_MS, bar};

const PLOT: PlotRect = PlotRect {
    left: 100.0,
    top: 50.0,
    right: 500.0,
    bottom: 250.0,
};

/// A series from `(high, low)` pairs; each bar opens at its low and closes at its high.
fn series(hl: &[(f32, f32)]) -> Vec<ChartCandle> {
    hl.iter()
        .enumerate()
        .map(|(i, &(h, l))| bar(i, l, h, l, h))
        .collect()
}

/// Mutation: swap the axis direction, or forget the plot's origin in one of the inverses.
#[test]
fn a_pixel_maps_back_to_its_price_and_time() {
    let s = Scale::new(PLOT, (1_000_000.0, 3_000_000.0), (10.0, 20.0)).unwrap();
    assert_eq!((s.x(1_000_000.0), s.x(3_000_000.0)), (100.0, 500.0));
    assert_eq!((s.y(20.0), s.y(10.0)), (50.0, 250.0));
    for (x, y) in [(100.0, 50.0), (317.0, 111.0), (520.0, 260.0)] {
        assert!((s.x(s.time_at(x)) - x).abs() < 1e-3);
        assert!((s.y(s.price_at(y)) - y).abs() < 1e-3);
    }
    assert_eq!(s.px_of(1_000_000.0), 200.0);
}

/// Mutation: accept an empty range — every price then maps to infinity.
#[test]
fn a_degenerate_plot_window_or_range_has_no_scale() {
    let ok = ((0.0, 1.0), (1.0, 2.0));
    assert!(Scale::new(PLOT, ok.0, ok.1).is_some());
    let flat = PlotRect {
        bottom: PLOT.top,
        ..PLOT
    };
    assert!(Scale::new(flat, ok.0, ok.1).is_none());
    assert!(Scale::new(PLOT, (1.0, 1.0), ok.1).is_none());
    assert!(Scale::new(PLOT, ok.0, (2.0, 1.0)).is_none());
    assert!(Scale::new(PLOT, ok.0, (f64::NAN, 1.0)).is_none());
}

/// Mutation: compare open times alone — the bar cut by the left edge disappears.
#[test]
fn a_bar_cut_by_an_edge_is_still_visible() {
    let bars = series(&[(2.0, 1.0); 10]);
    let tf = M5_MS as f64;
    let at = |slots: f64| bars[0].t_open_ms + slots * tf;
    assert_eq!(visible(&bars, M5_MS, (at(2.5), at(5.5))), 2..6);
    // An edge exactly on a boundary shows no sliver of the neighbour.
    assert_eq!(visible(&bars, M5_MS, (at(2.0), at(5.0))), 2..5);
    assert_eq!(visible(&bars, M5_MS, (at(20.0), at(30.0))), 10..10);
    assert_eq!(visible(&bars, M5_MS, (at(-9.0), at(-1.0))), 0..0);
}

/// Mutation: take the far level in, or judge the second level against the range the first one
/// already widened.
#[test]
fn a_near_level_widens_the_range_and_a_far_one_does_not() {
    let bars = series(&[(110.0, 100.0), (108.0, 102.0)]);
    let bare = price_range(&bars, &[], 0.5).unwrap();
    assert!((bare.0 - 99.2).abs() < 1e-9 && (bare.1 - 110.8).abs() < 1e-9);

    let near = price_range(&bars, &[114.0], 0.5).unwrap();
    assert!((near.1 - (114.0 + 14.0 * 0.08)).abs() < 1e-9);
    // 118 is 8 above the bars, past half of their range; 114 does not bring it closer.
    assert_eq!(price_range(&bars, &[114.0, 118.0], 0.5), Some(near));
    assert_eq!(price_range(&bars, &[118.0, 114.0], 0.5), Some(near));
    assert_eq!(
        price_range(&bars, &[f64::NAN, -5.0, 0.0], f64::INFINITY),
        Some(bare)
    );
}

/// Mutation: pad by the range alone — a flat market then has no scale and draws nothing.
#[test]
fn a_flat_market_still_has_a_range() {
    let price = 0.000_012_34_f32;
    let (lo, hi) = price_range(&[bar(0, price, price, price, price)], &[], 0.0).unwrap();
    assert!(lo < f64::from(price) && f64::from(price) < hi);
    assert!(Scale::new(PLOT, (0.0, 1.0), (lo, hi)).is_some());
}

/// Mutation: measure the reach by a range of zero — zero times an endless reach is not a number,
/// and the level is refused.
#[test]
fn an_endless_reach_takes_every_level_even_on_a_flat_market() {
    let bars = [bar(0, 5.0, 5.0, 5.0, 5.0)];
    let (_, hi) = price_range(&bars, &[9.0], f64::INFINITY).unwrap();
    assert!(hi > 9.0, "{hi}");
}

/// Mutation: drop the readable-bar filter — one zero low flattens the whole chart.
#[test]
fn an_unreadable_bar_does_not_reach_the_range() {
    let mut bars = series(&[(110.0, 100.0), (110.0, 100.0)]);
    let clean = price_range(&bars, &[], 0.0);
    bars[1].low = 0.0;
    assert_eq!(price_range(&bars, &[], 0.0), clean);
    bars[0].high = f32::NAN;
    assert_eq!(price_range(&bars, &[], 0.0), None);
}
