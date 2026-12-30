//! The band of the cut tool: the stretch of time being marked on a chart, or marked and still being
//! asked about.
//!
//! It rides the readout batch as the percent ruler's band does (`ruler.rs`), and for the same
//! reason: the batch is written anew with every present, so a pointer drag costs a present and
//! rebuilds no layer, and every GPU backend draws it already. It is kept by its coin and in time,
//! not by a pane's place and in pixels, so it stays on its trades while the chart moves on and a
//! neighbouring chart is closed.

use moon_core::session::CoreId;

use super::ChartEngine;
use super::ruler::{BORDER_ALPHA, FILL_ALPHA, band_between, point_px};
use super::types::{ChartViewGpu, ReadoutRect};

/// A marked stretch of one chart.
#[derive(Clone, Debug, PartialEq)]
pub struct CutBand {
    pub core: CoreId,
    pub market: String,
    /// Its first and its last moment, Unix milliseconds.
    pub from_ms: f64,
    pub to_ms: f64,
}

impl CutBand {
    /// The band's rectangle on the plot of `view`, over its whole height; `None` where the chart
    /// looks elsewhere.
    ///
    /// Args:
    ///     ink: The crosshair's colour, which the theme keeps apart from its background.
    ///     sf: Physical pixels in a logical one: the edges' width.
    pub(super) fn rect(
        &self,
        view: &ChartViewGpu,
        epoch_ms: f64,
        ink: [f32; 4],
        sf: f32,
    ) -> Option<ReadoutRect> {
        let price = f64::from(view.view_price0);
        let (from, _) = point_px(view, epoch_ms, self.from_ms, price)?;
        let (to, _) = point_px(view, epoch_ms, self.to_ms, price)?;
        let (top, bottom) = (view.bounds[1], view.bounds[1] + view.bounds[3]);
        let dst = band_between((from, top), (to, bottom), view.bounds)?;
        let [r, g, b, _] = ink;
        Some(ReadoutRect {
            dst,
            bg: [r, g, b, FILL_ALPHA],
            border: [r, g, b, BORDER_ALPHA],
            m: [sf, 1.0, 1.0, 0.0],
        })
    }
}

impl ChartEngine {
    /// Show, move or take away the band of the cut tool.
    ///
    /// Returns:
    ///     Whether anything the chart draws changed.
    pub fn set_cut_band(&mut self, band: Option<CutBand>) -> bool {
        let mut state = self.state.borrow_mut();
        if state.cut_band == band {
            return false;
        }
        state.cut_band = band;
        state.needs_present = true;
        true
    }
}

#[cfg(test)]
mod tests;
