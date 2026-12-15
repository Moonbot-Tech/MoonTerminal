//! Closed-trade fill reconstruction, display profit and average-price fallback.

use moon_core::util::fmt::round_to;

/// One exit in absolute chart time, weighted by its own executed quantity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExitFill {
    pub t_ms: i64,
    pub price: f64,
    pub qty: f64,
}

/// A trade's chronological range in the shared exit arena.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FillSpan {
    pub start: u32,
    pub len: u32,
    /// Only an appended residual inherits the report clock's precision.
    pub last_from_report: bool,
}

impl FillSpan {
    /// No recorded exits. The report supplies the single exit point.
    pub const NONE: Self = Self {
        start: 0,
        len: 0,
        last_from_report: false,
    };

    /// Borrow the chronological executions from the arena that owns this span.
    pub fn slice<'a>(&self, arena: &'a [ExitFill]) -> &'a [ExitFill] {
        let start = self.start as usize;
        &arena[start..start + self.len as usize]
    }
}

/// Opacity multiplier for an unobserved exit outside its closing candle.
pub const FADED_ALPHA: f32 = 0.4;

/// Append one trade's recorded exits in time order, capped at the report quantity.
/// The report fixes the last price even when the terminal observed the whole quantity.
/// With no observations the arena stays unchanged so the caller can use the report alone.
pub fn complete_fills(
    recorded: &[ExitFill],
    avg: f64,
    total_qty: f64,
    close_ms: i64,
    out: &mut Vec<ExitFill>,
) {
    if recorded.is_empty() || total_qty <= 0.0 {
        return;
    }
    let start = out.len();
    out.extend_from_slice(recorded);
    out[start..].sort_by_key(|fill| fill.t_ms);
    let mut remaining = total_qty;
    let mut value = 0.0;
    let mut last_ms = close_ms;
    for (i, fill) in out[start..].iter().enumerate() {
        // Keep the execution time when the difference is only rounding dust or overshoot.
        if remaining - fill.qty < total_qty * 1e-4 {
            last_ms = fill.t_ms;
            out.truncate(start + i);
            break;
        }
        remaining -= fill.qty;
        value += fill.price * fill.qty;
    }
    if remaining <= 0.0 {
        out.truncate(start);
        return;
    }
    out.push(ExitFill {
        t_ms: last_ms,
        price: (avg * total_qty - value) / remaining,
        qty: remaining,
    });
}

/// Split fees by quantity and round like `signed_amount`. The last fill absorbs the
/// rounding difference so the displayed pieces add up to the displayed report profit.
pub fn piece_pnl(
    entry: f64,
    is_short: bool,
    fills: &[ExitFill],
    total_profit: f64,
    decimals: u32,
) -> Vec<f64> {
    let Some((_, earlier)) = fills.split_last() else {
        return Vec::new();
    };
    let gross = |fill: &ExitFill| {
        let delta = fill.price - entry;
        (if is_short { -delta } else { delta }) * fill.qty
    };
    let qty = fills.iter().map(|fill| fill.qty).sum::<f64>();
    let fees = fills.iter().map(gross).sum::<f64>() - total_profit;
    let round = |value| round_to(value, decimals as usize).unwrap_or(0.0);
    let mut pieces = Vec::with_capacity(fills.len());
    for fill in earlier {
        pieces.push(round(gross(fill) - fees * (fill.qty / qty)));
    }
    pieces.push(round(round(total_profit) - pieces.iter().sum::<f64>()));
    pieces
}

/// Only a known closing minute can rule out a trade at the report average.
pub fn avg_outside_minute(avg: f64, minute: Option<(f64, f64)>) -> bool {
    minute.is_some_and(|(low, high)| avg < low || avg > high)
}

#[cfg(test)]
mod tests;
