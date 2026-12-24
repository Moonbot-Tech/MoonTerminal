//! Days kept past their retention because something stored still needs their candles: a closed
//! trade's window its minutes, a run over a stored tape every candle it reads.
//!
//! # The windows of closed trades
//!
//! A trade window draws its trade on the venue's one-minute bars, and the cache is where those
//! bars outlive the venue: Hyperliquid serves only its last 5 000 one-minute bars (about three and
//! a half days), while kind 1 is kept 30 days ([`super::cache::retention_days`]). Past that a trade window
//! opened on the trade has no bars left anywhere. So the days its window touches are kept for as
//! long as the report knows the trade.
//!
//! The cache knows markets and days, not trades. The terminal says which days to keep: once per
//! process it resolves the report's closed rows to the markets the cache holds and writes the
//! days their windows touch into the `kept_minutes` table — replacing it when every row resolved,
//! adding to it otherwise (`settings::storage::trades_cleanup::candles`). The startup prune then
//! spares a kind-1 chunk
//! whose `(exchange, market, day)` is listed. The list is the previous process's answer, read
//! before this process has rebuilt it: a day claimed for the first time is spared from the NEXT
//! start on, which is soon enough while the day is still inside its 30 days.
//!
//! A process that never writes the list — the station, a bench run — finds it empty and prunes
//! kind 1 exactly as before; one whose rebuild failed keeps the last list it wrote. An older
//! executable ignores the table and prunes the kept days: downgrading loses them.
//!
//! # The runs over stored tapes
//!
//! A run of a strategy over a tape is told of the market before it, a day and an hour of candles of
//! the coin and of BTC on the same exchange ([`run_reads`]). Prints are kept for years and candles
//! for 15 days, so without this a run over an older tape would know nothing of its market. So the
//! rule: **where prints are held, the candles a run over them reads are held too**, whether the
//! tape is there for a trade of the report or for a saved collection.
//!
//! There is no list of this one: the prune asks for the stretches themselves ([`TapesHeld`]), when
//! it has something to delete. They are in the prints' own index, which needs no core and no report,
//! so a tape filed a minute before the terminal closed counts at the next start. The prune runs
//! before that start's own cleaning of the prints, and so sees them as the previous one left them:
//! the candles of a tape that goes now go one start later, never before it.
//!
//! Stretches that cannot be read spare every candle a run could read, in that prune.

use std::collections::HashMap;

use moon_tape_model::coverage::Coverage;
use moon_tape_model::ticks::deltas::{CANDLE_MS, LOOKBACK_MS};

use super::cache::{DAY_MS, RING_5M_KIND};
use crate::ids::{KeepMap, reaches};

/// How the prune learns which tapes there are.
#[derive(Clone, Copy)]
pub struct TapesHeld {
    /// Every stretch of prints whose candles are to stay, by exchange and market.
    ///
    /// Called on the cache's worker: it must not ask this cache for anything.
    pub stretches: fn() -> anyhow::Result<KeepMap>,
    /// Whether a market may be the one a run reads BTC off. Only the names are at hand before the
    /// cores connect, so it answers for every market that may be, and all of them are kept.
    pub is_btc: fn(&str) -> bool,
}

/// One day of candles in the cache: `key` is the exchange and the market.
pub(super) struct Chunk {
    pub(super) key: (String, String),
    pub(super) kind: u32,
    pub(super) day: i64,
}

/// Whether a run reads this kind: the exchange's five-minute candles, the core's ring where they
/// have holes, and the minutes, which fill both and are BTC's own while the tape runs
/// (`moon_backtest::tuner::history`).
const fn read_by_runs(kind: u32) -> bool {
    matches!(kind, 1 | 5 | RING_5M_KIND)
}

/// The time whose candles the runs over a stretch of prints read: from the lookback before the
/// candle the stretch starts in, and one candle more, which the delta track asks for, through its
/// end. Through the end for the coin too: a tape in the middle of a stretch has its own day before
/// it, and that day lies in the stretch.
const fn run_reads((from_ms, to_ms): (i64, i64)) -> (i64, i64) {
    (from_ms.saturating_sub(LOOKBACK_MS + CANDLE_MS), to_ms)
}

/// Candle time the runs over the held tapes read.
struct Needed {
    /// Of the tapes' own markets.
    coins: KeepMap,
    /// Of BTC, by exchange.
    btc: HashMap<String, Coverage>,
    is_btc: fn(&str) -> bool,
}

impl Needed {
    fn by(tapes: KeepMap, is_btc: fn(&str) -> bool) -> Self {
        let mut btc: HashMap<String, Coverage> = HashMap::new();
        let coins = tapes
            .into_iter()
            .map(|(key, held)| {
                let reads = Coverage::from_spans(held.spans().iter().copied().map(run_reads));
                let of_btc = btc.entry(key.0.clone()).or_default();
                for &span in reads.spans() {
                    of_btc.add(span);
                }
                (key, reads)
            })
            .collect();
        Self { coins, btc, is_btc }
    }

