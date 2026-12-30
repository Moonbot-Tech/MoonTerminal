use gpui::{Pixels, Point, point};

use super::CutHold;
use crate::panels::ChartPanel;

impl ChartPanel {
    /// How long the band the chart draws is, milliseconds.
    pub(crate) fn cut_band_ms(&self) -> Option<f64> {
        let band = self.chart.cut_band()?;
        Some(band.to_ms - band.from_ms)
    }

    /// The middle of the first pane's plot, in the window's coordinates.
    pub(crate) fn plot_center(&self) -> Point<Pixels> {
        let plot = self.local_plot_rect(0).expect("a plot");
        let (bounds, ..) = self.chart.slot_geometry().expect("a drawn chart");
        let scale = self.chart.slot_scale_factor();
        let at = |start: f32, long: f32| gpui::px((start + long / 2.0) / scale);
        bounds.origin + point(at(plot.x, plot.w), at(plot.y, plot.h))
    }
}

/// A mark is the same dragged either way, and time right of the live edge is not part of it.
///
/// Mutation: keep the far end as it is, and a mark drawn to the right margin promises trades of the
/// future: every one of them would be told as not whole.
#[test]
fn a_mark_is_time_that_has_passed() {
    let span = |from_ms, to_ms| {
        CutHold {
            pane: 0,
            core: 1,
            market: "SYNUSDT".into(),
            from_ms,
            from_x: 0.0,
            to_ms,
            moved: true,
        }
        .span(10_000)
    };
    assert_eq!(span(2_000.0, 5_000.4), Some((2_000, 5_000)));
    assert_eq!(span(5_000.4, 2_000.0), Some((2_000, 5_000)));
    assert_eq!(span(9_000.0, 12_000.0), Some((9_000, 10_000)));
    assert_eq!(span(11_000.0, 12_000.0), None);
    assert_eq!(span(3_000.0, 3_000.2), None);
}
