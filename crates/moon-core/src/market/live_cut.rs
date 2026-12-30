//! A stretch marked on an open live chart: which of its trades the terminal has, and their way into
//! the tape store, off which a file is saved and a saved set is played.
//!
//! The chart draws its trades from a core's ring in memory, and the store holds the ones that were
//! recorded, downloaded or inserted before. A stretch is taken from both. What the ring gives is
//! what a trade's close files ([`MarketDataSource::capture_core_span`]), with one thing more asked
//! of it: a close copies the last minutes of a feed that is running, while a stretch marked by hand
//! may lie over a time the terminal was not connected. The ring says nothing of that, the candles
//! do, so a break in the trades the candles were traded through is a hole ([`unbroken`]) and never
//! counts as held.
//!
//! Everything here blocks: off the UI thread only.

use std::time::Instant;

use super::kline_cache::KlineCache;
use super::mini_bars::QUIET_MS;
use super::source::{ARCHIVE_WAIT, CoreReplayTicks, ReplayAddress};
use super::trade_replay::trade_cache::{CleaningHold, StoredSpan, TradeCache};
use super::trade_replay::{Coverage, TileSource};
use crate::db::backtest_sets::RUN_UP_MS;
use crate::feed::{Side, Tick};

pub use moon_market_record::store::trade::AddError;

#[cfg(test)]
mod tests;

/// Moonbot's player refuses a file with fewer trades: "Nothing to play!".
pub const LEAST_PRINTS: usize = 10;

const MINUTE_MS: i64 = 60_000;

/// How near a trade may stand to a candle's edge and still be the one the candle counted: the
/// exchange draws its candles by its own stamps.
const EDGE_MS: i64 = 1_000;

/// An unbroken part of a marked stretch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    pub from_ms: i64,
    pub to_ms: i64,
    pub prints: usize,
}

/// What the terminal has of a marked stretch.
#[derive(Clone, Debug)]
pub struct LiveCut {
    /// The exchange, as the stores key it.
    pub exchange: String,
    pub market: String,
    /// The parts of it that are held and were traded in, ascending; none where there are only
    /// candles.
    pub pieces: Vec<Piece>,
    /// What memory holds of it and of the run-up before it: it goes into the store when the cut is
    /// used, and is kept until then, for the ring moves on.
    ring: Vec<Tick>,
    ring_held: Coverage,
}

impl LiveCut {
    /// Look at what is held of a stretch.
    ///
    /// Args:
    ///     address: The chart's core, by its exchange.
    ///     market: The market, as the exchange spells it.
    ///     span: The stretch, both ends included, Unix ms, as the chart drew it.
    ///     trades: The tape store.
    ///
    /// Returns:
    ///     `None` when the store does not answer.
    pub fn take(
        address: &ReplayAddress,
        market: &str,
        span: (i64, i64),
        trades: &TradeCache,
    ) -> Option<Self> {
        let exchange = &address.exchange_key;
        let stored = trades.read_waiting(exchange, market, span.0, span.1)?;
        // A set is run up to as much before its stretch, and its protection reaches as far.
        let reach = (span.0.saturating_sub(RUN_UP_MS), span.1);
        let traded = (address.cache.as_ref())
            .map(|cache| traded_times(cache, exchange, market, reach))
            .unwrap_or_default();
        let ring = in_memory(address, market, reach);
        Some(Self::of(exchange, market, span, ring, &stored, &traded))
    }

    fn of(
        exchange: &str,
        market: &str,
        span: (i64, i64),
        ring: Option<(Vec<Tick>, (i64, i64))>,
        stored: &[StoredSpan],
        traded: &[(i64, i64)],
    ) -> Self {
        let (ring, ring_held) = ring.map_or_else(
            || (Vec::new(), Coverage::none()),
            |(ticks, covered)| {
                let held = unbroken(&ticks, covered, traded);
                (ticks, held)
            },
        );
        let whole = Coverage::one(span);
        let in_store = Coverage::from_spans(stored.iter().map(|span| (span.from_ms, span.to_ms)));
        let mut held = in_store.clip(&whole);
        for &part in ring_held.clip(&whole).spans() {
            held.add(part);
        }
        // Where both have it the store's prints are the ones that are used.
        let from_ring = ring_held.minus(&in_store);
        let prints_in = |piece: (i64, i64)| {
            let of_store = stored.iter().flat_map(|span| &span.ticks);
            let of_ring = (ring.iter()).filter(|tick| from_ring.contains_ms(tick.time_ms as i64));
            (of_store.chain(of_ring))
                .filter(|tick| tick.qty > 0.0 && tick.price > 0.0)
                .filter(|tick| (piece.0..=piece.1).contains(&(tick.time_ms as i64)))
                .count()
        };
        let pieces = (held.spans().iter())
            .map(|&(from_ms, to_ms)| Piece {
                from_ms,
                to_ms,
                prints: prints_in((from_ms, to_ms)),
            })
            .filter(|piece| piece.prints > 0)
            .collect();
        Self {
            exchange: exchange.to_owned(),
            market: market.to_owned(),
            pieces,
            ring,
            ring_held,
        }
    }

