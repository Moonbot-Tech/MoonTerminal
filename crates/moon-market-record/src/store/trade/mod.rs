//! Persisted trade prints for replays: `trades.sqlite`, the disk under [`super::tiles`].
//!
//! # What it is
//!
//! The tile store answers a neighbouring window inside one session; this file answers the same
//! question across a restart. Same shape — spans of `(from_ms, to_ms)` per exchange and market,
//! disjoint, holding RAW prints from the venue's route or from a core's archive, each row naming
//! which — persisted as one row per span, the prints packed into a blob. The worker hydrates the
//! tile store from here before it decides what to fetch, and writes every harvest and every
//! capture through after it filed it, so the two never disagree about what is held: the disk is
//! the tile store's memory, not a second cache with its own rules.
//!
//! # Why a separate file
//!
//! Not a table in `klines.sqlite`: prints are a different volume (a busy perpetual is a megabyte
//! per ten minutes where its bars are a kilobyte) and keep their own ceiling. The Storage tab
//! shows this file separately from the candle cache.
//!
//! # What is kept, and for how long
//!
//! Everything, until the built-in ceiling says otherwise: there is no age limit. The prints a
//! close copied out of a core's ring are the only copy there will ever be for a venue whose
//! trade route reaches back hours (Binance futures) or does not exist (Bybit, Hyperliquid), so
//! the file is an archive, not a cache. The built-in byte cap runs on its own: past it the spans
//! written longest ago go first (by `updated_ms`, which only a write sets; a replay read does
//! not renew it). Startup cleanup ([`trim`]) retains the current margin around tunable trades
//! before autoload fills their missing tape. Neither touches a stretch of a saved collection
//! ([`spare`]): past the cap with nothing else left, the collections stay and the log says so.
//!
//! # Threading
//!
//! Exactly [`crate::kline::cache`]'s design: the connection is not `Sync`, so one worker
//! thread owns it and every call is a queued op. Background writes wait when the bounded queue is
//! full; reads use nonblocking admission and wait at most [`READ_TIMEOUT`], answering `None` for a
//! timeout, which the caller treats as "nothing known"
//! — a fetch it could have avoided, never a wrong answer.
//!
//! # Layout: two tables
//!
//! Prints are written to `packs`, compressed ([`codec`], ~4 bytes a print). `spans` is the
//! layout of every build before it — fixed 20-byte rows — and is still read: the worker moves
//! its rows into `packs` in small batches between queued ops ([`repack_batch`]), then compacts
//! the file once. Every read, every "what is held" and every cleanup looks at both tables, so a
//! span is served the same whichever one it sits in, and the two stay disjoint because a move
//! files only what the rest of the file does not already hold.
//!
//! Why a second table rather than a new `user_version`: a build that finds a version it does not
//! know used to drop the table (see [`SCHEMA_VERSION`]), and this is an archive. An older build opening
//! this file after a newer one finds version 3 and a `spans` table it can read — emptier, never
//! garbage — and writes its prints there; the next newer build moves them over.

/// Keep the root and child logging targets compatible with existing application filters.
macro_rules! legacy_log_target {
    () => {
        "moon_core::market::trade_replay::trade_cache"
    };
    ($child:literal) => {
        concat!(legacy_log_target!(), "::", $child)
    };
}

mod add;
mod codec;
mod evict;
mod filed;
mod remote;
mod spare;
mod trim;
mod weigh;

use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};

use crate::sqlite::lease::PathLease;
use std::time::{Duration, Instant};

use super::tiles::TileSource;
use crate::ids::reaches;
pub(crate) use add::packed_bytes;
pub use add::{AddError, Added};
pub use evict::is_rewriting;
#[doc(hidden)]
pub use filed::market_revision;
#[doc(hidden)]
pub use filed::note as note_filed;
pub use filed::{
    FilingChanges, Gone, LetGo, cleanings, filed_since, filing_changes_since, let_go_since,
    station_filing_revision,
};
use moon_tape_model::tape::Tick;
pub use remote::{TapeFile, decode_prints, encode_prints};
use spare::no_collections;
pub use spare::{CleaningHold, SavedStretches};
pub(crate) use spare::{Spared, Words};
pub use trim::{
    Compact, CompactFail, Inventory, KeepMap, TrimOutcome, TrimProgress, TrimReport, join_stretches,
};
pub use weigh::{MarketRows, RowWeight, part_of};

/// The two tables prints live in — see the module header's "Layout".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Table {
    /// `spans`: the fixed-width rows older builds write.
    Legacy,
    /// `packs`: compressed columns, what this build writes.
    Packs,
}

impl Table {
    const ALL: [Table; 2] = [Table::Legacy, Table::Packs];

    const fn name(self) -> &'static str {
        match self {
            Self::Legacy => "spans",
            Self::Packs => "packs",
        }
    }

    /// The index that answers what the rows weigh without a page of the table ([`weigh`]).
    const fn weights_index(self) -> &'static str {
        match self {
            Self::Legacy => "spans_weight",
            Self::Packs => "packs_weight",
        }
    }

    /// The overlap read shared by archive decoding and its query-plan regression test.
    fn read_sql(self) -> String {
        format!(
            "SELECT rowid, from_ms, to_ms, ticks, source, {} FROM {}
             WHERE exchange = ?1 AND market = ?2 AND to_ms >= ?3 AND from_ms <= ?4",
            self.prints_sql(),
            self.name()
        )
    }

    /// Walks this table's rows oldest first, off its `updated_ms` index, for the size ceiling.
    const fn oldest_sql(self) -> &'static str {
        match self {
            Self::Legacy => {
                "SELECT rowid, LENGTH(ticks), updated_ms, exchange, market, from_ms, to_ms
                         FROM spans ORDER BY updated_ms ASC, rowid ASC"
            }
            Self::Packs => {
                "SELECT rowid, LENGTH(ticks), updated_ms, exchange, market, from_ms, to_ms
                         FROM packs ORDER BY updated_ms ASC, rowid ASC"
            }
        }
    }

    /// Deletes the selected row without allocating SQL on every insert.
    const fn delete_sql(self) -> &'static str {
        match self {
            Self::Legacy => "DELETE FROM spans WHERE rowid = ?1",
            Self::Packs => "DELETE FROM packs WHERE rowid = ?1",
        }
    }

    /// The SQL expression counting a row's prints without reading its blob.
    fn prints_sql(self) -> String {
        match self {
            // Integer division: a torn tail is not a print.
            Self::Legacy => format!("LENGTH(ticks) / {}", codec::LEGACY_ROW_BYTES),
            // Non-STRICT SQLite can retain text or fractional counts in an INTEGER column.
            // A negative sentinel reaches the row-local corruption path and cannot match a
            // subsequently repaired count in the conditional delete.
            Self::Packs => {
                "CASE WHEN typeof(prints) = 'integer' THEN prints ELSE -1 END".to_string()
            }
        }
    }

    /// Packed rows have an independent print count. Legacy counts come from the blob itself.
    fn decode(self, blob: &[u8], prints: i64) -> Result<Vec<Tick>, codec::DecodeError> {
        match self {
            Self::Legacy => Ok(codec::decode_legacy(blob)),
            Self::Packs => codec::decode_with_count(blob, Some(prints)),
        }
    }
}

/// Legacy bytes moved into `packs` per batch. A batch runs between two queued ops, so this bounds
/// how long a read can wait behind the move: ~200 000 prints, tens of milliseconds to encode
/// (longest batch 129 ms over a 225 MB file, 2026-09-25). The one step that waits longer is the
/// compaction after the last batch — once per file, 0.3 s on the same file, since it rewrites the
/// packed result rather than the legacy bytes.
const REPACK_BATCH_BYTES: i64 = 4 * 1024 * 1024;

/// Operations admitted before background producers wait; one oversized span remains lossless.
const OP_QUEUE: usize = 256;

/// How long a read waits for the worker before answering `None`.
const READ_TIMEOUT: Duration = Duration::from_millis(250);

/// How long a maintenance call (inventory, trim) waits for the worker. Generous: a trim may end
/// with a `VACUUM` over the whole file, and the call runs on a background thread
/// the Storage tab is not waiting on; a wait past this is the worker gone or wedged, and the
/// caller reports that rather than a number.
const MAINTENANCE_TIMEOUT: Duration = Duration::from_secs(600);

/// Wait for the worker's answer up to [`MAINTENANCE_TIMEOUT`], counted from the end of a rewrite of the
/// file where there is one meanwhile: that takes what the file's size takes, and is no sign of the
/// worker being gone, which has its whole queue before it afterwards.
fn waited<T>(answer: &mpsc::Receiver<T>) -> Result<T, mpsc::RecvTimeoutError> {
    waited_out(answer, MAINTENANCE_TIMEOUT)
}

/// [`waited`] with a deadline of its own.
fn waited_out<T>(
    answer: &mpsc::Receiver<T>,
    timeout: Duration,
) -> Result<T, mpsc::RecvTimeoutError> {
    // Looked at so often that no rewrite long enough to matter passes unseen.
    let look = timeout / 100;
    let mut since = Instant::now();
    loop {
        match answer.recv_timeout(look) {
            Err(mpsc::RecvTimeoutError::Timeout) if is_rewriting() => since = Instant::now(),
            Err(mpsc::RecvTimeoutError::Timeout) if since.elapsed() < timeout => {}
            answer => return answer,
        }
    }
}

/// Basename of the terminal replay database. The application supplies the directory.
pub const TRADES_DB_FILE: &str = "trades.sqlite";

/// Retain the application log filter path after extraction.
const LOG_TARGET: &str = legacy_log_target!();

/// Built-in packed-print cap; the terminal also preserves the shared filesystem reserve.
pub const TRADES_MAX_MB: u32 = 131_072;

/// Supply the built-in cap, independently of the worker's cached disk clamp.
fn max_bytes() -> Option<i64> {
    Some(i64::from(TRADES_MAX_MB) * 1024 * 1024)
}

/// Filesystem measurement injected into the production worker, absent for custom ceilings.
type DiskProbe = fn(&Path) -> Option<(u64, u64)>;

/// Probe-time packed limit stays fixed between samples so inserts consume headroom once.
struct DiskCeiling {
    path: PathBuf,
    probe: DiskProbe,
    sampled: Option<(Instant, Option<u64>, bool)>,
    interval: Duration,
}

impl DiskCeiling {
    /// Bind a probe to the database whose main and WAL bytes determine packing density.
    fn new(path: PathBuf, probe: DiskProbe) -> Self {
        Self {
            path,
            probe,
            sampled: None,
            interval: Duration::from_secs(60),
        }
    }

