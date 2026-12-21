//! Price and time to pixels and back for one plot rectangle, and the price range worth showing.

use std::ops::Range;

use moon_core::figures::Proj;
use moon_core::market::ChartCandle;

use crate::auto_figures::{bar_ok, positive};

/// Room left above and below the shown prices, as a share of their range.
const PRICE_PAD: f64 = 0.08;

/// Smallest range a chart is measured by, as a share of the price: a market that has not moved has
/// a range of zero, and a line in the middle of the plot is still a chart.
const FLAT_RANGE: f64 = 1e-6;

/// A plot rectangle in the painter's pixels, `y` growing downwards.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlotRect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl PlotRect {
    pub fn width(self) -> f32 {
        self.right - self.left
    }

    pub fn height(self) -> f32 {
        self.bottom - self.top
    }

    /// Whether a pixel is on the plot, its edges included.
    pub fn contains(self, (x, y): (f32, f32)) -> bool {
        (self.left..=self.right).contains(&x) && (self.top..=self.bottom).contains(&y)
    }
}

/// A vertical stretch of the plot in pixels, `top <= bottom`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    pub top: f32,
    pub bottom: f32,
}

/// Indices of the bars that reach into the time window `(from, to)`, by binary search: `bars` are
/// ascending by open time and each lasts `tf_ms`.
pub fn visible(bars: &[ChartCandle], tf_ms: i64, (from, to): (f64, f64)) -> Range<usize> {
    let tf = tf_ms as f64;
    let start = bars.partition_point(|b| b.t_open_ms + tf <= from);
    let len = bars[start..].partition_point(|b| b.t_open_ms < to);
    start..start + len
}

/// The price range a chart of `bars` shows, `(low, high)`, padded so nothing touches the edge.
///
/// `keep` are prices worth having on screen — a level, the edge of a zone. One is taken in when it
/// lies no further outside the bars than `reach` times their own range; a further one would flatten
/// the candles to show an empty distance. Each is judged against the bars alone, so the answer does
/// not depend on their order.
///
/// `None` when no bar has a readable range.
pub fn price_range(bars: &[ChartCandle], keep: &[f64], reach: f64) -> Option<(f64, f64)> {
    let (lo, hi) = bars
        .iter()
        .filter(|b| bar_ok(b))
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), b| {
            (lo.min(f64::from(b.low)), hi.max(f64::from(b.high)))
        });
    if lo > hi {
        return None;
    }
    let span = |lo: f64, hi: f64| (hi - lo).max(hi * FLAT_RANGE);
    let room = span(lo, hi) * reach;
    let (lo, hi) = keep
        .iter()
        .filter_map(|p| positive(*p))
        .filter(|p| lo - p <= room && p - hi <= room)
        .fold((lo, hi), |(a, b), p| (a.min(p), b.max(p)));
    let pad = span(lo, hi) * PRICE_PAD;
    Some((lo - pad, hi + pad))
}

/// One chart's mapping between market coordinates and pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scale {
    plot: PlotRect,
    /// Unix ms at the plot's left and right edge.
    window: (f64, f64),
    /// Price at the plot's bottom and top edge.
    prices: (f64, f64),
}

impl Scale {
    /// The mapping of a time window and a price range onto `plot`.
    ///
    /// `None` when any of the three is empty, reversed or not finite: there is nothing to draw and
    /// no pointer to answer for.
    pub fn new(plot: PlotRect, window: (f64, f64), prices: (f64, f64)) -> Option<Self> {
        let grows = |(a, b): (f64, f64)| a.is_finite() && b.is_finite() && b > a;
        let sides = |a: f32, b: f32| grows((f64::from(a), f64::from(b)));
        (sides(plot.left, plot.right)
            && sides(plot.top, plot.bottom)
            && grows(window)
            && grows(prices))
        .then_some(Self {
            plot,
            window,
            prices,
        })
    }

    pub fn plot(&self) -> PlotRect {
        self.plot
    }

    /// Unix ms at the plot's left and right edge.
    pub fn window(&self) -> (f64, f64) {
        self.window
    }

    /// Pixel of an instant; past the plot's edges for one outside the window.
    pub fn x(&self, t_ms: f64) -> f32 {
        let (from, to) = self.window;
        self.plot.left + ((t_ms - from) / (to - from) * f64::from(self.plot.width())) as f32
    }

    /// Pixel of a price; past the plot's edges for one outside the range.
    pub fn y(&self, price: f64) -> f32 {
        let (lo, hi) = self.prices;
        self.plot.top + ((hi - price) / (hi - lo) * f64::from(self.plot.height())) as f32
    }

    /// Instant under a pixel, the inverse of [`Self::x`].
    pub fn time_at(&self, x: f32) -> f64 {
        let (from, to) = self.window;
        from + f64::from(x - self.plot.left) / f64::from(self.plot.width()) * (to - from)
    }

    /// Price under a pixel, the inverse of [`Self::y`].
    pub fn price_at(&self, y: f32) -> f64 {
        let (lo, hi) = self.prices;
        hi - f64::from(y - self.plot.top) / f64::from(self.plot.height()) * (hi - lo)
    }

    /// Width in pixels of `ms` milliseconds: of one bar when it is the timeframe. Its inverse use,
    /// a drag of `dx` pixels in slots, is `dx / px_of(tf_ms)`.
    pub fn px_of(&self, ms: f64) -> f32 {
        let (from, to) = self.window;
        (ms / (to - from) * f64::from(self.plot.width())) as f32
    }
}

/// A figure is hit-tested on a mini chart by the same code as on the main one.
impl Proj for Scale {
    fn x_of_time(&self, time_ms: f64) -> f32 {
        self.x(time_ms)
    }

    fn y_of_price(&self, price: f64) -> f32 {
        self.y(price)
    }

    fn time_at_x(&self, x: f32) -> f64 {
        self.time_at(x)
    }

    fn price_at_y(&self, y: f32) -> f64 {
        self.price_at(y)
    }
}

#[cfg(test)]
mod tests;
