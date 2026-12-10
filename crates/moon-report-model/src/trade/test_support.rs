//! Synthetic closed-trade facts shared by model tests.

use super::{Reason, TradeFacts};

impl TradeFacts {
    /// A valued long trade used by the pure filter and statistics tests.
    pub(crate) fn sample(core: u64, sid: u64, coin: &str, close_ms: i64, profit: f64) -> Self {
        Self {
            core,
            rec: close_ms,
            sid,
            coin: coin.to_owned(),
            coin_key: moon_tape_model::coin_key::coin_match_key(coin),
            short: false,
            lev: 1.0,
            open_ms: Some(close_ms - 30_000),
            close_ms,
            hold_sec: Some(30),
            currency: Some("USDT"),
            profit_native: Some(profit),
            profit_usdt: Some(profit),
            profit_pct: Some(profit),
            volume_usdt: Some(100.0),
            volume_native: Some(100.0),
            reason: Reason::SellPrice,
            name: format!("#{sid}"),
            name_at_trade: None,
            sell_reason: None,
            channel_name: None,
            comment: None,
            entry: Vec::new(),
        }
    }
}