    /// Clamp each snapshot, carrying a replacement floor only across consecutive low-disk probes.
    fn limit(&mut self, held: i64, cap: Option<i64>) -> Option<i64> {
        let cap = cap?;
        if self
            .sampled
            .is_none_or(|(at, _, _)| at.elapsed() >= self.interval)
        {
            let mut below_reserve = false;
            let limit =
                self.path
                    .parent()
                    .and_then(|dir| (self.probe)(dir))
                    .map(|(free, total)| {
                        let (main, wal) = crate::disk::db_sizes(&self.path);
                        let held = held.max(0) as u64;
                        below_reserve = total != 0 && free <= crate::disk::reserve(total);
                        // Evicting a larger victim must not lower the next reserve-bound sample.
                        let held = if below_reserve {
                            self.sampled
                                .filter(|(_, _, below)| *below)
                                .and_then(|(_, limit, _)| limit)
                                .unwrap_or(0)
                                .max(held)
                        } else {
                            held
                        };
                        crate::disk::tape_ceiling(
                            held,
                            main.saturating_add(wal),
                            free,
                            total,
                            cap.max(0) as u64,
                        )
                    });
            self.sampled = Some((Instant::now(), limit, below_reserve));
        }
        let limit = self.sampled.and_then(|(_, limit, _)| limit);
        Some(limit.map_or(cap, |limit| i64::try_from(limit).unwrap_or(i64::MAX)))
    }
}

/// The current store layout. Other versions with recognized tables are reset on open.
const SCHEMA_VERSION: i32 = 3;

/// One persisted span, as read back.
#[derive(Clone, Debug)]
pub struct StoredSpan {
    pub from_ms: i64,
    pub to_ms: i64,
    /// Ascending by time, all inside `[from_ms, to_ms]`.
    pub ticks: Vec<Tick>,
    /// Who answered — see [`TileSource`].
    pub source: TileSource,
}

/// One stored row as the cache thread read it, its blob not yet decoded: decoding runs on the
/// reader's thread, so the one connection's thread only runs SQL.
struct RawSpan {
    table: Table,
    rowid: i64,
    from_ms: i64,
    to_ms: i64,
    blob: Vec<u8>,
    source: i64,
    prints: i64,
}

/// A failed read transfers its bytes and claimed count back to identify the damaged row.
struct BrokenRow {
    table: Table,
    rowid: i64,
    exchange: String,
    market: String,
    from_ms: i64,
    blob: Vec<u8>,
    prints: i64,
}

/// Queued archive operations; a failed read stays distinct from a successful empty result.
enum Op {
    Insert {
        exchange: String,
        market: String,
        from_ms: i64,
        to_ms: i64,
        ticks: Vec<Tick>,
        source: TileSource,
        /// A station's tape, whichever of its sources answered.
        station: bool,
    },
    /// File a stretch brought from outside and answer ([`add`]).
    Add(add::Job),
    /// How many packed bytes fit under the ceiling.
    Room { reply: mpsc::Sender<i64> },
    /// Consecutive inserts drained from one worker wake and committed together.
    InsertBatch(Vec<Op>),
    Read {
        exchange: String,
        market: String,
        from_ms: i64,
        to_ms: i64,
        reply: mpsc::Sender<rusqlite::Result<Vec<RawSpan>>>,
    },
    /// A row a reader could not decode: deleted if it is still the row that was read, and only
    /// then taken off the byte count — two readers may report the same row.
    DropBroken { row: BrokenRow },
    /// The bounds of every stored span intersecting a stretch — what is held, without reading
    /// a single print.
    Spans {
        exchange: String,
        market: String,
        from_ms: i64,
        to_ms: i64,
        reply: mpsc::Sender<rusqlite::Result<Vec<(i64, i64)>>>,
    },
    /// The file's markets and time range, for a caller building a [`KeepMap`].
    Inventory {
        reply: mpsc::Sender<rusqlite::Result<Inventory>>,
    },
    /// The stretches every market of the file is held over, off its indexes alone.
    Coverage {
        reply: mpsc::Sender<rusqlite::Result<KeepMap>>,
    },
    /// Serialize daily full compaction with live inserts and retention.
    CompactFull {
        reply: mpsc::Sender<Result<(), CompactFail>>,
    },
    /// Commit a trim and report compaction separately from deletion.
    TrimStart {
        keep: Arc<KeepMap>,
        /// Judge only the rows filed by then.
        filed_until_ms: i64,
        compact: Compact,
        progress: Option<Arc<TrimProgress>>,
        reply: mpsc::Sender<rusqlite::Result<TrimOutcome>>,
    },
    /// Report the first unsurfaced insert failure among the preceding operations.
    Sync {
        reply: mpsc::SyncSender<Result<(), TradeSyncError>>,
    },
    /// Release a caller-owned reservation after the preceding writes have been attempted.
    ReleaseAfterWrites(Box<dyn Send>),
    /// Delete nothing from here on until the other end is dropped ([`TradeCache::hold_cleaning`]).
    HoldCleaning(std::sync::Weak<()>),
    /// Fixture barrier that acknowledges after the SQLite connection has closed.
    #[cfg(feature = "test-support")]
    CloseFixture { reply: mpsc::Sender<()> },
    /// Drop the spans written longest ago until this many packed bytes are gone, and give the
    /// pages back to the disk ([`evict`]).
    Evict { bytes: i64 },
}

/// A trade cache barrier could not confirm the preceding queued inserts.
#[derive(Debug)]
pub enum TradeSyncError {
    /// The barrier could not be queued or answered before its deadline.
    TimedOut,
    /// The writer disconnected without answering.
    Disconnected,
    /// The first queued insert failure the caller has yet to receive.
    InsertFailed(rusqlite::Error),
}

impl std::fmt::Display for TradeSyncError {
    /// Identify the kind of barrier failure and include the underlying SQLite message.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TimedOut => f.write_str("timed out waiting for trade cache writes"),
            Self::Disconnected => f.write_str("trade cache writer disconnected"),
            Self::InsertFailed(error) => write!(f, "a queued trade cache insert failed: {error}"),
        }
    }
}

impl std::error::Error for TradeSyncError {
    /// Expose the database error for callers that inspect the error chain.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InsertFailed(error) => Some(error),
            _ => None,
        }
    }
}

/// Cheaply cloneable handle to the one worker.
#[derive(Clone)]
pub struct TradeCache {
    tx: mpsc::SyncSender<Op>,
}

/// A synchronous connection for the headless recorder's own writer thread.
pub(crate) struct LocalTradeStore {
    conn: rusqlite::Connection,
    ceiling: Option<i64>,
}

impl LocalTradeStore {
    /// Use the host clipper to delete expired tiles and preserve the retained part of straddlers.
    pub(crate) fn prune_before(&self, edge: i64) -> anyhow::Result<()> {
        let inventory = trim::inventory(&self.conn)?;
        if inventory.range_ms.is_some_and(|(from, _)| from < edge) {
            let keep = moon_tape_model::coverage::Coverage::one((edge, i64::MAX));
            let by_market = inventory
                .keys
                .into_iter()
                .map(|key| (key, keep.clone()))
                .collect();
            trim::trim_progress(&self.conn, &by_market, i64::MAX, None)?;
        }
        Ok(())
    }

    /// Validate the database under the facade's already-held directory reservation.
    pub(crate) fn open(path: &Path, ceiling: Option<i64>) -> anyhow::Result<Self> {
        let conn = rusqlite::Connection::open(path)?;
        validated_version(&conn)?;
        Ok(Self { conn, ceiling })
    }

    /// Begin schema maintenance only after the facade has opened the other stores.
    pub(crate) fn initialize(&self) -> anyhow::Result<()> {
        Ok(init_schema(&self.conn)?)
    }

    /// Apply the packed-byte ceiling once the stores are ready and after writes.
    pub(crate) fn prune_ceiling(&self) -> anyhow::Result<()> {
        if self.ceiling.is_some() {
            prune(&self.conn, self.ceiling, &mut Spared::new(no_collections))?;
        }
        Ok(())
    }

    /// Commit the supplied evidence atomically, filling holes without replacing held spans.
    pub(crate) fn write(
        &mut self,
        exchange: &str,
        market: &str,
        covered: &moon_tape_model::coverage::Coverage,
        ticks: &[Tick],
    ) -> anyhow::Result<()> {
        let tx = self.conn.transaction()?;
        let updated_ms = crate::clock::now_unix_ms_i64();
        for &(from, to) in covered.spans() {
            insert_span(
                &tx,
                exchange,
                market,
                from,
                to,
                ticks,
                TileSource::Venue,
                updated_ms,
            )?;
        }
        tx.commit()?;
        self.prune_ceiling()
    }

    /// Decode both persisted tile formats and clip retained evidence to the requested window.
    pub(crate) fn read(
        &self,
        exchange: &str,
        market: &str,
        from: i64,
        to: i64,
    ) -> anyhow::Result<Vec<StoredSpan>> {
        if from > to {
            return Ok(Vec::new());
        }
        let raw = read_raw(&self.conn, exchange, market, from, to)?;
        let (mut spans, broken) = decode_raw(raw, exchange, market);
        for row in broken {
            drop_broken(&self.conn, &row)?;
        }
        for span in &mut spans {
            span.from_ms = span.from_ms.max(from);
            span.to_ms = span.to_ms.min(to);
            span.ticks
                .retain(|tick| (span.from_ms..=span.to_ms).contains(&(tick.time_ms as i64)));
        }
        Ok(spans)
    }
}

impl TradeCache {
    /// Start the worker; it opens the file, runs the schema and the ceiling pass, then serves
    /// the queue. The handle comes back at once.
    ///
    /// Database open and maintenance happen on the cache's own thread. `handle()` is called
    /// from the trade-replay worker, whose queue holds every
    /// other window's candle and tick job, and a ceiling pass over a file this size is a
    /// blocking scan that has no business in front of them. An op queued before the open
    /// finishes simply waits in the channel; a read that waits longer than [`READ_TIMEOUT`]
    /// answers `None`, which costs one fetch and nothing else.
    ///
    /// Returns an error when the path cannot be reserved or the thread cannot be spawned.
    /// An open that fails on the thread
    /// logs once and lets the thread exit, after which every op fails the same way a closed
    /// channel does: reads answer `None`, writes are dropped.
    pub fn open(path: PathBuf) -> std::io::Result<Self> {
        Self::open_sparing(path, no_collections)
    }

    /// [`Self::open`] for the file saved collections are made of: no cleaning of it, the one at
    /// open included, touches a stretch `saved` names, and none runs while `saved` fails.
    pub fn open_sparing(path: PathBuf, saved: SavedStretches) -> std::io::Result<Self> {
        let disk = Some(crate::disk::disk_space as DiskProbe);
        Self::start(path, max_bytes, false, disk, saved)
    }

