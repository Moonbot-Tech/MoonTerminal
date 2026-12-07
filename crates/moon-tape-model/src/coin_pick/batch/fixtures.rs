//! Shared input rows and expectations for in-memory and database batch regressions.

use super::{CoinPick, CoinTrade, PickSettings};

/// Settings with a blacklist search and a thirty-percent fresh share.
pub fn settings() -> PickSettings {
    PickSettings {
        min_trades: 5,
        holdout_pct: 30,
        black: true,
        white: false,
    }
}

/// One hundred trades of one strategy: `XALPHA` loses in the fitted part, `XBETA` wins.
pub fn strategy_trades(fresh_alpha: f64, offset: i64) -> Vec<CoinTrade> {
    (0..100)
        .map(|i| CoinTrade {
            token: if i % 2 == 0 { "XALPHA" } else { "XBETA" }.into(),
            close: offset + i,
            profit: if i % 2 != 0 {
                2.0
            } else if i < 70 {
                -10.0
            } else {
                fresh_alpha
            },
        })
        .collect()
}

/// A fingerprint of everything the card and the column read from a pick.
pub fn shape(p: &CoinPick) -> String {
    format!("{p:?}")
}
