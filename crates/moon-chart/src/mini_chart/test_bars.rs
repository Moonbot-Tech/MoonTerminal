//! Bars for the mini chart's tests.

use moon_core::market::ChartCandle;

/// Five minutes, ms.
pub const M5_MS: i64 = 300_000;

/// 2024-01-01 00:00 UTC: a midnight, so bar 0 starts a run of any whole number of bars of a day.
const START_MS: i64 = 1_704_067_200_000;

/// Bar `i` of a 5-minute series, with a turnover of one.
pub fn bar(i: usize, open: f32, high: f32, low: f32, close: f32) -> ChartCandle {
    ChartCandle {
        t_open_ms: (START_MS + i as i64 * M5_MS) as f64,
        open,
        high,
        low,
        close,
        volume: 1.0,
        quote_volume: 1.0,
    }
}
