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
