//! Bars to columns: what each shows, and how runs of thin ones merge.

use super::*;
use crate::mini_chart::test_bars::{M5_MS, bar};
use crate::mini_chart::{PlotRect, Viewport, price_range, series_slots};

const VOLUME: Span = Span {
    top: 100.0,
    bottom: 120.0,
};

/// A plot `width` px wide and 100 px tall over the window of `view`.
fn scale_of(bars: &[ChartCandle], view: Viewport, width: f32) -> Scale {
    let window = view.time_window(bars.last().unwrap().t_open_ms, M5_MS);
    let prices = price_range(&bars[visible(bars, M5_MS, window)], &[], 0.0).unwrap();
    let plot = PlotRect {
        left: 0.0,
        top: 0.0,
        right: width,
        bottom: 100.0,
    };
    Scale::new(plot, window, prices).unwrap()
}

/// All of `bars` across `width` px.
fn whole(bars: &[ChartCandle], width: f32) -> Scale {
    let len = series_slots(bars, M5_MS);
    scale_of(bars, Viewport::latest(len, 0.0, len), width)
}

fn series(n: usize) -> Vec<ChartCandle> {
    (0..n).map(|i| bar(i, 10.0, 12.0, 9.0, 11.0)).collect()
}

/// Mutation: swap open and close, centre the column on the open time, or measure the body by the
/// high and low.
#[test]
fn a_wide_bar_is_a_wick_and_a_body() {
    let mut bars = series(40);
    bars[3] = bar(3, 11.0, 12.0, 9.0, 10.0);
    let scale = whole(&bars, 400.0);
    let g = build(&bars, M5_MS, &scale, None);
    assert_eq!(g.columns.len(), 40);
    assert!((g.body_w - 7.0).abs() < 1e-4);
    let (up, down) = (&g.columns[0], &g.columns[3]);
    assert!((up.x - 5.0).abs() < 1e-3 && (down.x - 35.0).abs() < 1e-3);
    assert_eq!((up.wick.top, up.wick.bottom), (scale.y(12.0), scale.y(9.0)));
    let (direction, body) = up.body.unwrap();
    assert_eq!(direction, Direction::Up);
    assert_eq!((body.top, body.bottom), (scale.y(11.0), scale.y(10.0)));
    assert_eq!(down.body.unwrap().0, Direction::Down);
    assert_eq!(up.volume, None);
}

/// A ring bar knows its high and low only. Mutation: read an unknown price as zero or as the other
/// end of the range — it comes out as a full candle with a made-up colour.
#[test]
fn a_bar_without_an_open_or_a_close_has_no_body() {
    let mut bars = series(40);
    bars[1] = bar(1, f32::NAN, 12.0, 9.0, f32::NAN);
    bars[2].close = f32::NAN;
    bars[4] = bar(4, f32::NAN, 10.0, 10.0, f32::NAN);
    let scale = whole(&bars, 400.0);
    let g = build(&bars, M5_MS, &scale, Some(VOLUME));
    for i in [1, 2] {
        assert_eq!(g.columns[i].body, None, "bar {i}");
        assert_eq!(g.columns[i].wick, g.columns[0].wick);
        assert!(g.columns[i].volume.is_some());
    }
    // A flat one has nothing but its pixel to be seen by.
    let flat = g.columns[4].wick;
    assert!((flat.bottom - flat.top - 1.0).abs() < 1e-3);
}

/// Mutation: drop the one-pixel floor — a doji vanishes.
#[test]
fn a_doji_keeps_a_pixel_of_body() {
    let mut bars = series(40);
    bars[0] = bar(0, 10.5, 12.0, 9.0, 10.5);
    let g = build(&bars, M5_MS, &whole(&bars, 400.0), None);
    let body = g.columns[0].body.unwrap().1;
    assert!((body.bottom - body.top - 1.0).abs() < 1e-3);
}

/// Four hundred bars on a hundred pixels: four to a pixel, so eight to a column. The merged candle
/// is the run's own: its extremes, its first open, its last close, its summed turnover.
///
/// Mutation: keep one bar of each run, take the tallest turnover instead of the sum, or stop
/// merging (400 columns on 100 px).
#[test]
fn thin_bars_merge_into_whole_runs() {
    let mut bars = series(400);
    // Bars 8..16 are one run (the series starts at midnight, on every run's boundary).
    bars[8] = bar(8, 11.5, 11.6, 9.0, 11.0);
    bars[11] = bar(11, 10.0, 20.0, 5.0, 11.0);
    bars[15] = bar(15, 10.0, 12.0, 9.0, 9.5);
    for b in &mut bars[8..16] {
        b.quote_volume = 3.0;
    }
    let scale = whole(&bars, 100.0);
    let g = build(&bars, M5_MS, &scale, Some(VOLUME));
    assert_eq!(g.columns.len(), 50);
    let merged = &g.columns[1];
    assert_eq!(
        (merged.wick.top, merged.wick.bottom),
        (scale.y(20.0), scale.y(5.0))
    );
    let (direction, body) = merged.body.unwrap();
    assert_eq!(direction, Direction::Down);
    assert_eq!((body.top, body.bottom), (scale.y(11.5), scale.y(9.5)));
    // 24 against 8 everywhere else: the full band, and a third of it.
    let height = |c: &Column| c.volume.map(|v| v.bottom - v.top).unwrap();
    assert!((height(merged) - 20.0).abs() < 1e-3);
    assert!((height(&g.columns[2]) - 20.0 / 3.0).abs() < 1e-3);
}