    fn holds(&self, chunk: &Chunk) -> bool {
        let day = (chunk.day * DAY_MS, (chunk.day + 1) * DAY_MS - 1);
        let read = |held: Option<&Coverage>| held.is_some_and(|held| reaches(held, day));
        let (exchange, market) = &chunk.key;
        read(self.coins.get(&chunk.key)) || (read(self.btc.get(exchange)) && (self.is_btc)(market))
    }
}

/// Take out of `expired` every day a run over the held tapes reads.
///
/// Args:
///     expired: Rows past their retention.
///     chunk: What a row is.
///     tapes: The tapes; `None` for a cache with no prints beside it.
pub(super) fn spare_for_tapes<T>(
    expired: &mut Vec<T>,
    chunk: impl Fn(&T) -> &Chunk,
    tapes: Option<TapesHeld>,
) {
    let Some(tapes) = tapes else { return };
    if !expired.iter().any(|row| read_by_runs(chunk(row).kind)) {
        return;
    }
    let needed = match (tapes.stretches)() {
        Ok(held) => Some(Needed::by(held, tapes.is_btc)),
        Err(error) => {
            log::warn!(
                target: super::cache::LOG_TARGET,
                "kline cache: no 1- and 5-minute candles pruned in this start, the tapes held are not known: {error:#}"
            );
            None
        }
    };
    expired.retain(|row| {
        let chunk = chunk(row);
        !read_by_runs(chunk.kind) || needed.as_ref().is_some_and(|needed| !needed.holds(chunk))
    });
}

/// The table of kept days, created beside the chunk tables by `init_schema`.
pub(super) const CREATE_TABLE: &str = "CREATE TABLE IF NOT EXISTS kept_minutes(
    exchange TEXT NOT NULL,
    market TEXT NOT NULL,
    day INTEGER NOT NULL,
    PRIMARY KEY(exchange, market, day)
) WITHOUT ROWID;";

/// What the cache holds of kind 1, for building the list of days to keep.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MinuteInventory {
    /// Every `(exchange, market)` with a kind-1 chunk in either table.
    pub keys: Vec<(String, String)>,
    /// The oldest kind-1 day either table holds; `None` when kind 1 is empty.
    pub floor_day: Option<i64>,
}

/// One kept day: the exchange key, the market and the UTC day number (`ms / DAY_MS`) a chunk
/// is filed under.
pub type KeptDay = (String, String, i64);

/// Read what the cache holds of kind 1.
///
/// Args:
///     conn: The worker's connection.
///
/// Returns:
///     The markets and the oldest day.
pub(super) fn minute_inventory(conn: &rusqlite::Connection) -> rusqlite::Result<MinuteInventory> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT exchange, market FROM chunks WHERE kind = 1
         UNION SELECT DISTINCT exchange, market FROM chunks_v2 WHERE kind = 1",
    )?;
    let keys = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<Vec<(String, String)>>>()?;
    let floor_day = conn.query_row(
        "SELECT MIN(day) FROM (SELECT MIN(day) AS day FROM chunks WHERE kind = 1
         UNION ALL SELECT MIN(day) FROM chunks_v2 WHERE kind = 1)",
        [],
        |row| row.get::<_, Option<i64>>(0),
    )?;
    Ok(MinuteInventory { keys, floor_day })
}

/// Write `days` into the list, in one transaction: a failure leaves the old list whole.
///
/// Args:
///     conn: The worker's connection.
///     days: The days to keep; duplicates are harmless.
///     replace: `true` drops every day not in `days` — only a claim that resolved every row may
///         say that; `false` adds `days` to what the list holds.
///
/// Returns:
///     How many distinct days the list now holds.
pub(super) fn replace_kept(
    conn: &rusqlite::Connection,
    days: &[KeptDay],
    replace: bool,
) -> rusqlite::Result<usize> {
    let tx = conn.unchecked_transaction()?;
    if replace {
        tx.execute("DELETE FROM kept_minutes", [])?;
    }
    {
        let mut insert = tx.prepare(
            "INSERT OR IGNORE INTO kept_minutes(exchange, market, day) VALUES(?1, ?2, ?3)",
        )?;
        for (exchange, market, day) in days {
            insert.execute(rusqlite::params![exchange, market, day])?;
        }
    }
    let held: i64 = tx.query_row("SELECT COUNT(*) FROM kept_minutes", [], |row| row.get(0))?;
    tx.commit()?;
    Ok(usize::try_from(held).unwrap_or(0))
}
