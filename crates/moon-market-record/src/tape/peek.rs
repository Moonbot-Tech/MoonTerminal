//! Resolving an inclusive tape window from the store and recorder buffer.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::{Key, catchup::CatchupTrade};
use crate::fetch::venue_caps::TickValue;
use crate::ids::TradeId;
use crate::store::trade::StoredSpan;
use crate::units::to_coins;
use moon_tape_model::coverage::Coverage;
use moon_tape_model::tape::Tick;

/// How far past the window's end the stream must be seen before the window counts as settled: the
/// stream's last sign of life moves every pump (250 ms), the buffer only every drain (1 s), so the
/// last prints of the window may still sit in the donor's ring when the stream first passes it.
pub const SETTLE_LAG_MS: i64 = 2_000;

/// How long a closed trade is remembered for a reader. A picture is drawn within minutes of the
/// close or not at all.
const CLOSED_MEMORY: Duration = Duration::from_secs(3600);

/// A closed trade as the recorder saw it close.
struct Closed {
    key: Key,
    open_ms: i64,
    close_ms: i64,
    seen: Instant,
}

/// How often stale listing stamps are dropped. [`ClosedTrades::lookup`] checks a stamp's age on
/// every read, so this bounds memory only and never changes an answer; a station holds millions
/// of stamps, too many to walk on every 250 ms tick.
const LISTED_PRUNE_EVERY: Duration = Duration::from_secs(60);

/// Closed trades by id, for a trade-tape read.
///
/// A listed row used to be copied here whole, stamped when its page arrived, so on a station the
/// map held every trade inside the keep window: the hourly relisting re-stamped them all (#1081).
/// The catch-up's protection set already holds those rows, so a listed row keeps only its stamp
/// here and is answered from the protection set, for the same hour after the same page.
#[derive(Default)]
pub struct ClosedTrades {
    /// Live closes, with what they said.
    live: HashMap<TradeId, Closed>,
    /// When the latest listing page carrying each trade arrived, for trades whose latest
    /// writer was a listing page rather than a live close.
    listed: HashMap<TradeId, Instant>,
    /// The last time [`Self::prune`] dropped stale listing stamps.
    listed_pruned: Option<Instant>,
}

impl ClosedTrades {
    /// Remember a close, replacing an earlier one of the same trade — a listed row's included.
    pub fn closed(&mut self, trade: TradeId, key: &Key, open_ms: i64, close_ms: i64) {
        self.listed.remove(&trade);
        self.live.insert(
            trade,
            Closed {
                key: key.clone(),
                open_ms,
                close_ms,
                seen: Instant::now(),
            },
        );
    }

    /// A listing page arrived: each row replaces an earlier close of the same trade, as when the
    /// page's copy overwrote it here.
    pub fn listed(&mut self, trades: &[CatchupTrade]) {
        let now = Instant::now();
        for trade in trades {
            self.live.remove(&trade.id);
            self.listed.insert(trade.id, now);
        }
    }

    /// The protection set dropped `row` past the retention edge. A listed row still inside its
    /// hour keeps answering from a copy of its own here until that hour ends, as its copy did.
    pub fn expired(&mut self, row: CatchupTrade, now: Instant) {
        let Some(at) = self.listed.remove(&row.id) else {
            return;
        };
        if now.duration_since(at) < CLOSED_MEMORY {
            self.live.insert(
                row.id,
                Closed {
                    key: (row.exchange, row.market),
                    open_ms: row.open_ms,
                    close_ms: row.close_ms,
                    seen: at,
                },
            );
        }
    }

    /// Where `trade` closed, by the latest of its live close and its listing page within
    /// [`CLOSED_MEMORY`]. A listed row is read from `row`, its entry in the protection set:
    /// written by the same page, and since overwritten only by a live close, which takes the
    /// trade back into `live`; when the protection set drops it, [`Self::expired`] moves it
    /// into `live` first.
    pub fn lookup(
        &self,
        trade: TradeId,
        row: Option<&CatchupTrade>,
        now: Instant,
    ) -> Option<(Key, i64, i64)> {
        if let Some(closed) = self.live.get(&trade) {
            return Some((closed.key.clone(), closed.open_ms, closed.close_ms));
        }
        let fresh = self
            .listed
            .get(&trade)
            .is_some_and(|at| now.duration_since(*at) < CLOSED_MEMORY);
        row.filter(|_| fresh).map(|row| {
            (
                (row.exchange.clone(), row.market.clone()),
                row.open_ms,
                row.close_ms,
            )
        })
    }

    /// Live closes and listing stamps held, for the recorder's summary line.
    pub fn sizes(&self) -> (usize, usize) {
        (self.live.len(), self.listed.len())
    }