    /// Open with fixed plentiful headroom while exercising the ordinary disk-budget path.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn open_fixture(path: PathBuf) -> std::io::Result<Self> {
        let disk: Option<DiskProbe> = Some(|_| Some((u64::MAX, u64::MAX)));
        Self::start(path, max_bytes, false, disk, no_collections)
    }

    /// [`Self::open`] for a file with a custom byte ceiling: `ceiling` is asked at open and after every insert, and
    /// `None` keeps everything.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn open_with_ceiling(path: PathBuf, ceiling: fn() -> Option<i64>) -> std::io::Result<Self> {
        Self::start(path, ceiling, false, None, no_collections)
    }

    /// [`Self::open_with_ceiling`] with saved collections in it.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn open_with_ceiling_sparing(
        path: PathBuf,
        ceiling: fn() -> Option<i64>,
        saved: SavedStretches,
    ) -> std::io::Result<Self> {
        Self::start(path, ceiling, false, None, saved)
    }

    /// [`Self::open`] for a file without a byte ceiling that gives room back to the disk on
    /// request ([`Self::evict_oldest`]): the station's tape, kept while the server has space.
    pub fn open_evictable(path: PathBuf) -> std::io::Result<Self> {
        Self::start(path, || None, true, None, no_collections)
    }

    /// The worker behind every constructor; `shrinkable` keeps the file in the mode an eviction
    /// can shrink it in ([`evict::make_shrinkable`]); `disk` enables the terminal's reserve clamp;
    /// `saved` names the stretches no cleaning touches ([`spare`]).
    fn start(
        path: PathBuf,
        ceiling: fn() -> Option<i64>,
        shrinkable: bool,
        disk: Option<DiskProbe>,
        saved: SavedStretches,
    ) -> std::io::Result<Self> {
        let mut lease = PathLease::acquire(&path)?;
        let (tx, rx) = mpsc::sync_channel::<Op>(OP_QUEUE);
        #[cfg(any(test, feature = "test-support"))]
        let clock = crate::clock::frozen_clock();
        std::thread::Builder::new()
            .name("trade-cache".into())
            .spawn(move || {
                #[cfg(any(test, feature = "test-support"))]
                let _clock = crate::clock::freeze_clock(clock);
                let mut conn = match rusqlite::Connection::open(&path) {
                    Ok(c) => c,
                    Err(e) => {
                        log::warn!(target: LOG_TARGET, "trade cache open failed {}: {e}", path.display());
                        return;
                    }
                };
                if let Err(e) = evict::ask_shrinkable(&conn) {
                    log::warn!(target: LOG_TARGET, "trade cache {} may not shrink: {e}", path.display());
                }
                if let Err(e) = initialize_schema(&conn, supported_version) {
                    log::warn!(target: LOG_TARGET, "trade cache schema failed {}: {e}", path.display());
                    return;
                }
                if shrinkable {
                    if let Err(e) = evict::make_shrinkable(&conn) {
                        log::warn!(target: LOG_TARGET, "trade cache {} cannot shrink: {e}", path.display());
                    }
                }
                let mut disk = disk.map(|probe| DiskCeiling::new(path.clone(), probe));
                let count = disk.as_ref().and_then(|_| match held_bytes(&conn) {
                    Ok(held) => Some(held),
                    Err(e) => {
                        log::warn!(target: LOG_TARGET, "trade cache disk count failed {}: {e}", path.display());
                        None
                    }
                });
                let limit = resolved_ceiling(&mut disk, count, ceiling);
                let mut spared = Spared::new(saved);
                let held = match prune(&conn, limit, &mut spared) {
                    Ok(held) => held,
                    Err(e) => {
                        // The ceiling still needs a true count to work from: a zero here would
                        // hold the file's existing bytes exempt for the whole session.
                        log::warn!(target: LOG_TARGET, "trade cache ceiling pass failed {}: {e}", path.display());
                        held_bytes(&conn).unwrap_or(0)
                    }
                };
                crate::sqlite::trace::install_on(&mut conn);
                log::info!(target: LOG_TARGET, "trade cache открыт: {}", path.display());
                run(conn, rx, held, (ceiling, spared), disk, &mut lease);
            })?;
        Ok(Self { tx })
    }

    /// Queue one answered span. A background producer waits for room rather than losing tape;
    /// the worker files only stretches not yet held, so a re-fetch never doubles a print.
    pub fn insert(
        &self,
        exchange: &str,
        market: &str,
        from_ms: i64,
        to_ms: i64,
        ticks: Vec<Tick>,
        source: TileSource,
    ) {
        self.queue(exchange, market, (from_ms, to_ms), ticks, source, false);
    }

    /// Queue one span, saying whether a station answered it.
    fn queue(
        &self,
        exchange: &str,
        market: &str,
        (from_ms, to_ms): (i64, i64),
        ticks: Vec<Tick>,
        source: TileSource,
        station: bool,
    ) {
        if from_ms > to_ms {
            return;
        }
        let _ = self.tx.send(Op::Insert {
            exchange: exchange.to_string(),
            market: market.to_string(),
            from_ms,
            to_ms,
            ticks,
            source,
            station,
        });
    }

    /// Every stored span intersecting `[from_ms, to_ms]`, ascending.
    ///
    /// `None` means the read failed (SQL error, worker gone or busy past [`READ_TIMEOUT`]), which
    /// the caller must not mistake for "nothing stored".
    pub fn read(
        &self,
        exchange: &str,
        market: &str,
        from_ms: i64,
        to_ms: i64,
    ) -> Option<Vec<StoredSpan>> {
        let rx = self.read_start(exchange, market, from_ms, to_ms)?;
        let raw = rx.recv_timeout(READ_TIMEOUT).ok()?.ok()?;
        Some(self.decode_read(raw, exchange, market))
    }

    /// Read a fixture with its own deadline so compatibility checks can wait through repacking.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn read_fixture(
        &self,
        exchange: &str,
        market: &str,
        from_ms: i64,
        to_ms: i64,
        timeout: Duration,
    ) -> anyhow::Result<Vec<StoredSpan>> {
        let rx = self
            .read_start(exchange, market, from_ms, to_ms)
            .ok_or_else(|| anyhow::anyhow!("could not queue trade cache fixture read"))?;
        let raw = rx.recv_timeout(timeout)??;
        Ok(self.decode_read(raw, exchange, market))
    }

    /// Queue a read without blocking the caller if the writer queue is full.
    fn read_start(
        &self,
        exchange: &str,
        market: &str,
        from_ms: i64,
        to_ms: i64,
    ) -> Option<mpsc::Receiver<rusqlite::Result<Vec<RawSpan>>>> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .try_send(Op::Read {
                exchange: exchange.to_string(),
                market: market.to_string(),
                from_ms,
                to_ms,
                reply,
            })
            .ok()?;
        Some(rx)
    }

    /// Decode off the writer thread and queue cleanup of rows with broken payloads.
    fn decode_read(&self, raw: Vec<RawSpan>, exchange: &str, market: &str) -> Vec<StoredSpan> {
        let (spans, broken) = decode_raw(raw, exchange, market);
        for row in broken {
            let _ = self.tx.send(Op::DropBroken { row });
        }
        spans
    }

    /// The bounds `(from_ms, to_ms)` of every stored span of a market intersecting
    /// `[from_ms, to_ms]`, ascending — whether a stretch is held, answered off the span table's
    /// own columns, without unpacking a print. For a caller deciding what is worth asking the
    /// venue for over thousands of trades at once, where reading the prints themselves would
    /// cost as much as the fetch it is trying to spare.
    ///
    /// `None` means the read did not happen (worker gone or busy past [`READ_TIMEOUT`]) or
    /// failed; the caller must not mistake it for "nothing stored".
    pub fn held_spans(
        &self,
        exchange: &str,
        market: &str,
        from_ms: i64,
        to_ms: i64,
    ) -> Option<Vec<(i64, i64)>> {
        self.held_spans_start(exchange, market, from_ms, to_ms)
            .recv_timeout(READ_TIMEOUT)
            .ok()?
            .ok()
    }

    /// Queue a coverage read; a background recorder waits for room instead of losing the answer.
    pub fn held_spans_start(
        &self,
        exchange: &str,
        market: &str,
        from_ms: i64,
        to_ms: i64,
    ) -> mpsc::Receiver<rusqlite::Result<Vec<(i64, i64)>>> {
        let (reply, rx) = mpsc::channel();
        let _ = self.tx.send(Op::Spans {
            exchange: exchange.to_string(),
            market: market.to_string(),
            from_ms,
            to_ms,
            reply,
        });
        rx
    }

    /// Drop the spans written longest ago until `bytes` packed bytes are gone, and give the pages
    /// back to the disk — for a file opened with [`Self::open_evictable`]; another file keeps its
    /// length. A background caller waits for queue room; the worker logs what it freed.
    pub fn evict_oldest(&self, bytes: i64) {
        if bytes > 0 {
            let _ = self.tx.send(Op::Evict { bytes });
        }
    }

    /// The file's markets and time range — see [`Inventory`].
    ///
    /// Waits for the worker up to [`MAINTENANCE_TIMEOUT`]; `None` means the worker is gone or
    /// did not answer in time, `Some(Err)` that the read itself failed.
    pub fn inventory(&self) -> Option<rusqlite::Result<Inventory>> {
        waited(&self.inventory_start()).ok()
    }

    /// Queue inventory without blocking the recorder on a maintenance operation.
    pub fn inventory_start(&self) -> mpsc::Receiver<rusqlite::Result<Inventory>> {
        let (reply, rx) = mpsc::channel();
        let _ = self.tx.send(Op::Inventory { reply });
        rx
    }

    /// The unbroken stretches the file holds of every market: its spans, those that touch or
    /// overlap joined ([`Coverage::add`](moon_tape_model::coverage::Coverage::add)). Reads no
    /// print, and no row either.
    ///
    /// Waits as [`Self::inventory`] does, and answers `None` and `Some(Err)` as it does.
    pub fn coverage(&self) -> Option<rusqlite::Result<KeepMap>> {
        let (reply, rx) = mpsc::channel();
        self.tx.send(Op::Coverage { reply }).ok()?;
        waited(&rx).ok()
    }

    /// Queue a delete and compaction; disconnection means the worker is gone.
    ///
    /// On a file that gives pages back both go in parts, with other calls served in between. A
    /// stretch one of them files into or reads is judged before it is served, so it finds the file as
    /// the trim will leave it; a read of more than a day is not, nor is a list of the whole
    /// ([`Self::coverage`]).
    /// An error may come after some parts are committed, and says so.
    pub fn trim_start(
        &self,
        keep: Arc<KeepMap>,
        compact: Compact,
        progress: Option<Arc<TrimProgress>>,
    ) -> mpsc::Receiver<rusqlite::Result<TrimOutcome>> {
        self.clean_start(keep, i64::MAX, compact, progress)
    }

    /// [`Self::trim_start`] over the rows filed by a moment: what was filed later is newer than the
    /// caller's idea of who needs it, and stays.
    pub fn clean_start(
        &self,
        keep: Arc<KeepMap>,
        filed_until_ms: i64,
        compact: Compact,
        progress: Option<Arc<TrimProgress>>,
    ) -> mpsc::Receiver<rusqlite::Result<TrimOutcome>> {
        let (reply, rx) = mpsc::channel();
        let _ = self.tx.send(Op::TrimStart {
            keep,
            filed_until_ms,
            compact,
            progress,
            reply,
        });
        rx
    }

    /// Compact on the writer's connection, preserving every queued live write: in steps between
    /// them where the file gives pages back, by one rewrite of it, which turns it into such a file,
    /// where it does not.
    /// A timeout leaves the queued operation running; disconnection means the worker is gone.
    pub fn compact_full(&self) -> Result<Result<(), CompactFail>, mpsc::RecvTimeoutError> {
        self.compact_full_with_timeout(MAINTENANCE_TIMEOUT)
    }

    /// Wait for queued compaction with an explicit deadline, including short test deadlines.
    fn compact_full_with_timeout(
        &self,
        timeout: Duration,
    ) -> Result<Result<(), CompactFail>, mpsc::RecvTimeoutError> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .try_send(Op::CompactFull { reply })
            .map_err(|error| match error {
                mpsc::TrySendError::Full(_) => mpsc::RecvTimeoutError::Timeout,
                mpsc::TrySendError::Disconnected(_) => mpsc::RecvTimeoutError::Disconnected,
            })?;
        rx.recv_timeout(timeout)
    }

    /// Clip spans and compact the file, waiting for the worker.
    pub fn trim(&self, keep: Arc<KeepMap>) -> Option<rusqlite::Result<TrimReport>> {
        self.trim_start(keep, Compact::Full, None)
            .recv_timeout(MAINTENANCE_TIMEOUT)
            .ok()
            .map(|r| {
                r.map(|outcome| {
                    if let Err(failure) = outcome.compacted {
                        log::warn!(target: LOG_TARGET, "trade cache compaction after trim failed: {failure:?}");
                    }
                    outcome.report
                })
            })
    }

    /// Wait up to `timeout` for preceding writes. The first unreported insert failure is returned
    /// once across all handles. If the reply times out, the failure remains for the next sync.
    pub fn sync(&self, timeout: Duration) -> Result<(), TradeSyncError> {
        // A send succeeds only when the caller receives the result, even at the deadline.
        let (reply, rx) = mpsc::sync_channel(0);
        let deadline = Instant::now() + timeout;
        let mut op = Op::Sync { reply };
        loop {
            match self.tx.try_send(op) {
                Ok(()) => {
                    return rx
                        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        .map_err(|error| match error {
                            mpsc::RecvTimeoutError::Timeout => TradeSyncError::TimedOut,
                            mpsc::RecvTimeoutError::Disconnected => TradeSyncError::Disconnected,
                        })?;
                }
                Err(mpsc::TrySendError::Disconnected(_)) => {
                    return Err(TradeSyncError::Disconnected);
                }
                Err(mpsc::TrySendError::Full(returned)) => {
                    op = returned;
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(TradeSyncError::TimedOut);
                    }
                    std::thread::park_timeout(remaining.min(Duration::from_millis(5)));
                }
            }
        }
    }

    /// Wait for queued fixture writes and close the database before enumerating its files.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn close_fixture(self, timeout: Duration) -> anyhow::Result<()> {
        let (reply, closed) = mpsc::channel();
        anyhow::ensure!(
            self.tx.send(Op::CloseFixture { reply }).is_ok(),
            "trade fixture writer disconnected"
        );
        closed.recv_timeout(timeout)?;
        Ok(())
    }

    /// Hold every cleaning of the file off until the returned value is dropped.
    ///
    /// For an insertion of tapes that belong to a collection saved only after their prints: between
    /// the two writes nothing claims them, and the retention or the ceiling would take them, the
    /// ceiling on the very next insert. Taken first, before the caller asks what is already held,
    /// and dropped once the collection is saved; dropped without one, its prints are anybody's.
    ///
    /// The hold takes its place in the queue: a cleaning asked for earlier ends, or stops where it
    /// stands, before anything the caller reads or writes after this call; one asked for later is
    /// refused, not postponed. The
    /// ceiling is not kept meanwhile either, so the caller looks at the free space itself.
    ///
    /// Waits for room in the queue, like [`Self::insert`]: off the UI thread only.
    pub fn hold_cleaning(&self) -> CleaningHold {
        let (hold, seen) = CleaningHold::new();
        let _ = self.tx.send(Op::HoldCleaning(seen));
        hold
    }

    /// Keep a reservation alive through the existing queue barrier, including writer failures.
    #[doc(hidden)]
    pub fn release_after_writes(&self, reservation: impl Send + 'static) {
        let _ = self.tx.send(Op::ReleaseAfterWrites(Box::new(reservation)));
    }
}

