//! A finished backtest as the rows the report searches read.
//!
//! The deals never reach the report itself: a sample lives as long as the search over it.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{Value, json};

use super::filter::Reason;
use super::trade::{Loaded, Trade};

/// The closed deals of one strategy in one variant of a backtest.
#[derive(Clone, Debug)]
pub struct RunSample {
    pub core: u64,
    pub strategy_id: u64,
    pub strategy_name: String,
    /// What the results are in; `None` where the core has not told.
    pub currency: Option<String>,
    /// What [`RunDeal::entry`] holds, by the report's column names.
    pub fields: &'static [&'static str],
    /// In any order.
    pub deals: Vec<RunDeal>,
    /// The tapes they are of, and how many the run was to go over: one that was stopped, or was
    /// refused some, has fewer.
    pub tapes: usize,
    pub of_tapes: usize,
}

/// One closed deal of a backtest.
#[derive(Clone, Debug)]
pub struct RunDeal {
    pub coin: String,
    /// The entry's fill, Unix ms.
    pub entry_ms: i64,
    pub close_ms: i64,
    /// The result after fees.
    pub profit: f64,
    /// The market at the entry, in the order of [`RunSample::fields`]; `None` where the library
    /// could not tell it.
    pub entry: Option<Vec<f32>>,
    /// How much of the tape there was before the entry, ms.
    pub lead_ms: i64,
}

/// The figures counted from the tape alone, and how much of it before an entry each needs, ms.
const FROM_TAPE: [(&str, i64); 7] = [
    ("d15m", 15 * 60_000),
    ("d5m", 5 * 60_000),
    ("d1m", 60_000),
    ("da1m", 60_000),
    ("vd1m", 60_000),
    ("bvsvratio", 60_000),
    ("d5s", 5_000),
];

/// The figures a run is not always given, which are zero then.
const MAY_BE_UNTOLD: [&str; 7] = [
    "btc1hdelta",
    "btc24hdelta",
    "btc5mdelta",
    "dbtc1m",
    "exchange1hdelta",
    "exchange24hdelta",
    "dmark",
];

impl RunSample {
    /// How many deals have zero for a figure that is zero where the run was not given it.
    fn untold(&self, field: &str) -> usize {
        if !MAY_BE_UNTOLD.contains(&field) {
            return 0;
        }
        let Some(at) = self.fields.iter().position(|name| *name == field) else {
            return 0;
        };
        (self.deals.iter())
            .filter(|deal| {
                deal.entry
                    .as_ref()
                    .is_some_and(|entry| entry.get(at) == Some(&0.0))
            })
            .count()
    }

    /// Whether the run tells a figure of any deal at all.
    pub(super) fn tells(&self, field: &str) -> bool {
        self.fields.contains(&field) && self.untold(field) < self.deals.len()
    }

    /// The searched figures that are zero in some deals and may be unknown there, by how many.
    pub(super) fn may_be_unknown<'a>(&self, fields: impl Iterator<Item = &'a str>) -> Value {
        fields
            .map(|field| (field, self.untold(field)))
            .filter(|(_, deals)| *deals > 0)
            .map(|(field, deals)| json!({"field":field,"deals":deals}))
            .collect()
    }

    /// The deals as report rows, oldest close first.
    ///
    /// Args:
    ///     entry: The report columns every row is to carry; one the run does not tell is empty.
    pub(super) fn loaded(&self, entry: &[&'static str]) -> Loaded {
        let places: Vec<Option<usize>> = entry
            .iter()
            .map(|name| self.fields.iter().position(|field| field == name))
            .collect();
        let name: Arc<str> = Arc::from(self.strategy_name.as_str());
        let mut trades: Vec<Trade> = (self.deals.iter())
            .map(|deal| {
                let cell = |place: &Option<usize>| {
                    let value = deal.entry.as_ref()?.get((*place)?)?;
                    Some(f64::from(*value))
                };
                Trade {
                    core: self.core,
                    rec: 0,
                    sid: self.strategy_id,
                    coin: Arc::from(deal.coin.as_str()),
                    coin_key: Arc::from(crate::symbol::coin_match_key(&deal.coin).as_str()),
                    short: false,
                    lev: 0.0,
                    open_ms: Some(deal.entry_ms),
                    open_precision_ms: Some(1),
                    close_ms: deal.close_ms,
                    close_precision_ms: 1,
                    hold_sec: Some((deal.close_ms - deal.entry_ms) / 1000),
                    currency: None,
                    market: None,
                    profit_native: Some(deal.profit),
                    profit_usdt: Some(deal.profit),
                    profit_pct: None,
                    volume_usdt: None,
                    volume_native: None,
                    reason: Reason::Other,
                    name: name.clone(),
                    name_at_trade: None,
                    buy_price: None,
                    sell_price: None,
                    record_id: None,
                    source: Vec::new(),
                    sell_reason: None,
                    channel_name: None,
                    comment: None,
                    entry: places.iter().map(cell).collect(),
                }
            })
            .collect();
        trades.sort_by_key(|trade| trade.close_ms);
        let bounds = trades.first().zip(trades.last());
        Loaded {
            from_ms: bounds.map_or(0, |(first, _)| first.close_ms),
            to_ms: bounds.map_or(0, |(_, last)| last.close_ms + 1),
            trades,
            cores_without_clock_offset: BTreeSet::new(),
        }
    }

    /// Whether every deal carries the market at its entry.
    pub(super) fn has_entries(&self) -> bool {
        self.deals.iter().all(|deal| deal.entry.is_some())
    }

    /// The figures that some of the deals had too little tape for, by how many deals.
    pub(super) fn short_of_tape(&self) -> Value {
        FROM_TAPE
            .iter()
            .filter_map(|&(field, needs)| {
                let short = self.deals.iter().filter(|deal| deal.lead_ms < needs);
                let short = short.count();
                (short > 0).then(|| json!({"field":field,"deals":short}))
            })
            .collect()
    }

    /// What the answer of a search over it says of the sample.
    pub(super) fn told(&self) -> Value {
        json!({
            "source": "a finished backtest, not the report",
            "core": self.core.to_string(),
            "strategy_id": self.strategy_id.to_string(),
            "strategy_name": self.strategy_name,
            "closed_deals": self.deals.len(),
            "tapes_calculated": self.tapes,
            "of_tapes": self.of_tapes,
            "profit_in": self.currency.as_deref().unwrap_or("the core's quote currency"),
            "reading": "Every profit here, those named profit_usdt among them, is in profit_in. Positions a tape ended before are left out.",
        })
    }
}

#[cfg(test)]
mod tests;