    /// The pieces a file is made of: those Moonbot plays.
    pub fn playable(&self) -> impl Iterator<Item = &Piece> {
        (self.pieces.iter()).filter(|piece| piece.prints >= LEAST_PRINTS)
    }

    pub fn prints(&self) -> usize {
        self.pieces.iter().map(|piece| piece.prints).sum()
    }

    /// How long the held parts are together, milliseconds.
    pub fn held_ms(&self) -> i64 {
        (self.pieces.iter())
            .map(|piece| piece.to_ms - piece.from_ms + 1)
            .sum()
    }

    /// Put what memory holds into the store, where it does not have it yet.
    ///
    /// Returns:
    ///     What holds the store's cleaning off. A set that is to protect the prints is written before
    ///     it is dropped, and so is a file.
    pub fn file(&self, trades: &TradeCache) -> Result<CleaningHold, AddError> {
        let hold = trades.hold_cleaning();
        if !self.ring_held.is_empty() {
            let (held, ticks) = (self.ring_held.clone(), self.ring.clone());
            trades.add(&self.exchange, &self.market, held, ticks, TileSource::Core)?;
        }
        Ok(hold)
    }
}

/// The prints memory holds inside a stretch and the time they are whole over, holes not yet looked
/// for.
fn in_memory(
    address: &ReplayAddress,
    market: &str,
    (from_ms, to_ms): (i64, i64),
) -> Option<(Vec<Tick>, (i64, i64))> {
    let bench = crate::fixture::active().filter(|fixture| fixture.covers(market));
    if let Some(history) = bench.and_then(|fixture| fixture.dense_history()) {
        let mut rows = Vec::new();
        let history = history.lock().unwrap_or_else(|error| error.into_inner());
        history.copy_since(None, &mut rows);
        let ends = (rows.first()?.unix_millis(), rows.last()?.unix_millis());
        let ticks = (rows.iter())
            .map(|row| Tick {
                time_ms: row.unix_millis() as f64,
                price: row.price,
                qty: row.quantity(),
                side: if row.is_buy() { Side::Buy } else { Side::Sell },
            })
            .filter(|tick| (from_ms..=to_ms).contains(&(tick.time_ms as i64)))
            .collect();
        let covered = (ends.0.max(from_ms), ends.1.min(to_ms));
        return (covered.0 <= covered.1).then_some((ticks, covered));
    }
    // The open chart has asked for the archive long ago. One that is still on its way is waited for:
    // it is what proves a quiet stretch.
    let deadline = Some(Instant::now() + ARCHIVE_WAIT);
    let CoreReplayTicks { ticks, covered, .. } =
        (address.history).capture_core_span(address, market, from_ms, to_ms, deadline)?;
    Some((ticks, covered))
}

/// When the candles say there was trading: the bars that turned something over. The core's own
/// five-minute ring is not asked: its bars are filed by when they were sealed, so on a slow market one
/// stands in a break after its trades.
fn traded_times(
    cache: &KlineCache,
    exchange: &str,
    market: &str,
    (from_ms, to_ms): (i64, i64),
) -> Vec<(i64, i64)> {
    let mut out = Vec::new();
    for minutes in [1, 5] {
        let long = i64::from(minutes) * MINUTE_MS;
        let bars = cache.read_range(exchange, market, minutes, from_ms - long, to_ms);
        out.extend((bars.into_iter().flatten()).filter_map(|bar| {
            let open = bar.t_open_ms as i64;
            (bar.volume > 0.0 || bar.quote_volume > 0.0).then_some((open, open + long - 1))
        }));
    }
    out
}

/// A stretch of the ring without its holes. A break between two trades is one when a candle was
/// traded through inside it, or when it is longer than a market ever is quiet.
fn unbroken(ticks: &[Tick], covered: (i64, i64), traded: &[(i64, i64)]) -> Coverage {
    let mut holes = Coverage::none();
    // The ends are walls beside the stretch, so that a hole may begin or end it.
    let mut last = covered.0 - 1;
    let stamps = ticks.iter().map(|tick| tick.time_ms as i64);
    for next in stamps.chain([covered.1 + 1]) {
        let is_hole = || {
            next - last > QUIET_MS
                || (traded.iter()).any(|&(open, close)| {
                    open > last.saturating_add(EDGE_MS) && close < next.saturating_sub(EDGE_MS)
                })
        };
        if next - last > MINUTE_MS && is_hole() {
            holes.add((last + 1, next - 1));
        }
        last = last.max(next);
    }
    Coverage::one(covered).minus(&holes)
}
