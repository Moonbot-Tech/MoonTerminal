//! Which markets gained stored prints, and in what order — for a reader that decided "no tape"
//! earlier and should ask again once some arrives.
//!
//! A tuner row on a venue with no public route (Bybit, Hyperliquid) is judged unservable the
//! moment its trade closes, when nothing is stored for it yet; the station's recording of the
//! live stream, or the core's archive, lands minutes later (2026-10-06: PONS on Bybit closed at
//! 13:34:53, the station's prints were filed at 13:45:46), and nothing told the row. A market is
//! marked where prints reach a store a held query reads: the cache worker after a write that
//! stored anything (the station's import lands only there), and the replay worker after it fills
//! its in-memory tiles with prints (the core's archive, a venue's walk), whatever the file did.
//! Keep the last station write separately. It can extend an already judged post-close tail,
//! even if a later venue write on the same market is the most recent mark.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};

/// Both cursors use the same revision so a reader can advance them together.
#[derive(Default)]
struct MarketRevisions {
    latest: u64,
    station: u64,
}

/// The running revision and each market's latest writes.
#[derive(Default)]
struct FiledLog {
    rev: u64,
    by_market: HashMap<(String, String), MarketRevisions>,
}

/// One log for the process — the cache is one file, written by one worker.
static FILED: LazyLock<Mutex<FiledLog>> = LazyLock::new(Mutex::default);

/// A station sync can time out while its batch is still in the worker's queue. Wake readers
/// from the commit itself, even if the request has already returned to the caller.
static LAST_STATION: AtomicU64 = AtomicU64::new(0);

/// The UI polls this on paint. Scanning the log or waiting for the writer here would stall it.
pub fn station_filing_revision() -> u64 {
    LAST_STATION.load(Ordering::Acquire)
}

/// The log under its lock. A panic elsewhere while holding it leaves a map and a counter that are
/// each still whole, so a poisoned lock is read through rather than propagated.
fn lock() -> std::sync::MutexGuard<'static, FiledLog> {
    FILED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Mark a replay worker's in-memory tiles, which have no station import.
pub fn note(exchange: &str, market: &str) {
    record(exchange, market, false);
}

/// Mark a committed disk write. A rolled-back batch or a fully held span has no new coverage.
pub(super) fn note_write(exchange: &str, market: &str, source: super::TileSource) {
    record(exchange, market, source == super::TileSource::Station);
}

/// A later local write must not erase a station mark that a reader has yet to see.
fn record(exchange: &str, market: &str, station: bool) {
    let mut log = lock();
    log.rev += 1;
    let rev = log.rev;
    let stamps = log
        .by_market
        .entry((exchange.into(), market.into()))
        .or_default();
    stamps.latest = rev;
    if station {
        stamps.station = rev;
        LAST_STATION.store(rev, Ordering::Release);
    }
}

/// The current revision and every market whose prints grew after `since`, read under one lock so
/// no write falls between the two. A caller keeps the revision it got and asks with it next time.
///
/// Args:
///     since: The revision the caller last saw; 0 for "ever, in this process".
///
/// Returns:
///     `(revision now, markets as (exchange, market))`.
pub fn filed_since(since: u64) -> (u64, HashSet<(String, String)>) {
    collect_since(since, |_| {})
}

/// Newly filed markets and the subset whose station tape may extend an already covered trade.
#[derive(Default)]
pub struct FilingChanges {
    pub revision: u64,
    pub markets: HashSet<(String, String)>,
    pub station: HashSet<(String, String)>,
}

/// Read both sets in one snapshot so a concurrent station write cannot miss either cursor.
pub fn filing_changes_since(since: u64) -> FilingChanges {
    let mut station = HashSet::new();
    let (revision, markets) = collect_since(since, |key| {
        station.insert(key.clone());
    });
    FilingChanges {
        revision,
        markets,
        station,
    }
}

/// Skip the market scan for revision-only probes and let callers omit the station subset.
fn collect_since(
    since: u64,
    mut station: impl FnMut(&(String, String)),
) -> (u64, HashSet<(String, String)>) {
    let log = lock();
    let mut fresh = HashSet::new();
    if log.rev > since {
        for (key, stamps) in &log.by_market {
            if stamps.latest > since {
                fresh.insert(key.clone());
                if stamps.station > since {
                    station(key);
                }
            }
        }
    }
    (log.rev, fresh)
}

/// Last filing for one market, without collecting every changed market on each held read.
pub fn market_revision(key: &(String, String)) -> u64 {
    lock().by_market.get(key).map_or(0, |stamps| stamps.latest)
}

#[cfg(test)]
mod tests;
