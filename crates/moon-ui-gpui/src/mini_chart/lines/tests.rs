//! Dashes and the cut of a line to the plot.

use moon_chart::mini_chart::PlotRect;
use moon_core::figures::LineKind;

use super::{clip, dash_pattern, dashes};

const PLOT: PlotRect = PlotRect {
    left: 0.0,
    top: 0.0,
    right: 100.0,
    bottom: 50.0,
};

/// A dashed segment is mostly ink and partly gap, a solid one is one piece. Mutation: return the
/// whole segment for every pattern, or swap on and off.
#[test]
fn dashes_cover_the_on_fraction_of_the_segment() {
    assert_eq!(dashes((0.0, 0.0), (100.0, 0.0), &[]).len(), 1);
    let pattern = dash_pattern(LineKind::Dash, 1.0);
    let parts = dashes((0.0, 0.0), (100.0, 0.0), &pattern);
    let ink: f32 = parts.iter().map(|(a, b)| b.0 - a.0).sum();
    // 6 on, 4 off: 60 % ink, give or take the cut at the end.
    assert!((55.0..=65.0).contains(&ink), "ink {ink}");
    assert!(parts.len() >= 9);
}

/// Mutation: clamp the ends to the plot instead of cutting the line — its slope changes.
#[test]
fn a_line_is_cut_where_it_crosses_the_plot() {
    let cut = clip((-100.0, -50.0), (300.0, 150.0), PLOT, 0.0).unwrap();
    assert_eq!(cut, ((0.0, 0.0), (100.0, 50.0)));
    let inside = ((10.0, 40.0), (90.0, 5.0));
    assert_eq!(clip(inside.0, inside.1, PLOT, 0.0), Some(inside));
    // Right to left, the direction stays.
    assert_eq!(
        clip((200.0, 25.0), (-100.0, 25.0), PLOT, 0.0),
        Some(((100.0, 25.0), (0.0, 25.0)))
    );
}

/// Mutation: test the ends alone — a line passing the corner outside is then drawn.
#[test]
fn a_line_that_misses_the_plot_is_dropped() {
    assert_eq!(clip((0.0, 60.0), (100.0, 60.0), PLOT, 2.0), None);
    assert_eq!(clip((-40.0, 40.0), (40.0, 120.0), PLOT, 0.0), None);
    assert_eq!(clip((f32::NAN, 0.0), (1.0, 1.0), PLOT, 0.0), None);
    // Half of a 4 px stroke on the edge still shows.
    assert!(clip((0.0, 51.0), (100.0, 51.0), PLOT, 4.0).is_some());
}
