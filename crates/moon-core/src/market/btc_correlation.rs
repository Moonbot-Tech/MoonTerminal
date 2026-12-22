//! How closely a market followed Bitcoin over the last 24 hours.
//!
//! Pearson's correlation of the moves the two markets made between the same moments, read from the core's
//! own 5-minute rings, which the Screener's `24h Move` column is read from too ([`super::day_move`]).
//! A row of that ring states a high and a low only, so the price of a bar is the middle of its range,
//! for both markets: a close on one side and a middle on the other are prices of different moments and
//! would read as a weaker link than there is.
//!
//! The rings share no grid either: a market's bar runs from its own first trade after the last one,
//! so by the end of a day the bars of two markets may lie minutes apart. Paired by the grid they are
//! filed under, two coins that move as one would read as half linked. So each move of the coin stands
//! beside Bitcoin's between the same two moments, its price taken between its bars where they do not
//! meet the coin's.
//!
//! It asks no core and no exchange for anything.

use std::collections::BTreeMap;

use super::MarketDataSource;
use super::kline_cache::KIND_5M_MS;
use super::listing::identity_key;
use crate::session::CoreId;

/// The coin the others are measured against, as a catalog is asked for it.
const BTC: &str = "BTC";
const DAY_MS: i64 = 86_400_000;
/// The fewest moves the two must have in common: four hours of a day's twenty-four.
const LEAST_MOVES: usize = 48;

/// What a market's link to Bitcoin is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum BtcCorrelation {
    /// The market is Bitcoin's own: it has nothing to be compared with.
    Itself,
    /// The exchange lists no Bitcoin, or too few five minutes are known of either, or one of them
    /// has not moved at all.
    #[default]
    Unknown,
    /// Percent, from −100 (always the other way) to 100 (always together).
    Percent(f64),
}

impl MarketDataSource {
    /// How `market` followed the Bitcoin of its own exchange over the 24 hours before `now_ms`.
    ///
    /// Walks the names of the catalog and two rings of 500 rows: for a coin that was chosen or a bar
    /// that closed, never for a frame.
    pub fn btc_correlation(&self, core: CoreId, market: &str, now_ms: i64) -> BtcCorrelation {
        // Against what the core trades in, or, where it has not said, what this market is traded in.
        let Some(btc) = self.resolve_market(core, market, BTC) else {
            return BtcCorrelation::Unknown;
        };
        // By identity and not by name: a dated contract and another quote are Bitcoin too.
        let labels = self.market_labels(core, &[market, &btc]);
        if identity_key(&labels[0].identity()) == identity_key(&labels[1].identity()) {
            return BtcCorrelation::Itself;
        }
        let coin = self.day_prices(core, market, now_ms);
        let btc = self.day_prices(core, &btc, now_ms);
        correlation(&coin, &btc).map_or(BtcCorrelation::Unknown, |r| {
            BtcCorrelation::Percent(r * 100.0)
        })
    }

    /// The prices of a market's closed bars of the last 24 hours, by the time they closed.
    fn day_prices(&self, core: CoreId, market: &str, now_ms: i64) -> BTreeMap<i64, f64> {
        let mut prices = BTreeMap::new();
        let ring = self
            .live_readers(core, market)
            .and_then(|readers| readers.candles_5m);
        if let Some(ring) = ring {
            ring.with_last(ring.capacity(), |view| {
                view.for_each(|bar| {
                    let closed_ms = bar.time().unix_millis();
                    let (high, low) = (f64::from(bar.high()), f64::from(bar.low()));
                    // A bar of an unusable time is stamped zero and falls out here with the old ones.
                    if closed_ms >= now_ms - DAY_MS && low > 0.0 && high >= low && high.is_finite()
                    {
                        prices.insert(closed_ms, (high + low) / 2.0);
                    }
                });
            });
        }
        prices
    }
}

/// Whether two bars closed at these moments, the earlier first, follow each other: a bar closes with
/// the first trade after its five minutes, so the next one is late by less than another bar.
fn adjacent(earlier_ms: i64, later_ms: i64) -> bool {
    later_ms - earlier_ms < 2 * KIND_5M_MS
}

/// The logarithm of a price at `at_ms`, on the line between the bars before and after it; `None` past
/// either end and in a gap.
fn price_at(prices: &BTreeMap<i64, f64>, at_ms: i64) -> Option<f64> {
    let (&before_ms, before) = prices.range(..=at_ms).next_back()?;
    if before_ms == at_ms {
        return Some(before.ln());
    }
    let (&after_ms, after) = prices.range(at_ms..).next()?;
    let share = (at_ms - before_ms) as f64 / (after_ms - before_ms) as f64;
    adjacent(before_ms, after_ms).then(|| before.ln() * (1.0 - share) + after.ln() * share)
}

/// Pearson's correlation of the moves two markets made between the same moments, from −1 to 1.
///
/// A move is counted from one bar of the coin to the next, where Bitcoin's price is known at both
/// ends. A longer one, over a gap, is not: one hour in which nothing was received would weigh as much
/// as the rest of the day.
///
/// Returns:
///     `None` with fewer than [`LEAST_MOVES`] in common, and for a market whose price stood still.
fn correlation(coin: &BTreeMap<i64, f64>, btc: &BTreeMap<i64, f64>) -> Option<f64> {
    let moves: Vec<(f64, f64)> = coin
        .iter()
        .zip(coin.iter().skip(1))
        .filter(|((from_ms, _), (to_ms, _))| adjacent(**from_ms, **to_ms))
        .filter_map(|((from_ms, from), (to_ms, to))| {
            let btc = price_at(btc, *to_ms)? - price_at(btc, *from_ms)?;
            Some(((to / from).ln(), btc))
        })
        .collect();
    if moves.len() < LEAST_MOVES {
        return None;
    }
    let count = moves.len() as f64;
    let mean = |of: fn(&(f64, f64)) -> f64| moves.iter().map(of).sum::<f64>() / count;
    let (coin_mean, btc_mean) = (mean(|m| m.0), mean(|m| m.1));
    let (mut both, mut coin_own, mut btc_own) = (0.0, 0.0, 0.0);
    for (coin, btc) in &moves {
        let (coin, btc) = (coin - coin_mean, btc - btc_mean);
        both += coin * btc;
        coin_own += coin * coin;
        btc_own += btc * btc;
    }
    let spread = (coin_own * btc_own).sqrt();
    (spread > 0.0).then(|| (both / spread).clamp(-1.0, 1.0))
}

#[cfg(test)]
mod tests;