/// Check the headless layout again before applying archive schema changes.
fn init_schema(conn: &rusqlite::Connection) -> rusqlite::Result<()> {
    initialize_schema(conn, validated_version)
}

/// Open both archive layouts with the caller's ownership policy before touching payload tables.
fn initialize_schema(
    conn: &rusqlite::Connection,
    check_version: fn(&rusqlite::Connection) -> rusqlite::Result<i32>,
) -> rusqlite::Result<()> {
    check_version(conn)?;
    crate::sqlite::wal::enable(conn)?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    let conn = &tx;
    let version = check_version(conn)?;
    if version != SCHEMA_VERSION {
        if version != 0 {
            log::info!(target: LOG_TARGET, "trade cache: layout {version} → {SCHEMA_VERSION}, resetting spans");
        }
        conn.execute_batch("DROP TABLE IF EXISTS spans; DROP TABLE IF EXISTS packs;")?;
    }
    // A first open of a large file builds the indexes; say how long that took, once.
    let indexes_held: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name IN
         ('spans_updated', 'spans_market_to', 'spans_weight',
          'packs_updated', 'packs_market_to', 'packs_weight')",
        [],
        |r| r.get(0),
    )?;
    let started = std::time::Instant::now();
    // `spans` stays created: an older build opening this file expects it (module header).
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS spans(
            exchange TEXT NOT NULL,
            market TEXT NOT NULL,
            from_ms INTEGER NOT NULL,
            to_ms INTEGER NOT NULL,
            ticks BLOB NOT NULL,
            source INTEGER NOT NULL,
            updated_ms INTEGER NOT NULL,
            PRIMARY KEY(exchange, market, from_ms)
        );
        CREATE INDEX IF NOT EXISTS spans_updated ON spans(updated_ms);
        CREATE INDEX IF NOT EXISTS spans_market_to ON spans(exchange, market, to_ms);
        CREATE INDEX IF NOT EXISTS spans_weight
            ON spans(exchange, market, from_ms, to_ms, LENGTH(ticks), updated_ms);
        CREATE TABLE IF NOT EXISTS packs(
            exchange TEXT NOT NULL,
            market TEXT NOT NULL,
            from_ms INTEGER NOT NULL,
            to_ms INTEGER NOT NULL,
            ticks BLOB NOT NULL,
            prints INTEGER NOT NULL,
            source INTEGER NOT NULL,
            updated_ms INTEGER NOT NULL,
            PRIMARY KEY(exchange, market, from_ms)
        );
        CREATE INDEX IF NOT EXISTS packs_updated ON packs(updated_ms);
        CREATE INDEX IF NOT EXISTS packs_market_to ON packs(exchange, market, to_ms);
        CREATE INDEX IF NOT EXISTS packs_weight
            ON packs(exchange, market, from_ms, to_ms, LENGTH(ticks), prints, updated_ms);",
    )?;
    if indexes_held < 6 {
        log::info!(
            target: LOG_TARGET,
            "trade cache: indexes built in {} ms",
            started.elapsed().as_millis()
        );
    }
    conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    repair_gate_futures_offset_walks(conn)?;
    tx.commit()
}

/// The application owns this path and can reset older payloads, but cannot open a newer layout.
fn supported_version(conn: &rusqlite::Connection) -> rusqlite::Result<i32> {
    let version: i32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version > SCHEMA_VERSION {
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_NOTADB),
            Some(format!(
                "refused trade store version {version} (maximum supported version {SCHEMA_VERSION})"
            )),
        ));
    }
    Ok(version)
}

/// Verify that a caller-provided headless database belongs to the trade store before resetting it.
fn validated_version(conn: &rusqlite::Connection) -> rusqlite::Result<i32> {
    let version = supported_version(conn)?;
    let foreign = || {
        rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_NOTADB),
            Some(format!(
                "unrecognized trade store schema (version {version})"
            )),
        )
    };
    if version < 0 {
        return Err(foreign());
    }
    let mut statement = conn.prepare(
        "SELECT name, type FROM sqlite_schema WHERE type IN ('table', 'view', 'trigger')
         AND name NOT GLOB 'sqlite_*'",
    )?;
    let mut rows = statement.query([])?;
    let mut has_spans = false;
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let kind: String = row.get(1)?;
        if kind != "table" || !trade_table_matches(conn, &name, version)? {
            return Err(foreign());
        }
        has_spans |= name == "spans";
    }
    if version == SCHEMA_VERSION && !has_spans {
        return Err(foreign());
    }
    Ok(version)
}

