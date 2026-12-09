//! Inputs shared with the healthy Analytics replica regression.

/// One hour into the UTC day used by the fixture.
pub const DAY: i64 = 1_780_000_000 / 86_400 * 86_400 + 3_600;

/// Four same-day trades with two wins and a cumulative drawdown of four.
pub const TRADES: [(i64, f64, &str); 4] = [
    (DAY, 10.0, "BTCUSDT"),
    (DAY + 60, -4.0, "BTCUSDT"),
    (DAY + 120, 6.0, "ETHUSDT"),
    (DAY + 180, -2.0, "ETHUSDT"),
];
