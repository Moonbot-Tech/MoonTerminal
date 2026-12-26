//! What the cleaning of the market stores must leave: the prints of saved collections, and the
//! candles and the recorded prices that go with every tape.
//!
//! The stores do the sparing themselves, whoever asks them to delete (`store::trade::spare`,
//! `kline::kept`, `price::store` in `moon_market_record`); this is where the terminal tells them what is needed.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use anyhow::Context;

use crate::db::backtest_sets;
use crate::market::kline_cache::TapesHeld;
use crate::market::trade_replay::Coverage;
use crate::market::trade_replay::trade_cache::{KeepMap, TapeFile, join_stretches};
use crate::symbol::{coin_match_key, coin_of_market};

/// The stretches of every saved collection, run-up included, by exchange and market: the one
/// place where the cleaning learns of collections. An error stops the cleaning of what they could
/// hold; "none" is an empty map. Read off the sets' own file, on whichever store's worker asks.
pub(crate) fn saved_stretches() -> anyhow::Result<KeepMap> {
    backtest_sets::stretches()
}

/// [`saved_stretches`] of each collection by itself, by its id, for what it weighs: together they
/// are what the cleaning spares.
pub(crate) fn saved_collections() -> anyhow::Result<BTreeMap<i64, KeepMap>> {
    let mut out = BTreeMap::new();
    for set in backtest_sets::heads()? {
        if set.rule.is_some() {
            continue;
        }
        let mut held: HashMap<(String, String), Vec<(i64, i64)>> = HashMap::new();
        for stretch in backtest_sets::stretches_of(set.id, (i64::MIN, i64::MAX))? {
            let from_ms = stretch.from_ms.saturating_sub(backtest_sets::RUN_UP_MS);
            let market = (stretch.at.exchange, stretch.at.market);
            held.entry(market)
                .or_default()
                .push((from_ms, stretch.to_ms));
        }
        let held = held.into_iter();
        let held = held.map(|(market, spans)| (market, Coverage::from_spans(spans)));
        out.insert(set.id, held.collect());
    }
    if out.is_empty() {
        // A file that lost its tables reads as one without sets; the cleaning takes it for no answer.
        saved_stretches()?;
    }
    Ok(out)
}

/// The tapes of this terminal, for the prune of its candles and the ceiling of its prices.
pub const TAPES_HELD: TapesHeld = TapesHeld {
    stretches: || {
        tape_stretches(
            &crate::config::paths::trades_db_path_no_create(),
            saved_stretches()?,
        )
    },
    is_btc,
};

/// Every stretch with prints in the file, and every one a collection names, whose prints may still
/// be on their way.
///
/// The file is read past its own worker, which may be busy with it for a while at a start and would
/// keep the charts waiting for their candles.
fn tape_stretches(prints: &Path, saved: KeepMap) -> anyhow::Result<KeepMap> {
    let mut out = saved;
    // No file is no prints; one that cannot be looked at is not.
    if prints.try_exists().context("the prints cannot be found")? {
        let held = TapeFile::open(prints).and_then(|file| file.coverage());
        join_stretches(&mut out, held.context("the prints cannot be read")?);
    }
    Ok(out)
}

/// Whether a market may be BTC's, by its name alone. The catalog that would say which one a run
/// takes is not there yet, and it calls BTC what a name does not (Bybit's `BTCPERP`), so every coin
/// that starts like it counts: a few markets kept in vain. Hyperliquid numbers its spot pairs, and
/// `@142` is BTC's.
fn is_btc(market: &str) -> bool {
    coin_match_key(coin_of_market(market)).starts_with("BTC") || market == "@142"
}

#[cfg(test)]
mod tests;