/// Check column names, declared types and key order against the layouts the worker can own.
fn trade_table_matches(
    conn: &rusqlite::Connection,
    table: &str,
    version: i32,
) -> rusqlite::Result<bool> {
    const KEY: &[(&str, &str, i64)] = &[
        ("exchange", "TEXT", 1),
        ("market", "TEXT", 2),
        ("from_ms", "INTEGER", 3),
        ("to_ms", "INTEGER", 0),
        ("ticks", "BLOB", 0),
    ];
    const STAMP: (&str, &str, i64) = ("updated_ms", "INTEGER", 0);
    const SOURCE: (&str, &str, i64) = ("source", "INTEGER", 0);
    let expected = match table {
        "spans" => [KEY, &[SOURCE, STAMP]].concat(),
        "packs" => [KEY, &[("prints", "INTEGER", 0), SOURCE, STAMP]].concat(),
        "repairs" => vec![("name", "TEXT", 1), ("spans_dropped", "INTEGER", 0)],
        _ => return Ok(false),
    };
    let mut statement = conn.prepare(
        "SELECT name, upper(type), pk, hidden FROM pragma_table_xinfo(?1, 'main') ORDER BY cid",
    )?;
    let actual = statement
        .query_map([table], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let actual = actual
        .iter()
        .map(|(name, ty, pk, hidden)| (name.as_str(), ty.as_str(), *pk, *hidden));
    if table == "spans" && version != SCHEMA_VERSION && expected.len() == actual.len() + 1 {
        return Ok(actual.eq(KEY
            .iter()
            .copied()
            .chain([STAMP])
            .map(|(name, ty, pk)| (name, ty, pk, 0))));
    }
    Ok(actual.eq(expected
        .iter()
        .copied()
        .map(|(name, ty, pk)| (name, ty, pk, 0))))
}

/// The one-off repair recorded in the file so it runs once: `(name, spans dropped)`.
const REPAIR_GATE_FUTURES_OFFSET: &str = "gate-futures-offset-pager";

/// Drop every VENUE span of a Gate futures market filed before 2026-09-21, once per file.
///
/// Those spans were walked by the endpoint's `offset`, which is not a cursor — under
/// back-to-back requests the venue answered the same page twice and skipped the next — so the
/// file holds them with prints repeated up to nine times and holes of half a minute inside a
/// stretch it calls covered (GSTOCKBSC_USDT, 2026-09-21: 985 rows, 459 distinct, no print
/// between +0.06 s and +29.9 s of a trade the venue serves 11 prints for within 2 s of the
/// close). Covered is final for the walk, so the only way to a whole tape is to forget them
/// and let the next request walk them again by time ([`crate::fetch::rest::TradeCursor::Before`]).
/// The route documents no retention, and a three-day-old window came back whole.
///
/// The market's venue is read off the span's exchange key (`<ordinal>:<dex>`, the ordinal a
/// core reports for its platform); a key that names no known ordinal is left alone. Core
/// spans (source 1) are the core's own ring and never wrong this way.
fn repair_gate_futures_offset_walks(conn: &rusqlite::Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS repairs(name TEXT PRIMARY KEY, spans_dropped INTEGER NOT NULL);",
    )?;
    let done: bool = conn.query_row(
        "SELECT COUNT(*) FROM repairs WHERE name = ?1",
        [REPAIR_GATE_FUTURES_OFFSET],
        |r| r.get::<_, i64>(0),
    )? > 0;
    if done {
        return Ok(());
    }
    let mut dropped = 0i64;
    for table in Table::ALL {
        let keys: Vec<String> = conn
            .prepare(&format!(
                "SELECT DISTINCT exchange FROM {} WHERE source = ?1",
                table.name()
            ))?
            .query_map([TileSource::Venue.code()], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        for key in keys.iter().filter(|k| exchange_key_is_gate_futures(k)) {
            dropped += conn.execute(
                &format!(
                    "DELETE FROM {} WHERE exchange = ?1 AND source = ?2",
                    table.name()
                ),
                rusqlite::params![key, TileSource::Venue.code()],
            )? as i64;
        }
    }
    conn.execute(
        "INSERT INTO repairs(name, spans_dropped) VALUES(?1, ?2)",
        rusqlite::params![REPAIR_GATE_FUTURES_OFFSET, dropped],
    )?;
    if dropped > 0 {
        log::info!(
            target: LOG_TARGET,
            "trade cache: {dropped} Gate futures span(s) walked by offset dropped, to be fetched again by time"
        );
    }
    Ok(())
}

/// Whether an exchange key (`<ordinal>:<dex>`) names a Gate futures platform.
fn exchange_key_is_gate_futures(key: &str) -> bool {
    key.split(':')
        .next()
        .and_then(|ordinal| ordinal.parse::<u8>().ok())
        .and_then(crate::venue::venue)
        .is_some_and(|v| {
            v.brand == crate::venue::Brand::Gate && v.kind == crate::venue::MarketKind::Futures
        })
}

/// Packed bytes the file holds, re-counted from both tables off their weights indexes ([`weigh`]).
fn held_bytes(conn: &rusqlite::Connection) -> rusqlite::Result<i64> {
    conn.query_row(HELD_BYTES_SQL, [], |r| r.get(0))
}

/// [`held_bytes`]' read, shared with its query-plan regression test.
const HELD_BYTES_SQL: &str =
    "SELECT (SELECT COALESCE(SUM(LENGTH(ticks)), 0) FROM spans INDEXED BY spans_weight)
          + (SELECT COALESCE(SUM(LENGTH(ticks)), 0) FROM packs INDEXED BY packs_weight)";

/// The open-time pass: the spans written longest ago go until the file fits under the byte
/// ceiling — and nothing else. No age limit: a span nobody opened for a year is still the only
/// copy of those prints (see the module header), and a reader who wants the file smaller has the
/// ceiling for it.
///
/// Victim deletes commit in bounded chunks; eviction supplies its own transaction separately.
///
/// Returns:
///     The packed bytes the file holds afterwards, for the worker to carry forward.
fn prune(
    conn: &rusqlite::Connection,
    ceiling: Option<i64>,
    spared: &mut Spared,
) -> rusqlite::Result<i64> {
    let held = held_bytes(conn)?;
    trim_in_chunks(conn, held, ceiling, spared)
}

/// Bounds WAL growth and reader snapshot age per standalone trim transaction.
const TRIM_CHUNK: usize = 64;

/// Trims standalone callers in committed chunks, preserving oldest-first order across commits.
///
/// Args:
///     conn: A connection outside a transaction.
///     held: Packed bytes currently held.
///     ceiling: Packed bytes allowed, or `None` to keep everything.
///     spared: What stays whatever the ceiling says, asked only once it is exceeded.
/// Returns:
///     Held bytes after meeting the ceiling or exhausting progress.
/// Errors:
///     A SQLite failure rolls back the current chunk; earlier committed chunks remain removed.
fn trim_in_chunks(
    conn: &rusqlite::Connection,
    mut held: i64,
    ceiling: Option<i64>,
    spared: &mut Spared,
) -> rusqlite::Result<i64> {
    let Some(limit) = ceiling.filter(|&limit| held > limit) else {
        return Ok(held);
    };
    let Some(kept) = spared.for_ceiling() else {
        return Ok(held);
    };
    while held > limit {
        let tx = conn.unchecked_transaction()?;
        let mut gone = Vec::new();
        let after = trim_to_ceiling(&tx, held, ceiling, Some(TRIM_CHUNK), &kept, &mut gone)?;
        tx.commit()?;
        filed::note_gone(gone);
        if after == held {
            break;
        }
        held = after;
    }
    spared.note_ceiling(held, limit, &kept);
    Ok(held)
}

/// A row the ceiling may delete.
struct Victim {
    rowid: i64,
    bytes: i64,
    updated_ms: i64,
    is: Gone,
}

/// The next row of [`Table::oldest_sql`] that holds nothing of `kept`.
fn next_victim(rows: &mut rusqlite::Rows<'_>, kept: &KeepMap) -> rusqlite::Result<Option<Victim>> {
    while let Some(row) = rows.next()? {
        let (key, from_ms, to_ms) = ((row.get(3)?, row.get(4)?), row.get(5)?, row.get(6)?);
        if !(kept.get(&key)).is_some_and(|held| reaches(held, (from_ms, to_ms))) {
            let (exchange, market) = key;
            return Ok(Some(Victim {
                rowid: row.get(0)?,
                bytes: row.get(1)?,
                updated_ms: row.get(2)?,
                is: Gone {
                    exchange,
                    market,
                    from_ms,
                    to_ms,
                },
            }));
        }
    }
    Ok(None)
}

/// Drop the spans written longest ago until `held` fits under `ceiling` or the victim limit is met.
///
/// "Written", not "used": `updated_ms` is set by [`insert_span`] alone, a read leaves it as it
/// was, so the order is the order the prints were filed in — the oldest trades' prints go first.
///
/// The worker supplies the cap clamped by its cached probe-time disk budget; custom callers
/// supply their own packed limit without probing the filesystem.
/// This function never opens a transaction: standalone callers and eviction each own theirs.
/// Cached statements are dropped before returning so their caller can commit.
///
/// Args:
///     conn: The open connection.
///     held: Packed bytes the file holds now.
///     ceiling: Packed bytes allowed, or `None` for no ceiling.
///     max_victims: Maximum rows deleted by this call, or `None` for no chunk limit.
///     kept: Stretches to spare; a row that reaches into one stays whole.
///     gone: Takes what went; told on ([`filed::note_gone`]) once the caller has committed it.
///
/// Returns:
///     Packed bytes held afterwards.
/// Errors:
///     A SQLite query or delete failure; rollback belongs to the caller's transaction.
fn trim_to_ceiling(
    conn: &rusqlite::Connection,
    mut held: i64,
    ceiling: Option<i64>,
    max_victims: Option<usize>,
    kept: &KeepMap,
    gone: &mut Vec<Gone>,
) -> rusqlite::Result<i64> {
    let Some(ceiling) = ceiling else {
        return Ok(held);
    };
    if held <= ceiling {
        return Ok(held);
    }
    let mut victims: Vec<(Table, i64)> = Vec::new();
    {
        // Both tables are walked oldest first side by side, and the older of the two heads goes:
        // one span at a time, since the excess is usually one wide harvest, and a batch would take
        // a fresh neighbour down with it. Named before any goes, so a walk past many spared rows
        // is made once a call and not once a victim.
        let mut statements = [
            conn.prepare_cached(Table::Legacy.oldest_sql())?,
            conn.prepare_cached(Table::Packs.oldest_sql())?,
        ];
        let [legacy, packs] = &mut statements;
        let mut walks = [legacy.query([])?, packs.query([])?];
        let mut heads = [None, None];
        for (head, rows) in heads.iter_mut().zip(&mut walks) {
            *head = next_victim(rows, kept)?;
        }
        while held > ceiling && max_victims.is_none_or(|limit| victims.len() < limit) {
            let at = match &heads {
                [Some(legacy), Some(packed)] => usize::from(packed.updated_ms < legacy.updated_ms),
                [Some(_), None] => 0,
                [None, Some(_)] => 1,
                [None, None] => break,
            };
            let next = next_victim(&mut walks[at], kept)?;
            if let Some(victim) = std::mem::replace(&mut heads[at], next) {
                held -= victim.bytes;
                victims.push((Table::ALL[at], victim.rowid));
                gone.push(victim.is);
            }
        }
    }
    for (table, rowid) in victims {
        conn.prepare_cached(table.delete_sql())?.execute([rowid])?;
    }
    Ok(held)
}

/// Work on the file in bounded steps that still owes its caller a reply.
enum PendingCompact {
    Trim(TrimJob),
    /// The daily compaction.
    Daily(mpsc::Sender<Result<(), CompactFail>>),
}

/// A trim that deletes a part, gives its pages back, and goes on to the next.
struct TrimJob {
    walk: trim::Walk,
    /// What the caller keeps, and that with what was spared as of the last part.
    keep: Arc<KeepMap>,
    spared: Arc<KeepMap>,
    progress: Option<Arc<TrimProgress>>,
    started: Instant,
    before: u64,
    reply: mpsc::Sender<rusqlite::Result<TrimOutcome>>,
}

impl TrimJob {
    /// Delete the next part. What is spared is asked for anew: a collection may have been saved
    /// since the last one, and an insertion that began since stops the trim where it stands.
    fn delete_part(
        &mut self,
        conn: &rusqlite::Connection,
        held: &mut i64,
        spared: &mut Spared,
    ) -> rusqlite::Result<()> {
        self.spared = spared.join(Arc::clone(&self.keep))?;
        let progress = self.progress.as_deref();
        *held -= (self.walk).clip(conn, &self.spared, trim::PART_BYTES, progress)?;
        if self.walk.is_over() {
            log_trimmed(&self.walk.report, self.started);
        }
        Ok(())
    }

    /// Delete what is to go of the stretch a queued operation is about, before it is served
    /// ([`trim::Walk::condemned`]), with what is spared asked for anew as for any deletion.
    ///
    /// Errors:
    ///     Also an insertion for a collection that begins: it ends the trim, however soon it is over
    ///     itself, so nothing it looked at goes.
    fn make_way(
        &mut self,
        conn: &rusqlite::Connection,
        op: &Op,
        held: &mut i64,
        spared: &mut Spared,
    ) -> rusqlite::Result<()> {
        if matches!(op, Op::HoldCleaning(_)) && !self.walk.is_over() {
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ABORT),
                Some(spare::HELD_OFF.into()),
            ));
        }
        let Some((exchange, market, span)) = op.stretch() else {
            return Ok(());
        };
        let rows = (self.walk).condemned(conn, &self.spared, (exchange, market), span)?;
        if rows.is_empty() {
            return Ok(());
        }
        self.spared = spared.join(Arc::clone(&self.keep))?;
        let progress = self.progress.as_deref();
        *held -= (self.walk).clip_ahead(conn, &self.spared, rows, progress)?;
        Ok(())
    }

    /// The deletion of a part failed: tell what went before it, which stays gone.
    fn fail(self, error: rusqlite::Error) {
        let gone = self.walk.report.bytes_dropped;
        let error = if gone == 0 {
            error
        } else {
            rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ABORT),
                Some(format!("stopped, {gone} packed bytes are gone: {error}")),
            )
        };
        let _ = self.reply.send(Err(error));
    }
}

