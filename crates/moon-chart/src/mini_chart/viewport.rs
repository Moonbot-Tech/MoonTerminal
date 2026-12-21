//! Which part of a series a mini chart shows: how many bar slots, and where the right edge stands.
//!
//! Everything is counted in SLOTS — one slot is one bar of the series' timeframe, traded or not —
//! and measured from the newest bar, so the view of a live chart needs no update when a bar comes
//! in: its right edge keeps its distance from the newest one. Slots are fractional, so a drag moves
//! the chart by the pixel rather than by the bar.

use moon_core::market::ChartCandle;

/// Fewest slots a chart zooms in to, and the fewest slots of history a pan leaves inside it.
pub const MIN_SHOWN: f64 = 20.0;

/// Most of the plot that may stand empty right of the newest bar, as a share of the shown slots.
pub const MAX_BLANK_SHARE: f64 = 0.8;

/// Widest zoom, in lengths of the series: past it the chart is mostly empty plot.
const MAX_SHOWN_LENGTHS: f64 = 2.0;

/// Length of `bars` in slots, from the first bar's open to the last one's end, holes included.
///
/// Zero for an empty series or a timeframe that is not positive.
pub fn series_slots(bars: &[ChartCandle], tf_ms: i64) -> f64 {
    let (Some(first), Some(last)) = (bars.first(), bars.last()) else {
        return 0.0;
    };
    if tf_ms <= 0 {
        return 0.0;
    }
    let slots = ((last.t_open_ms - first.t_open_ms) / tf_ms as f64).round() + 1.0;
    if slots.is_finite() {
        slots.max(1.0)
    } else {
        0.0
    }
}

/// The visible window over a series, in slots.
///
/// Every operation takes the series' present length ([`series_slots`]) and returns a window kept
/// inside it: [`MIN_SHOWN`] slots at least, twice the series at most, at least [`MIN_SHOWN`] slots
/// of history (or all of a shorter one) left of the right edge, and no more than
/// [`MAX_BLANK_SHARE`] of the plot empty.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    /// Slots across the plot, bars and empty ones together.
    shown: f64,
    /// Slots from the end of the newest bar to the plot's right edge: positive are empty slots
    /// right of it, negative are newer bars hidden behind the edge.
    right: f64,
}

impl Default for Viewport {
    /// The closest zoom on the newest bars, for a chart that has no series yet.
    fn default() -> Self {
        Self {
            shown: MIN_SHOWN,
            right: 0.0,
        }
    }
}

impl Viewport {
    /// The newest `bars` bars — all of a shorter series — with `blank_share` of the plot left
    /// empty right of them. Where the zoom limits do not allow that many slots or so few, the
    /// share holds and the bars give way.
    pub fn latest(bars: f64, blank_share: f64, len: f64) -> Self {
        let blank_share = finite_or(blank_share, 0.0).clamp(0.0, MAX_BLANK_SHARE);
        let bars = finite_or(bars, len).min(len).max(1.0);
        let shown = clamp_shown(bars / (1.0 - blank_share), len);
        Self {
            shown,
            right: shown * blank_share,
        }
        .clamped(len)
    }

    /// Slots across the plot.
    pub fn shown(self) -> f64 {
        self.shown
    }

    /// Slots right of the newest bar: positive empty, negative hidden bars.
    pub fn right(self) -> f64 {
        self.right
    }

    /// Show `factor` times as many slots (above one zooms out), keeping the slot under `anchor` in
    /// place. `anchor` runs from 0 at the plot's left edge to 1 at its right.
    pub fn zoom(self, factor: f64, anchor: f64, len: f64) -> Self {
        if !(factor.is_finite() && factor > 0.0) {
            return self;
        }
        let from_right = 1.0 - finite_or(anchor, 1.0).clamp(0.0, 1.0);
        let shown = clamp_shown(self.shown * factor, len);
        Self {
            shown,
            right: self.right + (shown - self.shown) * from_right,
        }
        .clamped(len)
    }

    /// Move the chart right by `slots`, bringing older bars in; negative brings newer ones.
    ///
    /// A drag applies its whole distance to the window it started from, not each step to the last
    /// one: a step swallowed at the edge would otherwise stay lost when the pointer comes back.
    pub fn pan(self, slots: f64, len: f64) -> Self {
        Self {
            right: self.right - finite_or(slots, 0.0),
            ..self
        }
        .clamped(len)
    }

    /// The window after the series changed under it: `added` slots appended after the bar that was
    /// the newest (zero when only older bars or prices changed), `len` its new length.
    ///
    /// At the live edge nothing moves in slots, so the chart follows the newest bar. In history the
    /// same bars stay in view: the edge falls behind by what was appended.
    pub fn follow(self, added: f64, len: f64) -> Self {
        let right = if self.right < 0.0 {
            self.right - finite_or(added, 0.0)
        } else {
            self.right
        };
        Self { right, ..self }.clamped(len)
    }

    /// The window in Unix ms, `(left, right)`, over a series whose newest bar opened at
    /// `newest_open_ms`.
    pub fn time_window(self, newest_open_ms: f64, tf_ms: i64) -> (f64, f64) {
        let tf = tf_ms as f64;
        let right = newest_open_ms + (1.0 + self.right) * tf;
        (right - self.shown * tf, right)
    }

    /// The window pulled into the limits of a series `len` slots long (see the type's doc).
    fn clamped(self, len: f64) -> Self {
        let shown = clamp_shown(self.shown, len);
        let oldest = (MIN_SHOWN - len).min(0.0);
        Self {
            shown,
            right: self.right.clamp(oldest, shown * MAX_BLANK_SHARE),
        }
    }
}

/// `shown` between the closest zoom and [`MAX_SHOWN_LENGTHS`] of the series.
fn clamp_shown(shown: f64, len: f64) -> f64 {
    shown.clamp(MIN_SHOWN, (len * MAX_SHOWN_LENGTHS).max(MIN_SHOWN))
}

/// `v`, or `or` when it is not a finite number.
fn finite_or(v: f64, or: f64) -> f64 {
    if v.is_finite() { v } else { or }
}

#[cfg(test)]
mod tests;
