//! Composes the open candle's cached intraday prefix and retained five-second path.

use moon_core::market::candles::{ChartCandle, PATH_MINI_MS, PathMini};

/// One price range placed at its real time and duration on the plot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PathBar {
    /// Open time relative to the chart epoch, in milliseconds.
    pub t_open_rel: f32,
    /// Width in milliseconds, including a clipped seam between data sources.
    pub duration_ms: f32,
    pub low: f32,
    pub high: f32,
    /// Whether the range's middle is not below the previous range's; colours the bar the way
    /// a rising candle is coloured.
    pub rising: bool,
}

/// The shortest width a placed bar is given, in milliseconds. A candle row's `tf_rel` of `0` reads
/// as "the series timeframe" in the candle shaders, so a bar squeezed to nothing would come back
/// five seconds wide.
const MIN_BAR_MS: f64 = 1.0;

/// Places mini-candles left of the raw dots, independently of the hide setting.
///
/// A mini-candle spans from its own open to the next one's, at most [`PATH_MINI_MS`]: MoonProto
/// folds evicted prints in batches and every batch re-anchors its first mini, so on a busy market
/// minis open one or two seconds apart. Five seconds each, they would stack several deep once the
/// chart is stretched. The last mini of `minis` keeps the full width; an append that brings its
/// successor trims it with [`fit_before`].
///
/// Args:
///     minis: Mini-candles, oldest first.
///     start_ms: Absolute opening of the current candle or an earlier hidden bucket.
///     dots_left_ms: Absolute time of the oldest trade cross the pane holds; a mini whose bar
///         would reach past it waits (see [`ready_minis`]). `f64::INFINITY` places everything;
///         NaN nothing.
///     epoch_ms: Chart epoch the output is relative to.
///     prev_mid: Middle of the last bar already placed, to colour the first new bar.
///     out: Receives the placed bars (appended).
///
/// Returns:
///     The middle of the last placed bar, or `prev_mid` when none was placed.
pub fn place_path(
    minis: &[PathMini],
    start_ms: f64,
    dots_left_ms: f64,
    epoch_ms: f64,
    prev_mid: Option<f32>,
    out: &mut Vec<PathBar>,
) -> Option<f32> {
    let mut prev = prev_mid;
    if !start_ms.is_finite() || dots_left_ms.is_nan() {
        return prev;
    }
    for (i, mini) in minis.iter().enumerate() {
        let width = mini_width(minis, i);
        if mini.t_open_ms < start_ms || mini.t_open_ms + width > dots_left_ms {
            continue;
        }
        // A successor at or before this open: MoonProto only appends strictly newer minis, so
        // this guards malformed input rather than a case the core produces.
        if !(width >= MIN_BAR_MS) {
            continue;
        }
        let mid = (mini.low + mini.high) * 0.5;
        out.push(PathBar {
            t_open_rel: (mini.t_open_ms - epoch_ms) as f32,
            duration_ms: width as f32,
            low: mini.low,
            high: mini.high,
            rising: prev.is_none_or(|p| mid >= p),
        });
        prev = Some(mid);
    }
    prev
}

/// The width a placed bar keeps once the next bar opens at `next_open_rel`: never past it, never
/// wider than it was, and never under [`MIN_BAR_MS`] (see there). All in the same relative
/// milliseconds as [`PathBar`].
pub fn fit_before(t_open_rel: f32, duration_ms: f32, next_open_rel: f32) -> f32 {
    let gap = next_open_rel - t_open_rel;
    if !gap.is_finite() {
        return duration_ms;
    }
    gap.min(duration_ms).max(MIN_BAR_MS as f32)
}

/// The width mini `i` is drawn with: up to the next mini's open, at most [`PATH_MINI_MS`]; the
/// last of the slice, its successor unknown yet, keeps the full five seconds.
fn mini_width(minis: &[PathMini], i: usize) -> f64 {
    let open = minis[i].t_open_ms;
    minis.get(i + 1).map_or(PATH_MINI_MS, |next| {
        (next.t_open_ms - open).min(PATH_MINI_MS)
    })
}

/// How many of `minis`, oldest first, [`place_path`] can settle against `dots_left_ms`: each one
/// whose bar ends at or before the oldest cross the pane holds. The rest still lie under crosses
/// and wait until those leave the pane's ring. The bar's own width counts, not a nominal five
/// seconds, or a mini closed early by its successor would leave a blank strip at the seam.
pub fn ready_minis(minis: &[PathMini], dots_left_ms: f64) -> usize {
    (0..minis.len())
        .take_while(|&i| minis[i].t_open_ms + mini_width(minis, i) <= dots_left_ms)
        .count()
}

/// Places cached ranges up to the first mini-candle or raw dot. One-minute data wins every
/// overlap over the cached five-minute rows, and those over the core's `ring` rows, which stand off
/// the clock grid; partial seams clip time width rather than overlap.
/// `minutes == None` is unavailable, while `Some(&[])` is authoritative empty. Both may use
/// fallback without inventing prices. Timeframes at or below one minute have no cache prefix.
pub fn place_prefix(
    minutes: Option<&[ChartCandle]>,
    five: &[ChartCandle],
    ring: &[ChartCandle],
    window: (f64, f64),
    tf_ms: i64,
    epoch_ms: f64,
    out: &mut Vec<PathBar>,
) -> Option<f32> {
    let (start, end) = window;
    if tf_ms <= 60_000 || !start.is_finite() || !end.is_finite() || end <= start {
        return None;
    }
    let mut ranges = Vec::new();
    for row in minutes.unwrap_or_default() {
        if !row.t_open_ms.is_finite() {
            continue;
        }
        let left = row.t_open_ms.max(start);
        let right = (row.t_open_ms + 60_000.0).min(end);
        if left < right && valid_range(row.low, row.high) {
            ranges.push((left, right, row.low, row.high));
        }
    }
    ranges.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Each fallback keeps the parts of its rows no better layer covers, even if only one minute is
    // cached.
    for fallback in [five, ring] {
        let finer = ranges.clone();
        for row in fallback {
            if !row.t_open_ms.is_finite() || !valid_range(row.low, row.high) {
                continue;
            }
            let mut left = row.t_open_ms.max(start);
            let right = (row.t_open_ms + 300_000.0).min(end);
            for &(a, b, _, _) in &finer {
                if b <= left || a >= right {
                    continue;
                }
                if a > left {
                    ranges.push((left, a.min(right), row.low, row.high));
                }
                left = left.max(b);
            }
            if left < right {
                ranges.push((left, right, row.low, row.high));
            }
        }
        ranges.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
    let mut prev = None;
    for (left, right, low, high) in ranges {
        let mid = (low + high) * 0.5;
        out.push(PathBar {
            t_open_rel: (left - epoch_ms) as f32,
            duration_ms: (right - left) as f32,
            low,
            high,
            rising: prev.is_none_or(|p| mid >= p),
        });
        prev = Some(mid);
    }
    prev
}

/// Rejects malformed range data before it can flatten the chart's scale.
fn valid_range(low: f32, high: f32) -> bool {
    low.is_finite() && high.is_finite() && low > 0.0 && high >= low
}

#[cfg(test)]
mod tests;
