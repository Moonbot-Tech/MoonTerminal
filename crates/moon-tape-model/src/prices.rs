//! Recorded market-list price and funding samples.

/// Funding as the list carried it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FundingRate {
    /// The rate, as the core sends it (`0.0001` = 0.01 %).
    pub rate: f64,
    /// The next charge, the core's wire time as Unix milliseconds.
    pub next_ms: i64,
}

/// The market's prices from `t_ms` until the next sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PriceSample {
    pub t_ms: i64,
    pub bid: f64,
    pub ask: f64,
    pub mark: f64,
    /// `None` until a list carried funding for the market.
    pub funding: Option<FundingRate>,
}

/// One unbroken stretch: the samples in it hold from `from_ms` through `to_ms`, and nothing is
/// known of the market just outside it.
#[derive(Clone, Debug, PartialEq)]
pub struct PriceSpan {
    pub from_ms: i64,
    pub to_ms: i64,
    pub samples: Vec<PriceSample>,
}