/// A read of a longer stretch than this is a listing of what there is, of a whole market as a rule,
/// and nobody files a trade's tape by it. It is answered as the file stands: judging a market whole
/// for each would hold the queue up, and whoever keeps a list hears what went ([`let_go_since`]).
const LISTING_MS: i64 = 24 * 60 * 60_000;

impl Op {
    /// The market and the stretch it files, or reads to decide on one.
    fn stretch(&self) -> Option<(&str, &str, (i64, i64))> {
        match self {
            Self::Insert {
                exchange,
                market,
                from_ms,
                to_ms,
                ..
            } => Some((exchange, market, (*from_ms, *to_ms))),
            Self::Read {
                exchange,
                market,
                from_ms,
                to_ms,
                ..
            }
            | Self::Spans {
                exchange,
                market,
                from_ms,
                to_ms,
                ..
            } => (to_ms.saturating_sub(*from_ms) <= LISTING_MS).then_some((
                exchange,
                market,
                (*from_ms, *to_ms),
            )),
            Self::Add(job) => job.stretch(),
            _ => None,
        }
    }
}

impl PendingCompact {
    /// Let a queued operation find the file as the trim will leave it; `None` when that failed, and
    /// the caller of the trim is told.
    fn make_way(
        self,
        conn: &rusqlite::Connection,
        op: &Op,
        held: &mut i64,
        spared: &mut Spared,
    ) -> Option<Self> {
        let Self::Trim(mut job) = self else {
            return Some(self);
        };
        match job.make_way(conn, op, held, spared) {
            Ok(()) => Some(Self::Trim(job)),
            Err(error) => {
                job.fail(error);
                None
            }
        }
    }

    /// Whether rows are still to go.
    fn is_deleting(&self) -> bool {
        matches!(self, Self::Trim(job) if !job.walk.is_over())
    }

    /// Give a bounded batch of pages back, or delete the next part once there are none; reply when
    /// both are done, retaining ownership until then.
    fn step(
        self,
        conn: &rusqlite::Connection,
        held: &mut i64,
        spared: &mut Spared,
    ) -> Option<Self> {
        let compacted = match trim::compact_step(conn) {
            Ok(0) => Ok(()),
            Ok(_) => return Some(self),
            Err(failure) => Err(failure),
        };
        match self {
            // A part that could not be handed back yet does not stop the deletion: the last step
            // takes whatever is left, and its failure is the one that is told.
            Self::Trim(mut job) if !job.walk.is_over() => {
                match job.delete_part(conn, held, spared) {
                    Ok(()) => return Some(Self::Trim(job)),
                    Err(error) => job.fail(error),
                }
            }
            Self::Trim(job) => {
                let _ = job.reply.send(Ok(TrimOutcome {
                    report: job.walk.report,
                    compacted,
                    bytes_before: job.before,
                    bytes_after: trim::disk_bytes(conn),
                }));
            }
            Self::Daily(reply) => {
                let _ = reply.send(compacted);
            }
        }
        None
    }
}

/// Resolve the packed cap once for opening and both queue-serving paths.
fn resolved_ceiling(
    disk: &mut Option<DiskCeiling>,
    held: Option<i64>,
    ceiling: fn() -> Option<i64>,
) -> Option<i64> {
    match (disk.as_mut(), held) {
        (Some(disk), Some(held)) => disk.limit(held, ceiling()),
        _ => ceiling(),
    }
}

/// Outcomes that the queue worker must carry forward between operations.
enum Served {
    Done,
    Compact(Option<PendingCompact>),
    InsertFailed(rusqlite::Error),
    Sync(mpsc::SyncSender<Result<(), TradeSyncError>>),
}

impl Served {
    /// Keep the first rejection until a caller receives it and return any compaction to resume.
    fn finish(self, insert_failure: &mut Option<rusqlite::Error>) -> Option<PendingCompact> {
        match self {
            Self::Done => {}
            Self::Compact(pending) => return pending,
            Self::InsertFailed(error) => {
                insert_failure.get_or_insert(error);
            }
            Self::Sync(reply) => {
                let result = insert_failure
                    .take()
                    .map_or(Ok(()), |error| Err(TradeSyncError::InsertFailed(error)));
                if let Err(mpsc::SendError(Err(TradeSyncError::InsertFailed(error)))) =
                    reply.send(result)
                {
                    *insert_failure = Some(error);
                }
            }
        }
        None
    }
}

/// Serve queued operations between bounded repacking and incremental-compaction batches.
fn run(
    conn: rusqlite::Connection,
    rx: mpsc::Receiver<Op>,
    mut held: i64,
    (ceiling, mut spared): (fn() -> Option<i64>, Spared),
    mut disk: Option<DiskCeiling>,
    _lease: &mut Option<PathLease>,
) {
    let mut compacting: Option<PendingCompact> = None;
    let mut insert_failure = None;
    let mut deferred = std::collections::VecDeque::new();
    let mut repack = match legacy_rows_left(&conn) {
        Ok(true) => Some(RepackTally::start()),
        Ok(false) => None,
        Err(e) => {
            log::warn!(target: LOG_TARGET, "trade cache: legacy table unreadable, not repacked: {e}");
            None
        }
    };
    loop {
        if let Some(pending) = compacting.take() {
            let mut pending = Some(pending);
            // One queued live op interleaves with every bounded vacuum step.
            match rx.try_recv() {
                #[cfg(feature = "test-support")]
                Ok(op @ Op::CloseFixture { .. }) => deferred.push_back(op),
                Ok(op @ (Op::TrimStart { .. } | Op::CompactFull { .. })) => {
                    deferred.push_back(op);
                }
                Ok(op) => {
                    pending = pending.and_then(|p| p.make_way(&conn, &op, &mut held, &mut spared));
                    // The ceiling waits for the end of a deletion, whose rows still count: it would
                    // let the oldest tapes of trades go to make a room that is being made.
                    let waits = matches!(op, Op::Insert { .. })
                        && pending.as_ref().is_some_and(PendingCompact::is_deleting);
                    let snapshot = held;
                    serve(&conn, op, &mut held, &mut spared, || {
                        if waits {
                            return None;
                        }
                        resolved_ceiling(&mut disk, Some(snapshot), ceiling)
                    })
                    .finish(&mut insert_failure);
                }
                Err(mpsc::TryRecvError::Disconnected) => return,
                Err(mpsc::TryRecvError::Empty) => {}
            }
            compacting = pending.and_then(|p| p.step(&conn, &mut held, &mut spared));
            continue;
        }
        let op = if let Some(op) = deferred.pop_front() {
            op
        } else if let Some(tally) = repack.as_mut() {
            match rx.try_recv() {
                Ok(op) => op,
                Err(mpsc::TryRecvError::Empty) => {
                    if !tally.step(&conn, &mut held) {
                        repack = None;
                    }
                    continue;
                }
                Err(mpsc::TryRecvError::Disconnected) => return,
            }
        } else {
            match rx.recv() {
                Ok(op) => op,
                Err(_) => return,
            }
        };
        #[cfg(feature = "test-support")]
        if let Op::CloseFixture { reply } = op {
            drop(conn);
            drop(_lease.take());
            let _ = reply.send(());
            return;
        }
        let op = batch_inserts(op, &rx, &mut deferred);
        let snapshot = held;
        compacting = serve(&conn, op, &mut held, &mut spared, || {
            resolved_ceiling(&mut disk, Some(snapshot), ceiling)
        })
        .finish(&mut insert_failure);
    }
}

/// Largest insert drain committed by one worker wake; a read never waits behind an unbounded batch.
const INSERT_BATCH: usize = 256;

/// Collect only consecutive inserts, leaving the first other operation ahead of later queue items.
fn batch_inserts(
    first: Op,
    rx: &mpsc::Receiver<Op>,
    deferred: &mut std::collections::VecDeque<Op>,
) -> Op {
    if !matches!(first, Op::Insert { .. }) {
        return first;
    }
    let mut ops = vec![first];
    while ops.len() < INSERT_BATCH {
        match rx.try_recv() {
            Ok(op @ Op::Insert { .. }) => ops.push(op),
            Ok(op) => {
                deferred.push_back(op);
                break;
            }
            Err(mpsc::TryRecvError::Empty | mpsc::TryRecvError::Disconnected) => break,
        }
    }
    if ops.len() == 1 {
        ops.pop().expect("one insert")
    } else {
        Op::InsertBatch(ops)
    }
}