/// A run that ends on a bar without a close has no close itself; an unreadable bar inside one costs
/// only itself. Mutation: let the resample see the zero low — the whole column goes.
#[test]
fn a_run_keeps_an_unknown_close_unknown_and_drops_only_the_bad_bar() {
    let mut bars = series(400);
    bars[15].close = f32::NAN;
    bars[18].low = 0.0;
    let g = build(&bars, M5_MS, &whole(&bars, 100.0), None);
    assert_eq!(g.columns.len(), 50);
    assert_eq!(g.columns[1].body, None);
    assert!(g.columns[2].body.is_some());
}

/// Sliding the window by one bar leaves every column that is in both pictures with the same shape:
/// a run is a stretch of time, not a stretch of the plot. Mutation: count the runs from the first
/// visible bar.
#[test]
fn a_pan_slides_the_merged_columns() {
    // Every bar its own shape, so a regrouped run cannot pass for the old one.
    let bars: Vec<ChartCandle> = (0..500)
        .map(|i| {
            let k = (i * 37 % 101) as f32 / 10.0;
            bar(i, 50.0 + k, 62.0 + k, 40.0 - k, 51.0 - k)
        })
        .collect();
    let len = series_slots(&bars, M5_MS);
    let tall = |view: Viewport| {
        // One price scale for both, so shapes are comparable.
        let window = view.time_window(bars.last().unwrap().t_open_ms, M5_MS);
        let scale = Scale::new(
            PlotRect {
                left: 0.0,
                top: 0.0,
                right: 60.0,
                bottom: 100.0,
            },
            window,
            price_range(&bars, &[], 0.0).unwrap(),
        )
        .unwrap();
        build(&bars, M5_MS, &scale, None).columns
    };
    let view = Viewport::latest(200.0, 0.0, len);
    let (a, b) = (tall(view), tall(view.pan(1.0, len)));
    let step = 60.0 / 200.0;
    let mut both = 0;
    for c in &a {
        if let Some(moved) = b.iter().find(|m| (m.x - c.x - step).abs() < 1e-3) {
            assert_eq!((moved.wick, moved.body), (c.wick, c.body));
            both += 1;
        }
    }
    assert!(both + 1 >= a.len(), "{both} of {}", a.len());
}

/// The run at the left edge holds a spike the window does not show and the scale was not told of.
/// Mutation: drop the clamp — its wick runs down over the turnover band.
#[test]
fn a_run_cut_by_the_edge_stays_inside_the_plot() {
    let mut bars = series(400);
    bars[200] = bar(200, 10.0, 90.0, 1.0, 11.0);
    // 196 bars back: the window opens at bar 204, inside the run 200..208.
    let scale = scale_of(&bars, Viewport::latest(196.0, 0.0, 400.0), 49.0);
    let g = build(&bars, M5_MS, &scale, Some(VOLUME));
    let edge = g.columns[0].wick;
    assert_eq!((edge.top, edge.bottom), (0.0, 100.0));
}

/// The output is bounded by the plot, not by the series. Mutation: drop the visible slice, or the
/// merge.
#[test]
fn the_output_is_bounded_by_the_plot() {
    let bars = series(50_000);
    let len = series_slots(&bars, M5_MS);
    let g = build(&bars, M5_MS, &whole(&bars, 300.0), Some(VOLUME));
    assert!(g.columns.len() <= 152, "{}", g.columns.len());
    let near = scale_of(&bars, Viewport::latest(30.0, 0.0, len), 300.0);
    assert_eq!(build(&bars, M5_MS, &near, None).columns.len(), 30);
}

/// A bar nobody traded in has no turnover bar, and one with garbage for it neither. Mutation:
/// divide by the tallest without the check — `0 / 0` on a series without turnover.
#[test]
fn no_turnover_draws_no_bar() {
    let mut bars = series(40);
    for b in &mut bars {
        b.quote_volume = 0.0;
    }
    bars[1].quote_volume = f32::NAN;
    let g = build(&bars, M5_MS, &whole(&bars, 400.0), Some(VOLUME));
    assert!(g.columns.iter().all(|c| c.volume.is_none()));
}
