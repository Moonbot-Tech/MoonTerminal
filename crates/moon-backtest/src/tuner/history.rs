//! The market before a deal's tape, out of the terminal's kline cache.

use moon_market_record::candles::{BasePart, ChartCandle, merge_bases, orient_range_rows};
use moon_market_record::kline::cache::{KlineCache, RING_5M_KIND};
use moon_market_record::kline::fill::holes_in;
use moon_tape_model::coverage::Coverage;
use moon_tape_model::ticks::deltas::{CANDLE_MS, LOOKBACK_MS, MINUTE_MS};

use super::Missing;
use super::input::FULL_HISTORY;
use crate::request::{UnixUs, closed_candles};

/// How much of a market's candles is read at once: the cache has one worker, and a chart that asks
/// meanwhile gives up after a quarter of a second.
const PIECE_MS: i64 = 2 * 86_400_000;

/// The candles a run is told of.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct History {
    /// The coin's five-minute candles, ascending: what the terminal holds of the 25 hours before
    /// the tape. A candle that closes inside the tape is not given to the run.
    pub coin: Vec<ChartCandle>,
    /// BTC's on the same exchange; `None` when its market is not known, or is the deal's own.
    pub btc: Option<Btc>,
}

/// BTC's candles.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Btc {
    /// Five-minute ones, through the end of the tape.
    pub fives: Vec<ChartCandle>,
    /// One-minute ones, from the start of the run's market to the end of the tape.
    pub minutes: Vec<ChartCandle>,
}

/// The five-minute boundary at or before a tape: where a run's market starts.
pub(super) fn boundary_ms(tape_from_ms: i64) -> i64 {
    tape_from_ms.div_euclid(CANDLE_MS) * CANDLE_MS
}

/// Whether every price of a row is one.
fn is_candle(row: &ChartCandle) -> bool {
    let price = |value: f32| value.is_finite() && value > 0.0;
    [row.open, row.high, row.low, row.close]
        .into_iter()
        .all(price)
        && row.high >= row.low
        && row.volume.is_finite()
        && row.quote_volume.is_finite()
}

/// A market's five-minute candles between two moments, with the minutes they were read beside: the
/// core's own ring first, whose rows have no open and close; the exchange's minutes over it; the
/// exchange's own five-minute candles over both.
fn fives(
    cache: &KlineCache,
    exchange_key: &str,
    market: &str,
    (from_ms, to_ms): (i64, i64),
) -> Result<(Vec<ChartCandle>, Vec<ChartCandle>), Missing> {
    let read = |kind_min| {
        let rows = cache.read_range(exchange_key, market, kind_min, from_ms, to_ms);
        let mut rows = rows.ok_or(Missing::Candles)?;
        // One broken row and the library refuses the whole run.
        rows.retain(is_candle);
        Ok(rows)
    };
    let mut ring = read(RING_5M_KIND)?;
    orient_range_rows(&mut ring);
    let minutes = read(1)?;
    let own = read(5)?;
    let parts = [(&ring, CANDLE_MS), (&minutes, MINUTE_MS), (&own, CANDLE_MS)];
    let mut out = Vec::new();
    merge_bases(
        CANDLE_MS,
        &parts.map(|(rows, tf_ms)| BasePart { rows, tf_ms }),
        &mut out,
    );
    Ok((out, minutes))
}

/// The same over a stretch of any length, [`PIECE_MS`] at a time.
fn long_fives(
    cache: &KlineCache,
    exchange_key: &str,
    market: &str,
    (from_ms, to_ms): (i64, i64),
) -> Option<Vec<ChartCandle>> {
    let mut out = Vec::new();
    let mut from = from_ms;
    while from <= to_ms {
        let to = (from.div_euclid(PIECE_MS) * PIECE_MS + PIECE_MS - 1).min(to_ms);
        out.extend(fives(cache, exchange_key, market, (from, to)).ok()?.0);
        from = to + 1;
    }
    Some(out)
}

/// A market's five-minute candles before a moment, as a run over a tape from there is given them; none
/// where there is no store or it does not answer. Blocks on the cache's worker.
pub fn candles_before(
    cache: Option<&KlineCache>,
    exchange_key: &str,
    market: &str,
    from_ms: i64,
) -> Vec<ChartCandle> {
    let read = |cache| History::read(cache, exchange_key, market, None, (from_ms, from_ms));
    let read = cache.and_then(|cache| read(cache).ok());
    read.map(|history| history.coin).unwrap_or_default()
}