/// Serve an op with its cap resolver, committing post-insert ceiling deletes in bounded chunks.
fn serve(
    conn: &rusqlite::Connection,
    op: Op,
    held: &mut i64,
    spared: &mut Spared,
    mut ceiling: impl FnMut() -> Option<i64>,
) -> Served {
    match op {
        op @ Op::Insert { .. } => {
            let limit = ceiling();
            if let Err(error) = serve_insert(conn, op, held, limit, spared) {
                return Served::InsertFailed(error);
            }
        }
        Op::InsertBatch(ops) => {
            let now = crate::clock::now_unix_ms_i64();
            let res = conn.unchecked_transaction().and_then(|tx| {
                let mut batch_held = *held;
                let mut written = Vec::with_capacity(ops.len());
                // Asked once a batch, and only by one that goes over.
                let mut kept: Option<Option<KeepMap>> = None;
                let mut gone = Vec::new();
                for op in &ops {
                    let Op::Insert {
                        exchange,
                        market,
                        from_ms,
                        to_ms,
                        ticks,
                        source,
                        ..
                    } = op
                    else {
                        unreachable!("insert batch contains only inserts")
                    };
                    let limit = ceiling();
                    let wrote =
                        insert_span(&tx, exchange, market, *from_ms, *to_ms, ticks, *source, now)?;
                    written.push(wrote);
                    batch_held += wrote;
                    // Per-insert eviction order matches independent commits; a later overlap must
                    // see the same gaps instead of reviving a span that batch-end trimming removed.
                    let Some(limit) = limit.filter(|&limit| batch_held > limit) else {
                        continue;
                    };
                    let kept = kept.get_or_insert_with(|| spared.for_ceiling());
                    let Some(kept) = kept.as_ref() else {
                        continue;
                    };
                    loop {
                        let max = Some(TRIM_CHUNK);
                        let limit = Some(limit);
                        let after = trim_to_ceiling(&tx, batch_held, limit, max, kept, &mut gone)?;
                        if after == batch_held {
                            break;
                        }
                        batch_held = after;
                    }
                    spared.note_ceiling(batch_held, limit, kept);
                }
                tx.commit()?;
                filed::note_gone(gone);
                Ok((written, batch_held))
            });
            match res {
                Ok((written, batch_held)) => {
                    *held = batch_held;
                    for (op, wrote) in ops.iter().zip(written) {
                        let Op::Insert {
                            exchange,
                            market,
                            station,
                            ..
                        } = op
                        else {
                            unreachable!()
                        };
                        if wrote > 0 {
                            filed::note_write(exchange, market, *station);
                        }
                    }
                }
                Err(_) => {
                    // The batch rolled back: isolate any bad row instead of losing its valid neighbours.
                    let mut first_failure = None;
                    for op in ops {
                        let limit = ceiling();
                        first_failure =
                            first_failure.or(serve_insert(conn, op, held, limit, spared).err());
                    }
                    if let Some(error) = first_failure {
                        return Served::InsertFailed(error);
                    }
                }
            }
        }
        Op::Add(job) => job.serve(conn, held, ceiling()),
        Op::Room { reply } => {
            let _ = reply.send(ceiling().map_or(i64::MAX, |limit| limit.saturating_sub(*held)));
        }
        Op::Read {
            exchange,
            market,
            from_ms,
            to_ms,
            reply,
        } => {
            let spans = read_raw(conn, &exchange, &market, from_ms, to_ms);
            if let Err(e) = &spans {
                log::warn!(target: LOG_TARGET, "trade cache read failed {exchange}/{market}: {e}");
            }
            let _ = reply.send(spans);
        }
        Op::DropBroken { row } => match drop_broken(conn, &row) {
            Ok(bytes) => {
                *held -= bytes;
                if bytes > 0 {
                    // Its end is not known here: a moment of it tells the tape it was of.
                    let (exchange, market) = (row.exchange, row.market);
                    let (from_ms, to_ms) = (row.from_ms, row.from_ms);
                    filed::note_gone(vec![Gone {
                        exchange,
                        market,
                        from_ms,
                        to_ms,
                    }]);
                }
            }
            Err(e) => log::warn!(
                target: LOG_TARGET,
                "trade cache: dropping a broken span of {}/{} failed: {e}",
                row.exchange,
                row.market
            ),
        },
        Op::Spans {
            exchange,
            market,
            from_ms,
            to_ms,
            reply,
        } => {
            let spans = read_span_bounds(conn, &exchange, &market, from_ms, to_ms);
            if let Err(e) = &spans {
                log::warn!(target: LOG_TARGET, "trade cache span read failed {exchange}/{market}: {e}");
            }
            let _ = reply.send(spans);
        }
        Op::Inventory { reply } => {
            let _ = reply.send(trim::inventory(conn));
        }
        Op::Coverage { reply } => {
            let _ = reply.send(trim::coverage(conn));
        }
        Op::TrimStart {
            keep,
            filed_until_ms,
            compact,
            progress,
            reply,
        } => {
            let before = trim::disk_bytes(conn);
            let started = Instant::now();
            // In steps wherever the file allows it. They also take what an earlier compaction, cut
            // short, left free, so they run after a pass that removed nothing too.
            if matches!(compact, Compact::Incremental)
                || evict::gives_pages_back(conn).unwrap_or(false)
            {
                let walk = match trim::Walk::begin(conn, filed_until_ms, progress.as_deref()) {
                    Ok(walk) => walk,
                    Err(error) => {
                        let _ = reply.send(Err(error));
                        return Served::Done;
                    }
                };
                let mut job = TrimJob {
                    walk,
                    spared: Arc::clone(&keep),
                    keep,
                    progress,
                    started,
                    before,
                    reply,
                };
                return match job.delete_part(conn, held, spared) {
                    Ok(()) => Served::Compact(PendingCompact::Trim(job).step(conn, held, spared)),
                    Err(error) => {
                        job.fail(error);
                        Served::Done
                    }
                };
            }
            let keep = match spared.join(keep) {
                Ok(keep) => keep,
                Err(error) => {
                    let _ = reply.send(Err(error));
                    return Served::Done;
                }
            };
            let trimmed = trim::trim_progress(conn, &keep, filed_until_ms, progress.as_deref());
            let result = trimmed.map(|report| {
                *held = held_bytes(conn).unwrap_or(*held);
                log_trimmed(&report, started);
                let compacted = if report.is_empty() {
                    Ok(())
                } else {
                    trim::compact(conn, compact)
                };
                TrimOutcome {
                    report,
                    compacted,
                    bytes_before: before,
                    bytes_after: trim::disk_bytes(conn),
                }
            });
            let _ = reply.send(result);
        }
        Op::Sync { reply } => return Served::Sync(reply),
        Op::ReleaseAfterWrites(reservation) => drop(reservation),
        Op::HoldCleaning(hold) => spared.hold(hold),
        #[cfg(feature = "test-support")]
        Op::CloseFixture { .. } => unreachable!("fixture shutdown is handled in run"),
        Op::Evict { bytes } => match evict::evict_oldest(conn, *held, bytes) {
            Ok(evict::Evicted::Freed {
                held: after,
                shrunk,
            }) => {
                log::info!(
                    target: LOG_TARGET,
                    "trade cache: {} bytes of the oldest prints evicted for disk space, {after} held{}",
                    *held - after,
                    if shrunk {
                        ""
                    } else {
                        "; a reader kept the file from shrinking yet"
                    }
                );
                *held = after;
            }
            Ok(evict::Evicted::NotShrinkable) => log::warn!(
                target: LOG_TARGET,
                "trade cache: asked for disk space, but the file cannot give pages back (its \
                 one VACUUM failed): nothing evicted"
            ),
            Err(e) => {
                log::warn!(target: LOG_TARGET, "trade cache eviction failed: {e}");
                *held = held_bytes(conn).unwrap_or(*held);
            }
        },
        Op::CompactFull { reply } => {
            if evict::gives_pages_back(conn).unwrap_or(false) {
                return Served::Compact(PendingCompact::Daily(reply).step(conn, held, spared));
            }
            let _ = reply.send(trim::compact(conn, Compact::Full));
        }
    }
    Served::Done
}

/// Commit one insert and enforce its ceiling without recursively instantiating the operation server.
fn serve_insert(
    conn: &rusqlite::Connection,
    op: Op,
    held: &mut i64,
    limit: Option<i64>,
    spared: &mut Spared,
) -> rusqlite::Result<()> {
    let Op::Insert {
        exchange,
        market,
        from_ms,
        to_ms,
        ticks,
        source,
        station,
    } = op
    else {
        unreachable!("single-insert helper received another operation")
    };
    let now = crate::clock::now_unix_ms_i64();
    let res = conn.unchecked_transaction().and_then(|tx| {
        let wrote = insert_span(&tx, &exchange, &market, from_ms, to_ms, &ticks, source, now)?;
        tx.commit()?;
        Ok(wrote)
    });
    match res {
        Ok(wrote) => {
            // A reader that judged this market's rows unservable asks again once new tape lands.
            if wrote > 0 {
                filed::note_write(&exchange, &market, station);
            }
            *held += wrote;
            match trim_in_chunks(conn, *held, limit, spared) {
                Ok(now_held) => *held = now_held,
                Err(e) => {
                    // The failed chunk rolled back; earlier committed chunks require a true count.
                    log::warn!(target: LOG_TARGET, "trade cache ceiling failed: {e}");
                    *held = held_bytes(conn).unwrap_or(*held);
                }
            }
            Ok(())
        }
        Err(e) => {
            log::warn!(target: LOG_TARGET, "trade cache insert failed {exchange}/{market}: {e}");
            Err(e)
        }
    }
}

/// Whether the legacy table still holds a row to move.
fn legacy_rows_left(conn: &rusqlite::Connection) -> rusqlite::Result<bool> {
    conn.query_row("SELECT EXISTS(SELECT 1 FROM spans)", [], |r| r.get(0))
}

/// The move of `spans` into `packs` over one session, counted for the one log line it ends with.
struct RepackTally {
    started: Instant,
    batches: u32,
    spans: u64,
    prints: u64,
    legacy_bytes: i64,
    packed_bytes: i64,
    /// Time spent inside batches — what queued ops could have waited behind.
    busy: Duration,
    /// The longest single batch — the longest any one op could have waited.
    longest: Duration,
}

impl RepackTally {
    fn start() -> Self {
        Self {
            started: Instant::now(),
            batches: 0,
            spans: 0,
            prints: 0,
            legacy_bytes: 0,
            packed_bytes: 0,
            busy: Duration::ZERO,
            longest: Duration::ZERO,
        }
    }

    /// Move one batch; when the legacy table is empty afterwards, compact the file and log.
    ///
    /// Returns:
    ///     `true` while there is more to move; `false` once done, or after a failure, which
    ///     leaves the rest where it is for the next session — both tables are read either way.
    fn step(&mut self, conn: &rusqlite::Connection, held: &mut i64) -> bool {
        let t = Instant::now();
        let batch = repack_batch(conn, REPACK_BATCH_BYTES);
        let took = t.elapsed();
        self.busy += took;
        self.longest = self.longest.max(took);
        let batch = match batch {
            Ok(batch) => batch,
            Err(e) => {
                log::warn!(
                    target: LOG_TARGET,
                    "trade cache repack stopped after {} span(s): {e}",
                    self.spans
                );
                *held = held_bytes(conn).unwrap_or(*held);
                return false;
            }
        };
        self.batches += 1;
        self.spans += batch.spans;
        self.prints += batch.prints;
        self.legacy_bytes += batch.legacy_bytes;
        self.packed_bytes += batch.packed_bytes;
        *held += batch.packed_bytes - batch.legacy_bytes;
        if batch.more {
            return true;
        }
        let moved = self.started.elapsed();
        let t = Instant::now();
        let told = evict::Rewriting::of(conn);
        if let Err(e) = crate::sqlite::wal::vacuum(conn) {
            log::warn!(target: LOG_TARGET, "trade cache vacuum after repack failed: {e}");
        }
        drop(told);
        let compacted = t.elapsed();
        *held = held_bytes(conn).unwrap_or(*held);
        log::info!(
            target: LOG_TARGET,
            "[x] trade cache repacked: {} span(s), {} print(s), {:.1} MB → {:.1} MB in {} batch(es), \
             {:.1} s wall / {:.1} s busy / longest batch {} ms; compacted in {:.1} s",
            self.spans,
            self.prints,
            self.legacy_bytes as f64 / 1e6,
            self.packed_bytes as f64 / 1e6,
            self.batches,
            moved.as_secs_f64(),
            self.busy.as_secs_f64(),
            self.longest.as_millis(),
            compacted.as_secs_f64()
        );
        false
    }
}

/// What one [`repack_batch`] moved.
#[derive(Debug, Default)]
struct RepackBatch {
    spans: u64,
    prints: u64,
    legacy_bytes: i64,
    packed_bytes: i64,
    /// Whether the legacy table still holds rows afterwards.
    more: bool,
}

