//! Read the cached bars used to model a deal's deltas and exit history.

use std::sync::Arc;

use super::Deal;
use crate::feed::types::Tick;
use crate::market::kline_cache::KlineCache;
use crate::market::trade_replay::Coverage;

pub use moon_tape_model::ticks::deltas::*;

/// How far before a window BTC's history is read: the hour average is re-seeded off the last
/// hour's candles at every close (see `btc`), and the five-minute range looks back five minutes,
/// so an hour and a candle is what any moment needs; four hours leave room for a window that
/// opens on a hole in the history.
const BTC_LOOKBACK_MS: i64 = 4 * 60 * MINUTE_MS;

/// A market's history bars over `[from_ms, to_ms]` off the kline cache: the one-minute bars, and
/// the five-minute ones wherever no minute bar lies. A read the cache did not answer in time is
/// an empty history, and the fields it would have fed stay on the snapshot.
///
/// Args:
///     cache: The terminal's kline cache.
///     exchange_key: The cache's exchange key of the deal's core (`"{code}:{dex:08x}"`).
///     market: The market as the core spells it.
///     from_ms: The earliest moment wanted.
///     to_ms: The latest.
pub fn read_bars(
    cache: &KlineCache,
    exchange_key: &str,
    market: &str,
    from_ms: i64,
    to_ms: i64,
) -> Vec<Bar> {
    let (minutes, fives) = read_both(cache, exchange_key, market, from_ms, to_ms);
    minute_first(minutes, fives)
}

/// One kind of a market's bars over `[from_ms, to_ms]` off the kline cache, ascending as the
/// cache gives them.
fn read_kind(
    cache: &KlineCache,
    exchange_key: &str,
    market: &str,
    kind_min: u32,
    from_ms: i64,
    to_ms: i64,
) -> Vec<Bar> {
    let span_ms = i64::from(kind_min) * MINUTE_MS;
    cache
        .read_range(exchange_key, market, kind_min, from_ms, to_ms)
        .unwrap_or_default()
        .into_iter()
        .filter(|c| c.t_open_ms.is_finite())
        .map(|c| {
            let from_ms = c.t_open_ms as i64;
            Bar {
                from_ms,
                to_ms: from_ms + span_ms,
                open: f64::from(c.open),
                high: f64::from(c.high),
                low: f64::from(c.low),
                close: f64::from(c.close),
            }
        })
        .collect()
}

/// The one-minute and the five-minute bars of a market over `[from_ms, to_ms]`.
fn read_both(
    cache: &KlineCache,
    exchange_key: &str,
    market: &str,
    from_ms: i64,
    to_ms: i64,
) -> (Vec<Bar>, Vec<Bar>) {
    (
        read_kind(cache, exchange_key, market, 1, from_ms, to_ms),
        read_kind(cache, exchange_key, market, 5, from_ms, to_ms),
    )
}

/// The track of one deal, from its tape and the kline cache, and the bars it was read off — the
/// one call the tuner's table and the `real_data` bench both make, so what the bench measures is
/// what the table replays.
///
/// Args:
///     cache: The terminal's kline cache.
///     exchange_key: The cache's exchange key of the deal's core.
///     market: The deal's market as the core spells it.
///     btc_market: BTC's market on the same exchange, when the catalog names one; `None` leaves
///         the BTC fields on the snapshot.
///     deal: The trade, for its snapshot and the moment it was stamped.
///     ticks: The tape, ascending.
///     covered: The tape's coverage.
pub fn track_for(
    cache: &KlineCache,
    exchange_key: &str,
    market: &str,
    btc_market: Option<&str>,
    deal: &Deal,
    ticks: &[Tick],
    covered: &Coverage,
) -> History {
    let Some((from, to)) = covered.hull() else {
        return History::default();
    };
    let eval = eval_span(deal);
    let (minutes, fives) = read_both(
        cache,
        exchange_key,
        market,
        from - LOOKBACK_MS - CANDLE_MS,
        to,
    );
    let kept: Vec<Bar> = all_bars(&minutes, &fives)
        .into_iter()
        .filter(|b| b.to_ms > eval.0 - PRICE_HISTORY_MS)
        .collect();
    let coin_bars = minute_first(minutes, fives);
    let bars = (!kept.is_empty()).then(|| Arc::from(kept));
    // Only a track anchored on the report is the core's number (see the module doc): a trade
    // without a stamp the tape reaches keeps the snapshot.
    let Some(at) = snapshot_ms(deal) else {
        return History { track: None, bars };
    };
    // A deal on BTC's own market reads BTC off its own bars.
    let btc_bars = match btc_market {
        Some(btc) if btc == market => coin_bars
            .iter()
            .filter(|b| b.to_ms > eval.0 - BTC_LOOKBACK_MS)
            .copied()
            .collect(),
        Some(btc) => read_bars(cache, exchange_key, btc, eval.0 - BTC_LOOKBACK_MS, eval.1),
        None => Vec::new(),
    };
    let track = DeltaTrack::build(TrackInputs {
        coin_bars: &coin_bars,
        ticks,
        covered: covered.spans(),
        btc_bars: &btc_bars,
        eval,
        anchor: Some((at, &deal.deltas)),
    })
    .map(|track| track.with_seen_rise(ticks, deal.buy_ms))
    .map(Arc::new);
    History { track, bars }
}