/// The candles a run over each of a market's tapes would go without: none where there are as many
/// closed ones before the tape as fill the longest window a strategy reads, by the very rows
/// [`History::read`] gives a run. Look-backs that overlap are read once. Blocks on the cache's
/// worker.
///
/// Args:
///     tapes: The first and the last moment of each, Unix ms.
///     along: Whether the tape itself is to be told by candles too, as it is by BTC's: every five
///         minutes of it but the ones still going.
///
/// Returns:
///     The stretches without a candle for each, in their order: half-open, Unix ms, on five-minute
///     boundaries, and of the look-back no further than that window; `None` for one whose candles
///     could not be read.
pub fn lacking_candles(
    cache: &KlineCache,
    exchange_key: &str,
    market: &str,
    tapes: &[(i64, i64)],
    along: bool,
) -> Vec<Option<Vec<(i64, i64)>>> {
    // What is asked of a tape: where its look-back begins, where its market does, and to where.
    let asked = |&(from_ms, to_ms): &(i64, i64)| {
        let boundary = boundary_ms(from_ms);
        let until = if along { boundary_ms(to_ms) } else { boundary };
        (boundary - LOOKBACK_MS, boundary, until)
    };
    let spans = Coverage::from_spans(tapes.iter().map(|tape| {
        let (from, _, until) = asked(tape);
        (from, until)
    }));
    let read: Vec<_> = (spans.spans().iter())
        .map(|&span| (span, long_fives(cache, exchange_key, market, span)))
        .collect();
    let lacking = |tape: &(i64, i64)| {
        let (from, boundary, until) = asked(tape);
        let (_, rows) = (read.iter()).find(|(span, _)| span.0 <= from && until <= span.1)?;
        let rows = rows.as_ref()?;
        let at = |ms: i64| rows.partition_point(|row| (row.t_open_ms as i64) < ms);
        let before = closed_candles(&rows[at(from)..], UnixUs::from_ms(boundary)).len();
        let told = (at(until) - at(boundary)) as i64;
        if before >= FULL_HISTORY && told >= (until - boundary) / CANDLE_MS {
            return Some(Vec::new());
        }
        let from = boundary - FULL_HISTORY as i64 * CANDLE_MS;
        let there: Vec<_> = (rows[at(from)..at(until)].iter())
            .map(|row| (*row, 0.0))
            .collect();
        Some(holes_in(&there, CANDLE_MS, from, until))
    };
    tapes.iter().map(lacking).collect()
}

impl History {
    /// Read off the cache what the runs over `tape` need. Blocks on the cache's worker.
    ///
    /// Args:
    ///     cache: The terminal's kline cache.
    ///     exchange_key: The cache's key of the deal's exchange.
    ///     market: The deal's market, as the core spells it.
    ///     btc_market: BTC's on the same exchange, when known.
    ///     tape: The first and the last moment of the run's tape, Unix ms ([`super::input::tape_of`]).
    ///
    /// Returns:
    ///     [`Missing::Candles`] when the cache cannot be read, which is not "no candles": a run made
    ///     of half of them would answer otherwise than the next. A busy cache is waited for.
    pub fn read(
        cache: &KlineCache,
        exchange_key: &str,
        market: &str,
        btc_market: Option<&str>,
        (from_ms, to_ms): (i64, i64),
    ) -> Result<Self, Missing> {
        let fives = |market: &str, to_ms| {
            let from_ms = boundary_ms(from_ms) - LOOKBACK_MS;
            fives(cache, exchange_key, market, (from_ms, to_ms))
        };
        let btc = match btc_market.filter(|&btc| btc != market) {
            Some(btc) => {
                let (fives, mut minutes) = fives(btc, to_ms)?;
                minutes.retain(|row| row.t_open_ms >= boundary_ms(from_ms) as f64);
                Some(Btc { fives, minutes })
            }
            None => None,
        };
        Ok(Self {
            coin: fives(market, from_ms)?.0,
            btc,
        })
    }
}

#[cfg(test)]
mod tests;