    /// Forget closes older than [`CLOSED_MEMORY`], and stale listing stamps once a
    /// [`LISTED_PRUNE_EVERY`].
    pub fn prune(&mut self, now: Instant) {
        self.live
            .retain(|_, closed| now.duration_since(closed.seen) < CLOSED_MEMORY);
        if self
            .listed_pruned
            .is_none_or(|at| now.duration_since(at) >= LISTED_PRUNE_EVERY)
        {
            self.listed_pruned = Some(now);
            self.listed
                .retain(|_, at| now.duration_since(*at) < CLOSED_MEMORY);
        }
    }
}

/// One closed trade's tape, as the recorder holds it at the moment of asking.
#[derive(Clone, Debug)]
pub struct TradeTape {
    /// The key's exchange, `"{code}:{dex:08x}"`.
    pub exchange: String,
    /// The market the trade's prints are recorded under.
    pub market: String,
    /// Entry and exit, true-UTC milliseconds.
    pub open_ms: i64,
    pub close_ms: i64,
    /// Every print held inside the asked window, ascending by time, sized in coins.
    pub ticks: Vec<Tick>,
    /// Nothing more will come for the window: the stream was seen past its end, or the key's
    /// recording is over and everything it had is filed.
    pub settled: bool,
    /// Every contiguous recorded stretch in the requested window, ascending by time.
    pub covered: Vec<(i64, i64)>,
    /// Whether every quantity is in coins; `false` where prints counted in contracts came from a
    /// market whose contract is not described, so no turnover may be summed.
    pub sized: bool,
}

/// What one requested market window holds, without treating an empty or partial tape as full.
#[derive(Clone, Debug)]
pub struct RecorderSpan {
    pub ticks: Vec<Tick>,
    /// No more recording is expected for this window; this does not imply complete coverage.
    pub settled: bool,
    /// Every clipped contiguous recorded stretch, ascending and excluding known stream gaps.
    pub covered: Vec<(i64, i64)>,
    /// Whether every quantity is in coins; `false` where prints counted in contracts came from a
    /// market whose contract is not described, so no turnover may be summed.
    pub sized: bool,
}

/// Why a trade-tape read has no tape to give.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TapeMiss {
    /// The recorder is not running, or does not remember the trade's close: it has not seen it
    /// yet, it closed before this process saw it, or longer ago than an hour.
    Unknown,
    /// The recorder or its file did not answer in time; asking again later may.
    Busy,
}

/// Buffered prints and the stream frontier for a selected recording.
pub struct Buffered {
    pub ticks: Vec<Tick>,
    pub covered: Coverage,
    pub alive_ms: Option<i64>,
    pub wants_pair: bool,
}

/// Resolve filed prints before inspecting the buffer. A failed store read cannot yield a
/// partial answer, and an inverted window never consults either source. `value` is what a
/// contract of the market's public route is worth: the store holds what catch-up fetched in it.
pub fn read_window(
    from_ms: i64,
    to_ms: i64,
    value: TickValue,
    read: impl FnOnce() -> Option<Vec<StoredSpan>>,
    buffered: impl FnOnce() -> Option<Buffered>,
) -> Result<RecorderSpan, TapeMiss> {
    if from_ms > to_ms {
        return Ok(RecorderSpan {
            ticks: Vec::new(),
            settled: true,
            covered: Vec::new(),
            sized: true,
        });
    }
    let spans = read().ok_or(TapeMiss::Busy)?;
    let mut covered = Coverage::from_spans(spans.iter().map(|span| (span.from_ms, span.to_ms)));
    let mut sized = true;
    let mut ticks: Vec<Tick> = spans
        .into_iter()
        .flat_map(|mut span| {
            // The whole span tells its unit; only what the window shows decides the answer.
            let coins = to_coins(&mut span.ticks, span.source, value);
            span.ticks
                .retain(|t| (from_ms..=to_ms).contains(&(t.time_ms as i64)));
            sized &= coins || span.ticks.is_empty();
            span.ticks
        })
        .collect();
    let mut settled = true;
    if let Some(buffered) = buffered() {
        ticks.extend(buffered.ticks);
        for &span in buffered.covered.spans() {
            covered.add(span);
        }
        settled = buffered
            .alive_ms
            .is_some_and(|alive| alive >= to_ms.saturating_add(SETTLE_LAG_MS))
            || !buffered.wants_pair;
    }
    ticks.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
    let covered = covered
        .clip(&Coverage::one((from_ms, to_ms)))
        .spans()
        .to_vec();
    Ok(RecorderSpan {
        ticks,
        settled,
        covered,
        sized,
    })
}

#[cfg(test)]
mod tests;
