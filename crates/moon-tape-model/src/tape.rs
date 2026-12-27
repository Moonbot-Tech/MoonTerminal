//! Trade prints used by the tape model and chart.

/// Side of a trade.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Buy,
    Sell,
}

/// One trade tick represented as a semantic chart point.
#[derive(Debug, Clone, Copy)]
pub struct Tick {
    /// Unix time in milliseconds from the core's `row.unix_millis()`.
    pub time_ms: f64,
    pub price: f32,
    /// Absolute trade quantity in the base currency.
    pub qty: f32,
    pub side: Side,
}

/// Prints in an inclusive range of whole milliseconds, from a time-sorted tape.
/// A fractional print in the last millisecond belongs to that range.
pub fn ticks_inside(ticks: &[Tick], (from_ms, to_ms): (i64, i64)) -> &[Tick] {
    let from = ticks.partition_point(|tick| (tick.time_ms as i64) < from_ms);
    let to = ticks.partition_point(|tick| (tick.time_ms as i64) <= to_ms);
    ticks.get(from..to).unwrap_or_default()
}