/// Move the oldest legacy rows, up to `budget` bytes of them (always at least one), into
/// `packs`, in one transaction. Each row keeps its bounds, its source and its `updated_ms` — the
/// ceiling's eviction order is the order the prints were first written, not the move's.
///
/// The row goes before its prints are filed: [`insert_span`] files only what the file does not
/// already hold, and the row itself would otherwise be what holds it.
fn repack_batch(conn: &rusqlite::Connection, budget: i64) -> rusqlite::Result<RepackBatch> {
    let candidates: Vec<(i64, i64)> = conn
        .prepare("SELECT rowid, LENGTH(ticks) FROM spans ORDER BY rowid LIMIT 256")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut picked = Vec::new();
    let mut picked_bytes = 0i64;
    for (rowid, bytes) in candidates {
        if !picked.is_empty() && picked_bytes + bytes > budget {
            break;
        }
        picked.push(rowid);
        picked_bytes += bytes;
    }
    let mut batch = RepackBatch::default();
    let tx = conn.unchecked_transaction()?;
    for rowid in picked {
        let row: LegacyRow = tx.query_row(
            "SELECT exchange, market, from_ms, to_ms, ticks, source, updated_ms
             FROM spans WHERE rowid = ?1",
            [rowid],
            |r| {
                Ok(LegacyRow {
                    exchange: r.get(0)?,
                    market: r.get(1)?,
                    from_ms: r.get(2)?,
                    to_ms: r.get(3)?,
                    blob: r.get(4)?,
                    source: r.get(5)?,
                    updated_ms: r.get(6)?,
                })
            },
        )?;
        let ticks = codec::decode_legacy(&row.blob);
        tx.execute("DELETE FROM spans WHERE rowid = ?1", [rowid])?;
        batch.packed_bytes += insert_span(
            &tx,
            &row.exchange,
            &row.market,
            row.from_ms,
            row.to_ms,
            &ticks,
            TileSource::from_code(row.source),
            row.updated_ms,
        )?;
        batch.spans += 1;
        batch.prints += ticks.len() as u64;
        batch.legacy_bytes += row.blob.len() as i64;
    }
    tx.commit()?;
    batch.more = legacy_rows_left(conn)?;
    Ok(batch)
}

/// One `spans` row, whole, as [`repack_batch`] moves it.
struct LegacyRow {
    exchange: String,
    market: String,
    from_ms: i64,
    to_ms: i64,
    blob: Vec<u8>,
    source: i64,
    updated_ms: i64,
}

/// File `[from_ms, to_ms]` into `packs` as one row per stretch of it not already stored in
/// either table, each holding the prints of `ticks` inside that stretch. A span already covered
/// whole writes nothing.
///
/// What is held comes from the span bounds alone ([`read_span_bounds`]): deciding the gaps never
/// needs a print, and unpacking every neighbour to learn its edges would cost more than the write.
/// Finite sorted stamps have monotone integer casts, so each gap selects a slice by two searches.
///
/// Args:
///     updated_ms: The row's write stamp — now for a fresh answer, the original stamp for a
///         row [`repack_batch`] moves, so the ceiling's order survives the move.
///
/// Returns:
///     Packed bytes written.
#[allow(clippy::too_many_arguments)]
fn insert_span(
    conn: &rusqlite::Connection,
    exchange: &str,
    market: &str,
    from_ms: i64,
    to_ms: i64,
    ticks: &[Tick],
    source: TileSource,
    updated_ms: i64,
) -> rusqlite::Result<i64> {
    let mut written = 0i64;
    let held = read_span_bounds(conn, exchange, market, from_ms, to_ms)?;
    let mut sorted: Vec<Tick> = ticks
        .iter()
        .copied()
        .filter(|t| t.time_ms.is_finite())
        .collect();
    sorted.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
    for (gap_from, gap_to) in super::tiles::gaps_between(&held, from_ms, to_ms) {
        let lo = sorted.partition_point(|t| (t.time_ms as i64) < gap_from);
        let hi = sorted.partition_point(|t| (t.time_ms as i64) <= gap_to);
        let inside = &sorted[lo..hi];
        let blob = codec::encode(inside);
        written += blob.len() as i64;
        conn.execute(
            "INSERT OR REPLACE INTO packs(exchange, market, from_ms, to_ms, ticks, prints, source, updated_ms)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            rusqlite::params![
                exchange,
                market,
                gap_from,
                gap_to,
                blob,
                inside.len() as i64,
                source.code(),
                updated_ms
            ],
        )?;
    }
    Ok(written)
}

/// The one line a committed retention walk leaves: what it removed, out of how many rows and
/// packed bytes the file held, how long the walk took and what the process held when it ended
/// (#1081 — the removed count alone said nothing about how large a file the walk had read).
fn log_trimmed(report: &TrimReport, walked: Instant) {
    log::info!(
        target: LOG_TARGET,
        "trade cache trimmed: {} of {} span(s), {} of {} packed bytes, walk {:.1} s, {}",
        report.spans_dropped + report.spans_cut,
        report.spans_total,
        report.bytes_dropped,
        report.bytes_total,
        walked.elapsed().as_secs_f64(),
        crate::hooks::current()
            .memory_now
            .map_or_else(sqlite_memory_now, |read| read())
    );
}

/// Keep the SQLite measurement when the host does not run an RSS sampler.
fn sqlite_memory_now() -> String {
    // SAFETY: this reads a process-wide SQLite counter, which SQLite synchronizes internally.
    let sqlite_mb = unsafe { rusqlite::ffi::sqlite3_memory_used() }.max(0) / (1024 * 1024);
    format!("RSS - MiB, SQLite heap {sqlite_mb} MiB")
}

/// Every span of the key intersecting `[from_ms, to_ms]`, from both tables, ascending by
/// `from_ms`.
///
/// A packed row that does not decode is deleted and left out, with a warning: kept, it would
/// still count as held and its stretch would never be fetched again; gone, the next request
/// fetches it like any stretch the file never had.
#[cfg(test)]
fn read_spans(
    conn: &rusqlite::Connection,
    exchange: &str,
    market: &str,
    from_ms: i64,
    to_ms: i64,
) -> rusqlite::Result<Vec<StoredSpan>> {
    read_spans_dropping(conn, exchange, market, from_ms, to_ms, Some(&mut 0))
}

/// [`read_spans`], adding the blob bytes of every row it deleted to `dropped` — the worker
/// carries the file's byte count and must take them off it; `None` leaves a broken row where it
/// is and only skips it. The worker itself decodes on the reader's thread ([`TradeCache::read`]).
#[cfg(test)]
fn read_spans_dropping(
    conn: &rusqlite::Connection,
    exchange: &str,
    market: &str,
    from_ms: i64,
    to_ms: i64,
    dropped: Option<&mut i64>,
) -> rusqlite::Result<Vec<StoredSpan>> {
    let (spans, broken) = decode_raw(
        read_raw(conn, exchange, market, from_ms, to_ms)?,
        exchange,
        market,
    );
    if let Some(dropped) = dropped {
        for row in broken {
            *dropped += drop_broken(conn, &row)?;
        }
    }
    Ok(spans)
}

/// Every row of the key intersecting `[from_ms, to_ms]`, from both tables, blobs undecoded.
fn read_raw(
    conn: &rusqlite::Connection,
    exchange: &str,
    market: &str,
    from_ms: i64,
    to_ms: i64,
) -> rusqlite::Result<Vec<RawSpan>> {
    let mut out = Vec::new();
    for table in Table::ALL {
        let mut stmt = conn.prepare_cached(&table.read_sql())?;
        let mut rows = stmt.query(rusqlite::params![exchange, market, from_ms, to_ms])?;
        while let Some(r) = rows.next()? {
            out.push(RawSpan {
                table,
                rowid: r.get(0)?,
                from_ms: r.get(1)?,
                to_ms: r.get(2)?,
                blob: r.get_ref(3)?.as_blob()?.to_vec(),
                source: r.get(4)?,
                prints: r.get(5)?,
            });
        }
    }
    Ok(out)
}

/// Decode raw rows into spans ascending by `from_ms`, and name every row that did not decode.
fn decode_raw(
    raw: Vec<RawSpan>,
    exchange: &str,
    market: &str,
) -> (Vec<StoredSpan>, Vec<BrokenRow>) {
    let mut out = Vec::with_capacity(raw.len());
    let mut broken = Vec::new();
    for row in raw {
        match row.table.decode(&row.blob, row.prints) {
            Ok(ticks) => out.push(StoredSpan {
                from_ms: row.from_ms,
                to_ms: row.to_ms,
                ticks,
                source: TileSource::from_code(row.source),
            }),
            Err(e) => {
                log::warn!(
                    target: LOG_TARGET,
                    "trade cache: a {} span of {exchange}/{market} does not decode ({e}); dropped to be fetched again",
                    row.table.name()
                );
                broken.push(BrokenRow {
                    table: row.table,
                    rowid: row.rowid,
                    exchange: exchange.to_string(),
                    market: market.to_string(),
                    from_ms: row.from_ms,
                    blob: row.blob,
                    prints: row.prints,
                });
            }
        }
    }
    out.sort_by_key(|s| s.from_ms);
    (out, broken)
}

/// Delete only the payload that failed to decode and return the bytes actually removed.
/// A refill between two readers' reports can reuse both the rowid and the packed length.
/// A repair of the count alone can even leave the bytes untouched.
fn drop_broken(conn: &rusqlite::Connection, row: &BrokenRow) -> rusqlite::Result<i64> {
    let removed = conn.execute(
        &format!(
            "DELETE FROM {} WHERE rowid = ?1 AND exchange = ?2 AND market = ?3 AND from_ms = ?4
             AND ticks = ?5 AND {} = ?6",
            row.table.name(),
            row.table.prints_sql()
        ),
        rusqlite::params![
            row.rowid,
            row.exchange,
            row.market,
            row.from_ms,
            row.blob,
            row.prints
        ],
    )?;
    Ok(if removed == 1 {
        row.blob.len() as i64
    } else {
        0
    })
}

/// The bounds read of [`read_span_bounds`], shared with its query-plan regression test.
const READ_SPAN_BOUNDS_SQL: &str = "SELECT from_ms, to_ms FROM spans
     WHERE exchange = ?1 AND market = ?2 AND to_ms >= ?3 AND from_ms <= ?4
     UNION ALL
     SELECT from_ms, to_ms FROM packs
     WHERE exchange = ?1 AND market = ?2 AND to_ms >= ?3 AND from_ms <= ?4
     ORDER BY 1";

/// The bounds of every span of a market intersecting `[from_ms, to_ms]`, from both tables,
/// ascending — the columns alone, never the blob.
fn read_span_bounds(
    conn: &rusqlite::Connection,
    exchange: &str,
    market: &str,
    from_ms: i64,
    to_ms: i64,
) -> rusqlite::Result<Vec<(i64, i64)>> {
    let mut stmt = conn.prepare_cached(READ_SPAN_BOUNDS_SQL)?;
    let rows = stmt.query_map(rusqlite::params![exchange, market, from_ms, to_ms], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
    })?;
    rows.collect()
}

#[cfg(test)]
mod tests;
