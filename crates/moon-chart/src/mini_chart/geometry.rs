//! Visible bars turned into the columns a painter fills.

use moon_core::market::ChartCandle;
use moon_core::market::candles::{bucket_open_ms, resample};

use super::scale::{Scale, Span, visible};
use crate::auto_figures::{bar_ok, close_of, open_of};

/// Narrowest column drawn, in pixels. Bars narrower than this are merged: side by side they would
/// overlap or miss the pixel grid altogether.
const MIN_COLUMN_PX: f32 = 2.0;

/// Width of a body as a share of its column.
const BODY_SHARE: f32 = 0.7;

/// Which way a bar with a known open and close went. A bar that closed where it opened went up, as
/// on the main chart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

/// One candle: a bar, or a run of them merged.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Column {
    /// Middle of the column in pixels.
    pub x: f32,
    /// From the high to the low.
    pub wick: Span,
    /// Direction and open-to-close stretch, at least one pixel tall; `None` for a bar that has only
    /// a range, which has no direction to draw.
    pub body: Option<(Direction, Span)>,
    /// The turnover bar; `None` where nothing traded, or when no volume was asked for.
    pub volume: Option<Span>,
}

/// Everything the visible bars draw as.
#[derive(Debug, Clone, PartialEq)]
pub struct Geometry {
    /// Left to right.
    pub columns: Vec<Column>,
    /// Width of a body and of a turnover bar, in pixels.
    pub body_w: f32,
}

/// Lay the bars inside `scale`'s window out as columns, with their turnover inside `volume` when it
/// is given, the tallest one filling it.
///
/// The work is proportional to the visible bars and the output to the plot's width: once a bar is
/// narrower than [`MIN_COLUMN_PX`], whole runs of them are resampled into one candle — the same
/// resample that builds a coarser timeframe, so an unknown open or close stays unknown and the
/// turnover is the run's sum. The runs stand on the Unix-epoch grid, not on the left edge of the
/// plot, so a pan slides the columns instead of regrouping them.
pub fn build(bars: &[ChartCandle], tf_ms: i64, scale: &Scale, volume: Option<Span>) -> Geometry {
    let slot_px = scale.px_of(tf_ms as f64);
    if !(slot_px > 0.0) {
        return Geometry {
            columns: Vec::new(),
            body_w: 0.0,
        };
    }
    let run = (MIN_COLUMN_PX / slot_px).ceil().max(1.0) as i64;
    let step_ms = tf_ms.saturating_mul(run);
    // Whole runs at both edges, or the outermost columns would change shape as bars slide in.
    let (from, to) = scale.window();
    let whole = if run == 1 {
        (from, to)
    } else {
        (
            bucket_open_ms(from, step_ms),
            bucket_open_ms(to, step_ms) + step_ms as f64,
        )
    };
    // Unreadable bars go before the merge: one zero low would take its whole run with it.
    let mut rows: Vec<ChartCandle> = bars[visible(bars, tf_ms, whole)]
        .iter()
        .filter(|b| bar_ok(b))
        .copied()
        .collect();
    if run > 1 {
        let mut merged = Vec::new();
        resample(&rows, step_ms, &mut merged);
        rows = merged;
    }
    let turnover = |b: &ChartCandle| {
        if b.quote_volume.is_finite() {
            b.quote_volume.max(0.0)
        } else {
            0.0
        }
    };
    let top_turnover = rows.iter().map(turnover).fold(0.0, f32::max);
    // A run cut by an edge reaches past the window, so its extremes may lie outside the prices the
    // window was scaled by; left alone they would run over whatever stands above or below the plot.
    let plot = scale.plot();
    let y = |price: f64| scale.y(price).clamp(plot.top, plot.bottom);
    let columns = rows
        .iter()
        .map(|b| {
            let body = open_of(b).zip(close_of(b)).map(|(open, close)| {
                let direction = if close >= open {
                    Direction::Up
                } else {
                    Direction::Down
                };
                (
                    direction,
                    at_least_a_pixel(y(open.max(close)), y(open.min(close))),
                )
            });
            let (high, low) = (y(f64::from(b.high)), y(f64::from(b.low)));
            let traded = turnover(b);
            Column {
                x: scale.x(b.t_open_ms + step_ms as f64 / 2.0),
                wick: match body {
                    Some(_) => Span {
                        top: high,
                        bottom: low,
                    },
                    // Nothing else marks a range-only bar, so a flat one must not vanish.
                    None => at_least_a_pixel(high, low),
                },
                body,
                volume: volume.filter(|_| traded > 0.0).map(|band| Span {
                    top: band.bottom - (traded / top_turnover * (band.bottom - band.top)).max(1.0),
                    bottom: band.bottom,
                }),
            }
        })
        .collect();
    Geometry {
        columns,
        body_w: (slot_px * run as f32 * BODY_SHARE).max(1.0),
    }
}

/// The stretch from `top` to `bottom`, grown downwards to one pixel when it is thinner.
fn at_least_a_pixel(top: f32, bottom: f32) -> Span {
    Span {
        top,
        bottom: bottom.max(top + 1.0),
    }
}

#[cfg(test)]
mod tests;
