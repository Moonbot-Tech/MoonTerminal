//! Local kline (candle) cache stored in a separate `klines.sqlite` database BESIDE the
//! other data, NOT in `reports.sqlite`. It addresses two moonproto limitations: each core
//! holds ONE candle timeframe, and `GetCoinCardCandles` cannot load incrementally because
//! its coin+kind request always returns the full ring. Persisting fetched history locally
//! preserves the depth of larger timeframes across restarts and while the core's slot is
//! occupied by a smaller timeframe, without repeated full exchange downloads that consume
//! rate-limit weight.
//!
//! Schema: two tables store a packed blob of daily rows keyed by exchange, market, kind,
//! and day. The exchange key is a stable `ExchangeId` (code + DEX hash), NOT a CoreId, so
//! cores on the same exchange share the cache. Deduplication follows naturally from the
//! PRIMARY KEY plus a merge by `t_open` within each chunk, where incoming rows override
//! stored ones. Startup retention varies by kind; see `retention_days` (30 days for 1
//! minute, 15 for 5 minutes, 10 years for larger kinds). A one-minute day a closed trade's window
//! lies in, and every day a run over a stored tape reads, is kept past that (`kept`).
//!
//! `chunks` is the legacy v1 table, 24 bytes a row (`u32 offset_ms + 5×f32`, no turnover),
//! and is now READ-ONLY: nothing writes to it any more. `chunks_v2` is the write target,
//! 28 bytes a row (`u32 offset_ms + 6×f32`, the sixth being quote-currency turnover). A
//! read merges both per key — v1 decoded with an estimated turnover, then a v2 row at the
//! same offset overrides it — so an old row is superseded rather than rewritten, and an
//! older executable that only knows `chunks` keeps reading exactly the v1 data it always
//! did. See `read_rows` and `upsert_one`.
//!
//! A v1 row's `volume` slot is not always base coins: the core's deep-history rows carry
//! quote-currency turnover instead (`crate::venue::deep_volume_is_quote`). Which producer wrote a
//! v1 row, by kind, decides whether that reinterpretation is SOUND to apply on read:
//!
//! | kind | producers under the real exchange key | reinterpreted? |
//! |---|---|---|
//! | 1 | deep write-back (`history.rs` `deep_kind_min == 1`) AND trade-replay REST | never — two producers, ambiguous |
//! | 5 | deep write-back (`deep_kind_min == 5`) AND recorder tick aggregation | never — two producers, ambiguous |
//! | 30 / 60 / 240 / 1440 | deep write-back ONLY | yes, when the venue is quote-denominated |
//!
//! The host fixture shifter (`moon_core::fixture::shift_candles`) also rewrites `chunks`, but only in a private bench copy
//! under its fixed unknown code-200 key. It is not a live producer and cannot make a real
//! exchange's rows ambiguous; [`legacy_volume_is_quote`] leaves that key unchanged.
//!
//! See [`legacy_volume_is_quote`] for the full argument. `chunks_v2` rows are NEVER
//! reinterpreted on read, at any kind: a v2 row stores both volumes, so it is read as written.
//!
//! The chart's venue top-up (`crate::kline::fill`) writes kinds 1, 5, 30, 60, 240 and 1440
//! from the venue's public REST bars under the real exchange key. The station uses kind 1 for
//! `market_candles` and the Telegram Mini App's minute history. The top-up
//! writes `chunks_v2` only, after the one-time repair has run, so it adds no row to the v1 table
//! above and none the repair would touch.
//!
//! # The one-time repair of v2 rows (`repair`)
//!
//! Until 2026-11-25 only Binance Futures was known to send quote volume, so every other venue's
//! deep rows and every venue's 5-minute ring rows were written to `chunks_v2` with the turnover
//! taken for coins and the quote set to it times the price — Bybit BTCUSDT showed a 225 000 B $
//! day. Those rows are fixed once, on the first open by a build that knows the right units, by the
//! same producer argument as the table above: kinds with ONE producer (the ring kind, and the
//! coarse 30/60/240/1440) are rewritten in place, while kinds 1 and 5, whose rows from two
//! producers cannot be told apart, are deleted for the affected venues and refilled by the core.
//! The `repair` module's doc has the details and what it costs.
//!
//! # The core's 5-minute ring: a kind of its own
//!
//! The rows of the core's own 5-minute ring (moonproto `candles_5m`, the recorder's
//! `crate::kline::sealed`) are kept under [`RING_5M_KIND`], never under kind 5. A ring row carries only
//! a high and a low that can be trusted — its open and close are the core's `open == high`,
//! `close == low` placeholder — so it is not a candle any reader of kind 5 may take as one: the
//! tuner's Pump/Dump deltas and BTC average, the Telegram mini app's chart, the detect thumbnails,
//! the chart's prefix and the kind-1/kind-5 merge all read kind 5 as real candles, and so does
//! every older executable. A kind no existing path asks for keeps every one of them seeing exactly
//! what it saw before the ring was stored, with no schema step and no mark inside the row.
//!
//! Only the auto figures' bar assembly and the Screener's scan read [`RING_5M_KIND`], beside kind 5:
//! a real candle wins its bucket, and a bar taken from the ring is marked as having no open and
//! close BY ITS SOURCE (`moon_chart::auto_figures::with_ring_rows`), never by its shape. The kind
//! is pruned with kind 5's retention ([`retention_days`]), so the two age out together.
//!
//! Database open and schema creation run synchronously. Startup retention, the one-time repair
//! (`repair`) and queued reads and writes run on a dedicated worker because `Connection` is not
//! `Sync`. Retention and the repair run before the first queued operation. Synchronous reads wait for startup retention before
//! starting their reply timeout; expired queued reads then skip the query. Chart merges coalesce
//! without blocking, while background batch writers use bounded backpressure instead of dropping rows.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};

use super::{kept, repair};
use crate::candles::{self, ChartCandle};
use crate::clock::now_unix_ms_i64 as now_unix_ms;

/// The candle store filename used by hosts that manage a database directory.
pub const FILE_NAME: &str = "klines.sqlite";

/// Preserve existing log filters across the crate boundary.
pub(super) const LOG_TARGET: &str = "moon_core::market::kline_cache";

pub(super) const DAY_MS: i64 = 86_400_000;
/// Bytes per row in the legacy v1 `chunks` table: `u32 offset_ms + 5×f32` (no turnover).
const ROW_BYTES_V1: usize = 24;
/// Bytes per row in the `chunks_v2` table: `u32 offset_ms + 6×f32`, the sixth being
/// quote-currency turnover.
pub(super) const ROW_BYTES_V2: usize = 28;
/// Read-response timeout that avoids hanging when the cache thread is busy or dead.
const READ_TIMEOUT: Duration = Duration::from_millis(250);

/// Counts queries from the explicitly instrumented worker, excluding concurrent test workers.
#[cfg(test)]
static READ_QUERIES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Startup delay used only by the caller that explicitly opts its worker into the prune test.
#[cfg(test)]
static PRUNE_DELAY_MS: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
std::thread_local! {
    /// Only the deadline regression's worker contributes to the shared query count.
    static COUNT_READ_QUERIES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Keeps the delayed-prune regression from slowing unrelated parallel cache workers.
    static DELAY_PRUNE_FOR_TEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The kind code the core's 5-minute ring rows are stored under (module doc, "The core's 5-minute
/// ring").
///
/// Kinds are otherwise timeframes in minutes, and every reader asks for one by its timeframe; a
/// million and five minutes is nearly two years, which no chart, resample or cache layer ever
/// names, so no existing path — in this build or an older one — can read these rows as candles.
/// The trailing 5 keeps the period readable in a raw query. An older executable's startup prune
/// lists its kinds explicitly and leaves this one alone; this build prunes it like kind 5.
pub const RING_5M_KIND: u32 = 1_000_005;

/// The period of a kind-5 row and of a [`RING_5M_KIND`] row, ms — the one 5-minute bucket both
/// kinds file their rows under.
///
/// The single source for every reader that buckets, resamples or ages these rows (the auto
/// figures' bar assembly, the Screener's scan, the chart's auto-figure job, the ring recorder): a
/// copy of the number in each of them is a copy that can drift from the cache's own bucket.
pub const KIND_5M_MS: i64 = 5 * 60_000;

/// Returns retention in days for a candle kind.
///
/// Small timeframes are expensive while larger ones are cheap. The background recorder
/// writes 5-minute data for ALL markets, about 15 MB/day for roughly 5,500 markets, so it
/// retains 15 days to keep kind 5 near 250 MB instead of multiple gigabytes
/// (measured 2026-07-15). Distant small-timeframe history is unnecessary because larger
/// layers fill the tail. One-minute data comes from deep-history replies for open charts
/// and is retained for 30 days.
///
/// Days that something stored still needs outlive all of this: a closed trade's window its minutes,
/// a run over a stored tape its minutes and both five-minute kinds (`kept`).
///
/// The core's ring ([`RING_5M_KIND`]) is kept as long as kind 5: it fills kind 5's holes, and a
/// hole older than kind 5's retention is one no reader looks at. Its size is NOT inside the
/// 250 MB above, and it is not small: a ring covers every market of the core, so each calendar day
/// a snapshot reaches gains up to 288 rows × 28 B ≈ 8 KB per market. With the terminal started
/// (or reconnected) at least once a day, every day is reached — about 44 MB a day for 5,500
/// markets and some 650 MB over the 15 days at the ceiling, on top of kind 5. Less when the
/// terminal runs rarely (a snapshot reaches back only about 41.6 hours, so the days between two
/// launches farther apart than that stay empty) or when a ring holds fewer rows than its 500.
///
/// Crate-visible so the auto-figure presets can be checked against it: a shipped row deeper than
/// what the cache keeps would report short history forever.
#[doc(hidden)]
pub fn retention_days(kind_min: u32) -> i64 {
    match kind_min {
        0..=1 => 30,
        2..=5 | RING_5M_KIND => 15,
        _ => 3650,
    }
}

/// Batch-write item containing rows for one exchange, market, and kind.
///
/// The recorder accumulates these public items and sends them through one `merge_batch`,
/// so an entire cycle spanning thousands of markets uses ONE transaction rather than
/// thousands of small ones. Adjacent chunks on a shared page are consequently written to
/// the WAL once instead of once per commit.
pub struct MergeItem {
    pub exchange: String,
    pub market: String,
    pub kind_min: u32,
    pub rows: Vec<ChartCandle>,
}

/// One chart's whole kline-cache prefix, asked for in a single queued request so the frame that
/// needs it never waits on the worker.
pub struct PrefixReadRequest {
    /// Cache exchange key (`"{code}:{dex}"`).
    pub exchange: String,
    pub market: String,
    /// The panel's native kind in minutes; the prefix is read at this kind.
    pub native_kind: u32,
    /// Left edge of every read, inclusive; each read runs to the end of the cache.
    pub from_ms: i64,
    /// Right edge the native rows are checked against for holes.
    pub now_ms: i64,
    /// Also read kind 5 as a cache-only coarser layer.
    pub want_5m: bool,
    /// Also read kind 1440 as a cache-only coarser layer.
    pub want_1d: bool,
    /// Bumped by the worker after the reply is sent, so the requester's frame signature changes
    /// and the reply is picked up; owned by the requesting chart, so no other chart wakes.
    pub done: Arc<AtomicU64>,
}

/// The rows answering one [`PrefixReadRequest`].
pub struct PrefixRows {
    /// Rows of the native kind.
    pub native: Vec<ChartCandle>,
    /// Finer kinds `(kind, rows)` read because the native rows have holes; empty otherwise.
    pub finer: Vec<(u32, Vec<ChartCandle>)>,
    /// Kind-5 rows, empty unless asked for.
    pub m5: Vec<ChartCandle>,
    /// Kind-1440 rows, empty unless asked for.
    pub d1: Vec<ChartCandle>,
}

/// A queued [`PrefixReadRequest`] whose reply is picked up by polling, never by waiting.
pub struct PendingPrefixRead {
    rx: mpsc::Receiver<PrefixRows>,
}

/// State of a [`PendingPrefixRead`].
///
/// `Lost` means the read did not happen (the worker is gone or dropped the reply), the old
/// `read_range` `None`. `Ready` rows are authoritative: an empty vector is the old `Some(vec![])`,
/// "the cache holds nothing there". Never conflate the two.
pub enum PrefixPoll {
    Pending,
    Ready(PrefixRows),
    Lost,
}

impl PendingPrefixRead {
    /// Checks for the reply without blocking.
    pub fn poll(&self) -> PrefixPoll {
        match self.rx.try_recv() {
            Ok(rows) => PrefixPoll::Ready(rows),
            Err(mpsc::TryRecvError::Empty) => PrefixPoll::Pending,
            Err(mpsc::TryRecvError::Disconnected) => PrefixPoll::Lost,
        }
    }
}

/// Bounded operation queue; chart merges additionally coalesce outside it.
const OP_QUEUE_CAP: usize = 64;

/// Queued cache operations; a synchronous read carries its caller's useful-response deadline, or
/// none where the caller waits its turn ([`KlineCache::read_range_waiting`]).
#[doc(hidden)]
pub enum Op {
    Merge {
        exchange: String,
        market: String,
        kind_min: u32,
        rows: Vec<ChartCandle>,
    },
    MergeBatch {
        items: Vec<MergeItem>,
        /// Keep a stored row at the same `t_open` instead of replacing it (a hole-only fill).
        keep_existing: bool,
        /// A headless acknowledgement requires at least one durable row change for the item.
        require_write: bool,
        /// Signalled after the transaction settles, so a producer can wait for one chunk before
        /// queueing the next, with whether each item was stored (`write_batch`). `None` means
        /// backpressure without a completion acknowledgement.
        done: Option<mpsc::Sender<Vec<bool>>>,
    },
    Read {
        exchange: String,
        market: String,
        kind_min: u32,
        from_ms: i64,
        to_ms: i64,
        selected: Option<HashSet<i64>>,
        deadline: Option<Instant>,
        reply: mpsc::Sender<Vec<ChartCandle>>,
    },
    ReadPrefix {
        req: PrefixReadRequest,
        reply: mpsc::Sender<PrefixRows>,
    },
    /// What kind 1 holds, for the list of kept days ([`kept`]).
    MinuteInventory {
        reply: mpsc::Sender<rusqlite::Result<MinuteInventory>>,
    },
    /// Write the list of kept one-minute days ([`kept`]); `replace` drops the days not listed.
    KeepMinutes {
        days: Vec<KeptDay>,
        replace: bool,
        reply: mpsc::Sender<rusqlite::Result<usize>>,
    },
    /// Acknowledge after the SQLite connection has closed.
    Close { reply: mpsc::Sender<()> },
}

/// How long a caller on the background executor waits for an answer about the kept days: behind
/// a deep chart's write burst the queue can hold 64 batches.
const KEPT_TIMEOUT: Duration = Duration::from_secs(30);

/// Releases a `merge_batch_blocking` / `merge_batch_confirmed` caller when the worker's arm ends,
/// however it ends, with which items were stored — none, unless the arm got as far as recording
/// `write_batch`'s answer in `stored`.
///
/// A plain send at the bottom of that arm would leave the producer parked forever on any early
/// return, which is the one failure this whole handshake must not introduce; and an arm that
/// unwound before its commit reports nothing stored, so a caller that keeps a cursor by the answer
/// writes those rows again.
struct SettledOnDrop {
    done: mpsc::Sender<Vec<bool>>,
    stored: Vec<bool>,
}

impl Drop for SettledOnDrop {
    fn drop(&mut self) {
        let _ = self.done.send(std::mem::take(&mut self.stored));
    }
}

/// Releases startup readers after retention finishes or unwinds, so a failed worker cannot park them.
struct PrunedOnDrop(Arc<(Mutex<bool>, Condvar)>);

impl PrunedOnDrop {
    /// Holds the startup flag until the retention scope ends.
    fn new(pruned: Arc<(Mutex<bool>, Condvar)>) -> Self {
        Self(pruned)
    }
}

impl Drop for PrunedOnDrop {
    /// Publishes completion even if retention panicked while another holder poisoned the mutex.
    fn drop(&mut self) {
        let (ready, wake) = &*self.0;
        *ready
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = true;
        wake.notify_all();
    }
}

/// Cheaply cloneable cache handle that sends queued reads and writes to the database worker.
#[derive(Clone)]
pub struct KlineCache {
    tx: mpsc::SyncSender<Op>,
    /// Shared startup completion, so the first read's timeout excludes retention work.
    pruned: Arc<(Mutex<bool>, Condvar)>,
}

impl KlineCache {
    /// Opens the database and initializes its schema synchronously, then starts its worker.
    /// The worker prunes expired chunks before serving its first queued read or merge;
    /// synchronous reads wait for this completion before starting their response timeout.
    ///
    /// Returns `None` when opening or initialization fails because charts can operate
    /// without this optional cache.
    pub fn open(path: PathBuf) -> Option<Self> {
        Self::open_with(path, None)
    }

    /// [`Self::open`] beside a store of prints: the startup prune spares every candle a run over
    /// those reads, however old ([`kept`]).
    pub fn open_beside(path: PathBuf, tapes: TapesHeld) -> Option<Self> {
        Self::open_with(path, Some(tapes))
    }

    /// Reserve the path and open it.
    fn open_with(path: PathBuf, tapes: Option<TapesHeld>) -> Option<Self> {
        let lease = match crate::sqlite::lease::PathLease::acquire(&path) {
            Ok(lease) => lease,
            Err(error) => {
                log::warn!(target: LOG_TARGET, "kline cache lease failed {}: {error}", path.display());
                return None;
            }
        };
        Self::open_reserved(path, lease, tapes)
    }

    /// Open using a reservation already held by the headless recorder.
    pub(crate) fn open_reserved(
        path: PathBuf,
        lease: Option<crate::sqlite::lease::PathLease>,
        tapes: Option<TapesHeld>,
    ) -> Option<Self> {
        let mut conn = match rusqlite::Connection::open(&path) {
            Ok(c) => c,
            Err(e) => {
                log::warn!(target: LOG_TARGET, "kline cache open failed {}: {e}", path.display());
                return None;
            }
        };
        if let Err(e) = init_schema(&conn) {
            log::warn!(target: LOG_TARGET, "kline cache schema failed {}: {e}", path.display());
            return None;
        }
        // This one connection also serves `Op::Merge`/`Op::MergeBatch` on the worker thread below,
        // so a hook installed here captures background WRITE timings too, mixed in with reads.
        crate::sqlite::trace::install_on(&mut conn);
        let (tx, rx) = mpsc::sync_channel::<Op>(OP_QUEUE_CAP);
        let pruned = Arc::new((Mutex::new(false), Condvar::new()));
        let worker_pruned = Arc::clone(&pruned);
        #[cfg(any(test, feature = "test-support"))]
        let clock = crate::clock::frozen_clock();
        #[cfg(test)]
        let delay_prune = DELAY_PRUNE_FOR_TEST.with(|delay| delay.get());
        std::thread::Builder::new()
            .name("kline-cache".into())
            .spawn(move || {
                #[cfg(any(test, feature = "test-support"))]
                let _clock = crate::clock::freeze_clock(clock);
                #[cfg(test)]
                DELAY_PRUNE_FOR_TEST.with(|delay| delay.set(delay_prune));
                run(conn, rx, worker_pruned, lease, tapes);
            })
            .ok()?;
        log::info!(target: LOG_TARGET, "kline cache открыт: {}", path.display());
        Some(Self { tx, pruned })
    }

    /// Drain the private recorder's queue and close its SQLite connection.
    pub(crate) fn close(self) -> anyhow::Result<()> {
        let (reply, closed) = mpsc::channel();
        anyhow::ensure!(
            self.tx.send(Op::Close { reply }).is_ok(),
            "candle writer disconnected"
        );
        Ok(closed.recv()?)
    }

    /// Wait for queued fixture writes and close the database before enumerating its files.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn close_fixture(self, timeout: Duration) -> anyhow::Result<()> {
        let (reply, closed) = mpsc::channel();
        anyhow::ensure!(
            self.tx.send(Op::Close { reply }).is_ok(),
            "kline fixture writer disconnected"
        );
        closed.recv_timeout(timeout)?;
        Ok(())
    }

    /// What the cache holds of kind 1, for building the list of kept days ([`kept`]).
    ///
    /// Blocking; call from a background thread. Queuing waits for room in the bounded queue, the
    /// answer up to [`KEPT_TIMEOUT`] more.
    ///
    /// Returns:
    ///     `None` when the worker did not answer in time.
    pub fn minute_inventory(&self) -> Option<rusqlite::Result<MinuteInventory>> {
        let (reply, rx) = mpsc::channel();
        self.tx.send(Op::MinuteInventory { reply }).ok()?;
        rx.recv_timeout(KEPT_TIMEOUT).ok()
    }

    /// Write the list of one-minute days the startup prune spares ([`kept`]).
    ///
    /// Blocking; call from a background thread. Queuing waits for room in the bounded queue, the
    /// answer up to [`KEPT_TIMEOUT`] more.
    ///
    /// Args:
    ///     days: Days a closed trade's window lies in, on the markets the cache holds.
    ///     replace: `true` when `days` is a complete claim and the days it leaves out may go;
    ///         `false` adds `days` to the list.
    ///
    /// Returns:
    ///     How many distinct days the list now holds; `None` when the worker did not answer in
    ///     time.
    pub fn keep_minute_days(
        &self,
        days: Vec<KeptDay>,
        replace: bool,
    ) -> Option<rusqlite::Result<usize>> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(Op::KeepMinutes {
                days,
                replace,
                reply,
            })
            .ok()?;
        rx.recv_timeout(KEPT_TIMEOUT).ok()
    }

    /// A handle whose queue is handed back instead of served: nothing it is asked ever answers.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn stalled_for_tests() -> (Self, mpsc::Receiver<Op>) {
        let (tx, rx) = mpsc::sync_channel::<Op>(OP_QUEUE_CAP);
        let pruned = Arc::new((Mutex::new(true), Condvar::new()));
        (Self { tx, pruned }, rx)
    }

    /// Queues one chart's whole prefix read and returns at once.
    ///
    /// `None` when the bounded queue is full or the worker is gone. The caller retains its previous
    /// rows and retries later, so a busy writer never turns into a blocking frame read.
    pub fn request_prefix(&self, req: PrefixReadRequest) -> Option<PendingPrefixRead> {
        let (reply, rx) = mpsc::channel();
        self.tx.try_send(Op::ReadPrefix { req, reply }).ok()?;
        Some(PendingPrefixRead { rx })
    }

    /// Queue one chart merge without blocking, returning its rows to the caller for retry when full.
    ///
    /// `Ok` means queued, not stored: in a session whose one-time repair failed (`repair`) the
    /// worker keeps the cache read-only and drops the rows, which the next deep response offers
    /// again.
    pub fn merge(
        &self,
        exchange: String,
        market: String,
        kind_min: u32,
        rows: Vec<ChartCandle>,
    ) -> Result<(), Vec<ChartCandle>> {
        if rows.is_empty() {
            return Ok(());
        }
        self.tx
            .try_send(Op::Merge {
                exchange,
                market,
                kind_min,
                rows,
            })
            .map_err(|error| match error {
                mpsc::TrySendError::Full(Op::Merge { rows, .. })
                | mpsc::TrySendError::Disconnected(Op::Merge { rows, .. }) => rows,
                _ => unreachable!("merge error must contain merge rows"),
            })
    }

    /// Enqueues rows for MANY exchange/market/kind groups in one transaction.
    ///
    /// Empty batches are not queued. For BACKGROUND writers only: a full bounded queue blocks the
    /// producer without dropping any item.
    pub fn merge_batch(&self, items: Vec<MergeItem>) {
        if items.is_empty() {
            return;
        }
        let _ = self.tx.send(Op::MergeBatch {
            items,
            keep_existing: false,
            require_write: false,
            done: None,
        });
    }

    /// Same as [`Self::merge_batch`], but returns only once the worker has settled the transaction.
    ///
    /// Reads and writes share ONE worker thread and ONE bounded FIFO queue, and a read gives up
    /// after [`READ_TIMEOUT`]. Waiting per chunk keeps at most one recorder transaction ahead of a
    /// chart read and applies backpressure during the cold-start pass over thousands of markets.
    ///
    /// For BACKGROUND writers only: it blocks the caller until the write lands.
    pub fn merge_batch_blocking(&self, items: Vec<MergeItem>) {
        let _ = self.merge_batch_confirmed(items);
    }

    /// [`Self::merge_batch_blocking`], answering whether each item was stored, in `items` order:
    /// `true` once its merge ran without error inside a transaction that committed (a merge whose
    /// every row the cache filters out counts — offering it again would store nothing either).
    ///
    /// For a writer that keeps a cursor of what it has stored and must move it only past rows that
    /// landed: the recorder's pass over the core's ring (`source/refresh.rs`). All `false` when
    /// the worker is gone, the transaction did not commit, or the session is read-only after a
    /// failed one-time repair (`repair`).
    pub fn merge_batch_confirmed(&self, items: Vec<MergeItem>) -> Vec<bool> {
        self.send_confirmed(items, false, false)
    }

    /// [`Self::merge_batch_confirmed`] for a writer that only fills holes: a row lands only where
    /// the cache holds nothing at its `t_open`, so whatever is already stored there wins.
    ///
    /// The venue top-up (`crate::kline::fill`) asks one window per kind spanning every hole, and the bars
    /// between those holes are the terminal's own — aggregated from the trades it received, with
    /// their own volume. Replacing them with the venue's would silently rewrite real history; the
    /// check runs inside the write so nothing can land between a read and it.
    pub fn fill_missing_confirmed(&self, items: Vec<MergeItem>) -> Vec<bool> {
        self.send_confirmed(items, true, false)
    }

    /// Confirm the headless recorder's candle write. An authoritative write must change the stored
    /// data; a hole-only fill (`keep_existing`) whose rows are all already stored has nothing to
    /// change and counts as stored, like [`Self::fill_missing_confirmed`].
    pub(crate) fn merge_written(&self, item: MergeItem, keep_existing: bool) -> bool {
        item.rows.iter().all(writable_row)
            && self.send_confirmed(vec![item], keep_existing, !keep_existing) == [true]
    }

    /// Queues one batch and waits for its per-item answer; `keep_existing` picks the merge rule.
    fn send_confirmed(
        &self,
        items: Vec<MergeItem>,
        keep_existing: bool,
        require_write: bool,
    ) -> Vec<bool> {
        let count = items.len();
        if count == 0 {
            return Vec::new();
        }
        let (done, rx) = mpsc::channel();
        if self
            .tx
            .send(Op::MergeBatch {
                items,
                keep_existing,
                require_write,
                done: Some(done),
            })
            .is_err()
        {
            return vec![false; count];
        }
        // A dropped sender resolves this immediately, so a dead worker cannot park the producer.
        let mut stored = rx.recv().unwrap_or_default();
        stored.resize(count, false);
        stored
    }

    /// Reads rows whose `t_open` lies in the inclusive `[from_ms, to_ms]` range.
    ///
    /// Waits, unbounded, for the worker's one-time startup retention (work `open` used to do
    /// before returning), then at most [`READ_TIMEOUT`] for the reply.
    ///
    /// `None` means the worker was gone, the bounded queue was full, or the answer did not arrive
    /// in time, as opposed to `Some(vec![])`, which is an authoritative empty range.
    pub fn read_range(
        &self,
        exchange: &str,
        market: &str,
        kind_min: u32,
        from_ms: i64,
        to_ms: i64,
    ) -> Option<Vec<ChartCandle>> {
        self.read_selection(exchange, market, kind_min, from_ms, to_ms, None)
    }

    /// [`Self::read_range`] for a BACKGROUND caller that cannot do without the answer: it waits for
    /// a place in the queue and for its turn however long the writes before it take, so a busy
    /// cache is never mistaken for one that does not answer.
    ///
    /// `None` means the worker is gone or the rows could not be read.
    pub fn read_range_waiting(
        &self,
        exchange: &str,
        market: &str,
        kind_min: u32,
        from_ms: i64,
        to_ms: i64,
    ) -> Option<Vec<ChartCandle>> {
        let (reply, rx) = mpsc::channel();
        let read = Op::Read {
            exchange: exchange.to_string(),
            market: market.to_string(),
            kind_min,
            from_ms,
            to_ms,
            selected: None,
            deadline: None,
            reply,
        };
        self.tx.send(read).ok()?;
        // The worker answers or drops the sender, so a dead one cannot park the caller.
        rx.recv().ok()
    }

    /// One inclusive range request for sparse trade closes. Skip unrequested day blobs
    /// and discard other minutes before merging the two on-disk representations.
    pub fn read_minute_range(
        &self,
        exchange: &str,
        market: &str,
        from_ms: i64,
        to_ms: i64,
        selected: HashSet<i64>,
    ) -> Option<Vec<ChartCandle>> {
        self.read_selection(exchange, market, 1, from_ms, to_ms, Some(selected))
    }

    /// Both range shapes share the startup barrier and one queue/reply deadline.
    fn read_selection(
        &self,
        exchange: &str,
        market: &str,
        kind_min: u32,
        from_ms: i64,
        to_ms: i64,
        selected: Option<HashSet<i64>>,
    ) -> Option<Vec<ChartCandle>> {
        {
            let (ready, wake) = &*self.pruned;
            let ready = ready
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let _ready = wake
                .wait_while(ready, |pruned| !*pruned)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        let deadline = Instant::now() + READ_TIMEOUT;
        let (reply, rx) = mpsc::channel();
        if self
            .tx
            .try_send(Op::Read {
                exchange: exchange.to_string(),
                market: market.to_string(),
                kind_min,
                from_ms,
                to_ms,
                selected,
                deadline: Some(deadline),
                reply,
            })
            .is_err()
        {
            return None;
        }
        rx.recv_timeout(READ_TIMEOUT).ok()
    }
}

/// Initializes the schema without running retention on the caller's thread.
pub(super) fn init_schema(conn: &rusqlite::Connection) -> rusqlite::Result<()> {
    crate::sqlite::wal::enable(conn)?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS chunks(
            exchange TEXT NOT NULL,
            market TEXT NOT NULL,
            kind INTEGER NOT NULL,
            day INTEGER NOT NULL,
            rows BLOB NOT NULL,
            updated_ms INTEGER NOT NULL,
            PRIMARY KEY(exchange, market, kind, day)
        );
        CREATE TABLE IF NOT EXISTS chunks_v2(
            exchange TEXT NOT NULL,
            market TEXT NOT NULL,
            kind INTEGER NOT NULL,
            day INTEGER NOT NULL,
            rows BLOB NOT NULL,
            updated_ms INTEGER NOT NULL,
            PRIMARY KEY(exchange, market, kind, day)
        );",
    )?;
    conn.execute_batch(kept::CREATE_TABLE)?;
    // Marks the schema generation for a future migration to read; nothing here gates on it.
    conn.pragma_update(None, "user_version", 2)?;
    Ok(())
}

/// Removes expired chunks on worker startup before any queued operation observes the tables, save
/// the days `tapes` still needs.
fn prune_expired(conn: &rusqlite::Connection, tapes: Option<TapesHeld>) {
    match drop_expired(conn, tapes) {
        Ok((0, 0)) => {}
        Ok((dropped, spared)) => log::info!(
            target: LOG_TARGET,
            "kline cache: {dropped} expired day chunk(s) dropped, {spared} kept for the tapes held"
        ),
        Err(e) => log::warn!(target: LOG_TARGET, "kline cache prune failed: {e}"),
    }
}

/// One pass over both tables: how many expired chunks went, and how many a tape spared.
fn drop_expired(
    conn: &rusqlite::Connection,
    tapes: Option<TapesHeld>,
) -> rusqlite::Result<(usize, usize)> {
    // At startup, delete daily chunks older than the retention limit for their kind, in both the
    // read-only v1 table and the v2 table that replaced it as the write target — otherwise
    // `chunks` alone would grow without bound now that nothing prunes it by writing over it.
    //
    // ONE statement per table rather than one per kind: `PRIMARY KEY(exchange, market, kind, day)`
    // leaves `kind` and `day` alone unable to use an index (the two leading key columns are
    // unconstrained here), so a per-kind loop would require 7 full scans per table. The CASE
    // expression folds all seven kinds' cutoffs into one scan, and `retention_days` stays the
    // single authority for the three distinct numbers it can produce across those seven kinds —
    // bound as parameters here, never hard-coded into the SQL. Only the listed kinds are pruned —
    // the seven timeframes and the core's ring (`?4`, [`RING_5M_KIND`], kind 5's cutoff); an
    // unlisted kind's chunk is untouched by either statement. A kind-1 chunk on a day the
    // `kept_minutes` list names is spared ([`kept`]): a closed trade's window lies in it.
    //
    // The expired rows are named first and deleted by rowid after. The key columns answer the
    // first half off the key's own index, where a DELETE with the same condition reads every page
    // of the table (360 ms against 20 ms on a 1 GB cache, 2026-12-23), which pays for asking what
    // the tapes need. That is asked at every start that finds an expired day, the days spared
    // before among them.
    let today = now_unix_ms() / DAY_MS;
    let cutoffs = rusqlite::params![
        today - retention_days(1),
        today - retention_days(5),
        today - retention_days(1440),
        RING_5M_KIND,
    ];
    let mut expired = Vec::new();
    for table in ["chunks", "chunks_v2"] {
        let mut rows = conn.prepare(&expired_sql(table))?;
        let rows = rows.query_map(cutoffs, |row| {
            let chunk = kept::Chunk {
                key: (row.get(1)?, row.get(2)?),
                kind: row.get(3)?,
                day: row.get(4)?,
            };
            Ok((table, row.get::<_, i64>(0)?, chunk))
        })?;
        for row in rows {
            expired.push(row?);
        }
    }
    let found = expired.len();
    kept::spare_for_tapes(&mut expired, |(.., chunk)| chunk, tapes);
    // In the order of the pages: the index names them market by market, and a start after weeks
    // away then takes 4.0 s for its 165 000 rows and not 2.4.
    expired.sort_unstable_by_key(|(table, rowid, _)| (*table, *rowid));
    let tx = conn.unchecked_transaction()?;
    for (table, rowid, _) in &expired {
        tx.prepare_cached(&format!("DELETE FROM {table} WHERE rowid = ?1"))?
            .execute([rowid])?;
    }
    tx.commit()?;
    Ok((expired.len(), found - expired.len()))
}

/// The expired chunks of one table, without the days `kept_minutes` lists.
fn expired_sql(table: &str) -> String {
    format!(
        "SELECT rowid, exchange, market, kind, day FROM {table}
         WHERE kind IN (0,1,5,30,60,240,1440,?4)
         AND day < CASE WHEN kind <= 1 THEN ?1 WHEN kind <= 5 OR kind = ?4 THEN ?2 ELSE ?3 END
         AND NOT (kind = 1 AND EXISTS (SELECT 1 FROM kept_minutes k
             WHERE k.exchange = {table}.exchange AND k.market = {table}.market
             AND k.day = {table}.day))"
    )
}

/// Level for the per-key merge trace.
///
/// A constant so the decision is data one test can hold, and so the two emit sites cannot drift.
///
/// `Debug` because of what this cost at `info`, measured 2026-08-15: the set that deduplicates it
/// lives in the writer thread, so "the first merge for each key" starts over on every launch —
/// 6042 distinct keys became **32 803 lines a day**, arriving in bursts of ~4700 within minutes of
/// each start, which made this the largest single producer in the log.
const MERGE_TRACE_LEVEL: log::Level = log::Level::Debug;

/// Announce, once per writer, that the cache has committed something.
///
/// Distinct from the line `open` writes: that one says the file was opened, this one says data is
/// actually reaching it, which is what the per-key flood was really being read for. No counts: the
/// caller knows only that something was stored, and a number that described submitted rows would
/// read as stored ones.
///
/// Returns whether it announced, so "once" is a fact a test can observe rather than a claim.
///
/// Args:
///     announced: Per-writer latch, set here on the first call.
///
/// Returns:
///     `true` on the call that wrote the line, `false` for every call after it.
fn log_active_once(announced: &mut bool) -> bool {
    if *announced {
        return false;
    }
    *announced = true;
    log::info!(target: LOG_TARGET, "kline cache: first merge committed");
    true
}

/// Records that `key` was traced, and returns whether this is the first time.
///
/// The membership set is populated ONLY when `enabled`, and that ordering is the point:
/// `HashSet::insert` takes its key by value, so the previous unconditional form allocated two
/// `String`s for every merged item — roughly 5500 markets per recorder cycle — purely to decide
/// whether to write a log line nobody was reading. With the guard first, a disabled trace costs
/// nothing and the set stays empty.
///
/// Bounded per key rather than per merge on purpose: a cycle covers thousands of markets, so an
/// unbounded trace would overrun the Log panel's 5000-record ring the moment it was switched on.
///
/// `enabled` is a parameter rather than a `log_enabled!` inside, so both branches are testable
/// without a unit test installing a process-global logger.
///
/// Args:
///     seen: Keys this writer has already traced.
///     key: Exchange, market and kind just merged.
///     enabled: Whether the trace level is live.
///
/// Returns:
///     Whether this key should be logged now.
fn trace_first_merge(
    seen: &mut std::collections::HashSet<(String, String, u32)>,
    key: TraceKey<'_>,
    enabled: bool,
) -> bool {
    if !enabled {
        return false;
    }
    seen.insert((key.0.to_string(), key.1.to_string(), key.2))
}

/// Exchange, market and kind identifying one cache key for the trace.
type TraceKey<'a> = (&'a str, &'a str, u32);

/// Write one batch and preserve the existing per-item failure and trace behavior.
///
/// Returns:
///     Whether each item was stored, in `items` order: its merge succeeded and the transaction
///     committed. All `false` when the transaction could not be opened or committed.
fn write_batch(
    conn: &rusqlite::Connection,
    items: Vec<MergeItem>,
    (keep_existing, require_write): (bool, bool),
    announced: &mut bool,
    seen: &mut std::collections::HashSet<(String, String, u32)>,
) -> Vec<bool> {
    if items.is_empty() {
        return Vec::new();
    }
    let now = now_unix_ms();
    let tx = match conn.unchecked_transaction() {
        Ok(tx) => tx,
        Err(e) => {
            log::warn!(target: LOG_TARGET, "kline cache batch tx failed ({} items): {e}", items.len());
            return vec![false; items.len()];
        }
    };
    // An item failure does not abort the SQLite transaction. Log it, write the remaining items,
    // then commit the entire cycle once.
    let enabled = log::log_enabled!(target: LOG_TARGET, MERGE_TRACE_LEVEL);
    let mut merged_any = false;
    let mut stored = Vec::with_capacity(items.len());
    for it in &items {
        let merged = upsert_one(
            &tx,
            &it.exchange,
            &it.market,
            it.kind_min,
            &it.rows,
            now,
            keep_existing,
        );
        stored.push(merged.as_ref().is_ok_and(|wrote| *wrote || !require_write));
        match merged {
            Ok(wrote) => {
                merged_any |= wrote;
                let key = (it.exchange.as_str(), it.market.as_str(), it.kind_min);
                if wrote && trace_first_merge(seen, key, enabled) {
                    log::log!(
                        target: LOG_TARGET, MERGE_TRACE_LEVEL,
                        "kline cache: first rows {}/{}/kind{}: {}",
                        it.exchange,
                        it.market,
                        it.kind_min,
                        it.rows.len()
                    );
                }
            }
            Err(e) => log::warn!(
                target: LOG_TARGET, "kline cache batch merge {}/{}/{}: {e}",
                it.exchange,
                it.market,
                it.kind_min
            ),
        }
    }
    // Announce only after a successful commit, and only when at least one item stored rows.
    match tx.commit() {
        Ok(()) => {
            if merged_any {
                let _ = log_active_once(announced);
            }
            stored
        }
        Err(e) => {
            log::warn!(
                target: LOG_TARGET, "kline cache batch commit failed ({} items): {e}",
                items.len()
            );
            vec![false; items.len()]
        }
    }
}

/// Publishes startup retention completion and serves the bounded FIFO.
fn run(
    conn: rusqlite::Connection,
    rx: mpsc::Receiver<Op>,
    pruned: Arc<(Mutex<bool>, Condvar)>,
    lease: Option<crate::sqlite::lease::PathLease>,
    tapes: Option<TapesHeld>,
) {
    let pruned = PrunedOnDrop::new(pruned);
    #[cfg(test)]
    if DELAY_PRUNE_FOR_TEST.with(|delay| delay.get()) {
        std::thread::sleep(Duration::from_millis(
            PRUNE_DELAY_MS.load(Ordering::Relaxed),
        ));
    }
    prune_expired(&conn, tapes);
    // After the prune, so the rows it rewrites are only the ones kept, and before `pruned` is
    // published, so a synchronous read waits for it as it waits for the prune instead of timing
    // out into an empty answer its caller may not retry (2.7 s for a real 800 MB cache, measured
    // on 2026-11-25 in a debug build). A repair that failed leaves the cache read-only for this
    // session: a fresh row written beside an unrepaired one in the same day chunk would be
    // rewritten as a wrong one by the retry on the next open.
    let writable = repair::apply_once(&conn);
    drop(pruned);
    let mut announced = false;
    let mut seen: std::collections::HashSet<(String, String, u32)> =
        std::collections::HashSet::new();
    while let Ok(op) = rx.recv() {
        match op {
            Op::Close { reply } => {
                drop(conn);
                drop(lease);
                let _ = reply.send(());
                return;
            }
            Op::Merge {
                exchange,
                market,
                kind_min,
                rows,
            } => {
                if !writable {
                    continue;
                }
                let item = MergeItem {
                    exchange,
                    market,
                    kind_min,
                    rows,
                };
                write_batch(&conn, vec![item], (false, false), &mut announced, &mut seen);
            }
            Op::MergeBatch {
                items,
                keep_existing,
                require_write,
                done,
            } => {
                // Released however this arm ends, so a blocking producer is never parked.
                let mut settled = done.map(|done| SettledOnDrop {
                    done,
                    stored: Vec::new(),
                });
                // Read-only after a failed repair: every item reported as not stored, so the
                // recorder keeps its marks and offers the rows again next session.
                let stored = if writable {
                    let mode = (keep_existing, require_write);
                    write_batch(&conn, items, mode, &mut announced, &mut seen)
                } else {
                    vec![false; items.len()]
                };
                if let Some(settled) = settled.as_mut() {
                    settled.stored = stored;
                }
            }
            Op::Read {
                exchange,
                market,
                kind_min,
                from_ms,
                to_ms,
                selected,
                deadline,
                reply,
            } => {
                if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    continue;
                }
                let rows = if selected.is_none() && deadline.is_some() {
                    read_or_empty(&conn, &exchange, &market, kind_min, from_ms, to_ms)
                } else {
                    // These callers must tell rows that could not be read from no rows.
                    match read_selected_rows(
                        &conn,
                        &exchange,
                        &market,
                        kind_min,
                        from_ms,
                        to_ms,
                        selected.as_ref(),
                    ) {
                        Ok(rows) => rows,
                        Err(error) => {
                            log::warn!(target: LOG_TARGET, "candle read failed: {error}");
                            continue;
                        }
                    }
                };
                let _ = reply.send(rows);
            }
            Op::MinuteInventory { reply } => {
                let _ = reply.send(kept::minute_inventory(&conn));
            }
            // Not gated on `writable`: the list holds no rows, and a failed unit repair says
            // nothing about which days a trade lies in.
            Op::KeepMinutes {
                days,
                replace,
                reply,
            } => {
                let _ = reply.send(kept::replace_kept(&conn, &days, replace));
            }
            Op::ReadPrefix { req, reply } => {
                let read = |kind: u32| {
                    read_or_empty(
                        &conn,
                        &req.exchange,
                        &req.market,
                        kind,
                        req.from_ms,
                        i64::MAX,
                    )
                };
                let native = read(req.native_kind);
                let finer = if candles::has_holes(
                    &native,
                    req.native_kind as i64 * 60_000,
                    req.from_ms,
                    req.now_ms,
                ) {
                    [1u32, 5]
                        .into_iter()
                        .filter(|k| *k < req.native_kind)
                        .map(|k| (k, read(k)))
                        .collect()
                } else {
                    Vec::new()
                };
                let m5 = if !req.want_5m {
                    Vec::new()
                } else if let Some((_, rows)) = finer.iter().find(|(k, _)| *k == 5) {
                    rows.clone()
                } else {
                    read(5)
                };
                let rows = PrefixRows {
                    native,
                    finer,
                    m5,
                    d1: if req.want_1d { read(1440) } else { Vec::new() },
                };
                // Only a reply someone still waits for wakes its chart.
                if reply.send(rows).is_ok() {
                    req.done.fetch_add(1, Ordering::Release);
                }
            }
        }
    }
    drop(conn);
    drop(lease);
}

/// Reads one key's rows, logging a failure and answering it as empty.
fn read_or_empty(
    conn: &rusqlite::Connection,
    exchange: &str,
    market: &str,
    kind_min: u32,
    from_ms: i64,
    to_ms: i64,
) -> Vec<ChartCandle> {
    #[cfg(test)]
    COUNT_READ_QUERIES.with(|count| {
        if count.get() {
            READ_QUERIES.fetch_add(1, Ordering::Relaxed);
        }
    });
    read_rows(conn, exchange, market, kind_min, from_ms, to_ms).unwrap_or_else(|e| {
        log::warn!(target: LOG_TARGET, "kline cache read failed {exchange}/{market}/{kind_min}: {e}");
        Vec::new()
    })
}

/// Match the storage filter before a headless producer submits an indivisible batch.
fn writable_row(row: &ChartCandle) -> bool {
    row.t_open_ms.is_finite() && row.t_open_ms > 0.0 && row.high > 0.0
}

/// Writes rows for one exchange, market, and kind through an ALREADY OPEN transaction.
///
/// `conn` may be a regular `Connection` or a dereferenced `Transaction`. The caller owns
/// transaction and commit management, allowing both a single merge and a batch of
/// thousands to use the caller's chosen commit granularity.
///
/// Writes go to `chunks_v2` ONLY — the existing base it merges against is read from
/// `chunks_v2` alone too, never from the legacy `chunks`. `chunks` is left untouched forever;
/// see the module doc for why an `upsert_one` that instead decoded and rewrote it would risk
/// destroying rows it failed to fully understand.
///
/// A day whose merged rows come out byte-identical to the stored chunk is NOT rewritten. The
/// recorder hands the core's whole ring (up to 500 rows, two or three days) to this one worker for
/// every market again after each reconnect, and a ring that only re-sends what is stored would
/// otherwise rewrite every day of every market — WAL pages, `updated_ms` and all — on the worker a
/// chart read waits behind for at most 250 ms. The one exception keeps the downgrade rule of
/// [`read_rows`] intact: when the legacy `chunks` row for that day is NEWER than the stored v2 one,
/// the day is rewritten anyway, so the fresh `updated_ms` lets these rows win over it as before.
///
/// With `keep_existing` (a hole-only fill, [`KlineCache::fill_missing_confirmed`]) a row lands only
/// where neither table holds one at its `t_open` — the legacy `chunks` row counts, since
/// [`read_rows`] serves it too — and a day keeps its stored `updated_ms`, so the fill never moves
/// the precedence between the two tables. The downgrade exception above does not apply.
///
/// Returns:
///     Whether any chunk was written. `false` means every row failed the timestamp/`high` filter,
///     or every day it touched already held exactly these rows (with `keep_existing`: held a row
///     at every one of their `t_open`s); both are successful calls that stored nothing new — the
///     distinction the liveness line needs, and one a bare `Ok(())` hid from its caller. Without
///     `keep_existing` the rows are in the cache either way once the call returns `Ok`.
fn upsert_one(
    conn: &rusqlite::Connection,
    exchange: &str,
    market: &str,
    kind_min: u32,
    rows: &[ChartCandle],
    now: i64,
    keep_existing: bool,
) -> rusqlite::Result<bool> {
    // Group by day and merge by t_open within each day; BTreeMap preserves ordering.
    let mut by_day: BTreeMap<i64, Vec<&ChartCandle>> = BTreeMap::new();
    for r in rows {
        if !writable_row(r) {
            continue;
        }
        by_day
            .entry(r.t_open_ms as i64 / DAY_MS)
            .or_default()
            .push(r);
    }
    // Nothing survived the filter, so nothing is written — reported to the caller rather than
    // hidden behind `Ok`, because "the write succeeded" and "the write happened" are the two
    // different things the liveness line is read to tell apart.
    if by_day.is_empty() {
        return Ok(false);
    }
    let mut wrote = false;
    for (day, day_rows) in by_day {
        let existing: Option<(Vec<u8>, i64)> = conn
            .query_row(
                "SELECT rows, updated_ms FROM chunks_v2
                 WHERE exchange=?1 AND market=?2 AND kind=?3 AND day=?4",
                rusqlite::params![exchange, market, kind_min, day],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok();
        let day_start = day * DAY_MS;
        let mut merged: BTreeMap<u32, ChartCandle> = BTreeMap::new();
        if let Some((blob, _)) = &existing {
            for c in unpack_rows_v2(blob, day_start) {
                merged.insert((c.t_open_ms as i64 - day_start) as u32, c);
            }
        }
        let stamp = if keep_existing {
            let legacy = legacy_offsets(conn, exchange, market, kind_min, day);
            let mut added = false;
            for r in day_rows {
                let key = (r.t_open_ms as i64 - day_start) as u32;
                if !legacy.contains(&key) && !merged.contains_key(&key) {
                    merged.insert(key, *r);
                    added = true;
                }
            }
            if !added {
                continue;
            }
            existing.as_ref().map_or(now, |(_, stored_ms)| *stored_ms)
        } else {
            for r in day_rows {
                merged.insert((r.t_open_ms as i64 - day_start) as u32, *r);
            }
            now
        };
        let blob = pack_rows_v2(merged.values(), day_start);
        let unchanged = !keep_existing
            && existing.as_ref().is_some_and(|(stored, stored_ms)| {
                *stored == blob
                    && !legacy_day_is_newer(conn, exchange, market, kind_min, day, *stored_ms)
            });
        if unchanged {
            continue;
        }
        conn.execute(
            "INSERT OR REPLACE INTO chunks_v2(exchange, market, kind, day, rows, updated_ms)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![exchange, market, kind_min, day, blob, stamp],
        )?;
        wrote = true;
    }
    Ok(wrote)
}

/// Day offsets of the rows the legacy `chunks` table holds for one day; empty when it has none or
/// the row cannot be read. Only the offsets matter here, so the volume reading is irrelevant.
fn legacy_offsets(
    conn: &rusqlite::Connection,
    exchange: &str,
    market: &str,
    kind_min: u32,
    day: i64,
) -> std::collections::BTreeSet<u32> {
    let day_start = day * DAY_MS;
    conn.query_row(
        "SELECT rows FROM chunks WHERE exchange=?1 AND market=?2 AND kind=?3 AND day=?4",
        rusqlite::params![exchange, market, kind_min, day],
        |r| r.get::<_, Vec<u8>>(0),
    )
    .map(|blob| {
        unpack_rows_v1(&blob, day_start, false)
            .iter()
            .map(|c| (c.t_open_ms as i64 - day_start) as u32)
            .collect()
    })
    .unwrap_or_default()
}

/// Whether the legacy `chunks` row of one day was written after the `chunks_v2` row stamped
/// `v2_updated_ms` — the downgrade case in which [`read_rows`] lets the legacy row win, so an
/// unchanged v2 day must still be rewritten to win back (see [`upsert_one`]). A missing or
/// unreadable legacy row is not newer.
fn legacy_day_is_newer(
    conn: &rusqlite::Connection,
    exchange: &str,
    market: &str,
    kind_min: u32,
    day: i64,
    v2_updated_ms: i64,
) -> bool {
    conn.query_row(
        "SELECT updated_ms FROM chunks WHERE exchange=?1 AND market=?2 AND kind=?3 AND day=?4",
        rusqlite::params![exchange, market, kind_min, day],
        |r| r.get::<_, i64>(0),
    )
    .is_ok_and(|v1_ms| v1_ms > v2_updated_ms)
}

/// Reads rows for one key across both tables, merging v1 under v2 per bucket offset.
///
/// v1 (`chunks`) is read-only and never gets a real turnover figure, so its rows are decoded
/// with an estimate. v2 (`chunks_v2`) is the write target and preserves the turnover available at
/// write time: a real figure from a source that reports one, or an OHLC4 estimate otherwise. Both
/// are queried by day, each carrying its own `updated_ms`, and merged into ONE
/// `BTreeMap<u32, ChartCandle>` PER DAY: normally v1 inserted first and v2 second, so a v2 row at
/// the same offset overrides its v1 counterpart — the same "newer overrides older" rule
/// [`upsert_one`] already applies within v2 alone. **The one exception is a DOWNGRADE**: an older
/// executable that has never heard of `chunks_v2` writes fresh data into `chunks` only, so on a
/// day where the v1 chunk's `updated_ms` is NEWER than v2's, the insertion order is reversed (v2
/// first, v1 second) so that fresher v1 data wins instead of being silently shadowed by a stale
/// v2 chunk. A day present in only one table is unaffected either way.
pub(super) fn read_rows(
    conn: &rusqlite::Connection,
    exchange: &str,
    market: &str,
    kind_min: u32,
    from_ms: i64,
    to_ms: i64,
) -> rusqlite::Result<Vec<ChartCandle>> {
    read_selected_rows(conn, exchange, market, kind_min, from_ms, to_ms, None)
}

/// Avoid decoding unrelated days or building a month-sized result for sparse minute checks.
fn read_selected_rows(
    conn: &rusqlite::Connection,
    exchange: &str,
    market: &str,
    kind_min: u32,
    from_ms: i64,
    to_ms: i64,
    selected: Option<&HashSet<i64>>,
) -> rusqlite::Result<Vec<ChartCandle>> {
    let days = selected.map(|times| times.iter().map(|t| t / DAY_MS).collect::<HashSet<_>>());
    let from_day = from_ms / DAY_MS;
    let to_day = to_ms / DAY_MS;
    let mut v1_chunks: BTreeMap<i64, (Vec<u8>, i64)> = BTreeMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT day, rows, updated_ms FROM chunks
             WHERE exchange=?1 AND market=?2 AND kind=?3 AND day BETWEEN ?4 AND ?5",
        )?;
        let mut q = stmt.query(rusqlite::params![
            exchange, market, kind_min, from_day, to_day
        ])?;
        while let Some(row) = q.next()? {
            let day = row.get(0)?;
            if days.as_ref().is_none_or(|days| days.contains(&day)) {
                v1_chunks.insert(day, (row.get(1)?, row.get(2)?));
            }
        }
    }
    let mut v2_chunks: BTreeMap<i64, (Vec<u8>, i64)> = BTreeMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT day, rows, updated_ms FROM chunks_v2
             WHERE exchange=?1 AND market=?2 AND kind=?3 AND day BETWEEN ?4 AND ?5",
        )?;
        let mut q = stmt.query(rusqlite::params![
            exchange, market, kind_min, from_day, to_day
        ])?;
        while let Some(row) = q.next()? {
            let day = row.get(0)?;
            if days.as_ref().is_none_or(|days| days.contains(&day)) {
                v2_chunks.insert(day, (row.get(1)?, row.get(2)?));
            }
        }
    }
    let days: std::collections::BTreeSet<i64> =
        v1_chunks.keys().chain(v2_chunks.keys()).copied().collect();
    let v1_volume_is_quote = legacy_volume_is_quote(exchange, kind_min);
    let wanted =
        |row: &ChartCandle| selected.is_none_or(|times| times.contains(&(row.t_open_ms as i64)));
    let mut out = Vec::new();
    for day in days {
        let day_start = day * DAY_MS;
        let v1 = v1_chunks.get(&day);
        let v2 = v2_chunks.get(&day);
        // v1 newer than v2 only happens after a downgrade wrote fresh data an upgraded build never
        // saw; insert it SECOND there so it wins, instead of the normal v1-then-v2 order.
        let v1_is_newer = match (v1, v2) {
            (Some((_, v1_ms)), Some((_, v2_ms))) => v1_ms > v2_ms,
            _ => false,
        };
        let mut merged: BTreeMap<u32, ChartCandle> = BTreeMap::new();
        let insert_v1 = |merged: &mut BTreeMap<u32, ChartCandle>| {
            if let Some((blob, _)) = v1 {
                for c in unpack_rows_v1(blob, day_start, v1_volume_is_quote)
                    .into_iter()
                    .filter(wanted)
                {
                    merged.insert((c.t_open_ms as i64 - day_start) as u32, c);
                }
            }
        };
        let insert_v2 = |merged: &mut BTreeMap<u32, ChartCandle>| {
            if let Some((blob, _)) = v2 {
                for c in unpack_rows_v2(blob, day_start).into_iter().filter(wanted) {
                    merged.insert((c.t_open_ms as i64 - day_start) as u32, c);
                }
            }
        };
        if v1_is_newer {
            insert_v2(&mut merged);
            insert_v1(&mut merged);
        } else {
            insert_v1(&mut merged);
            insert_v2(&mut merged);
        }
        for c in merged.into_values() {
            let t = c.t_open_ms as i64;
            if t >= from_ms && t <= to_ms {
                out.push(c);
            }
        }
    }
    Ok(out)
}

/// Packs rows into the `chunks_v2` 28-byte-per-row layout: `u32 offset_ms + 6×f32`, the sixth
/// being `quote_volume`. Rows arrive already carrying a real or estimated turnover value, so this
/// writes it as-is rather than computing anything.
fn pack_rows_v2<'a>(rows: impl Iterator<Item = &'a ChartCandle>, day_start: i64) -> Vec<u8> {
    let mut out = Vec::new();
    for r in rows {
        out.extend_from_slice(&((r.t_open_ms as i64 - day_start) as u32).to_le_bytes());
        for v in [r.open, r.high, r.low, r.close, r.volume, r.quote_volume] {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    out
}

/// Unpacks `chunks_v2`'s 28-byte rows, reading the stored `quote_volume` directly.
fn unpack_rows_v2(blob: &[u8], day_start: i64) -> Vec<ChartCandle> {
    let mut out = Vec::with_capacity(blob.len() / ROW_BYTES_V2);
    for chunk in blob.chunks_exact(ROW_BYTES_V2) {
        let off = u32::from_le_bytes(chunk[0..4].try_into().unwrap());
        let f = |i: usize| f32::from_le_bytes(chunk[i..i + 4].try_into().unwrap());
        out.push(ChartCandle {
            t_open_ms: (day_start + off as i64) as f64,
            open: f(4),
            high: f(8),
            low: f(12),
            close: f(16),
            volume: f(20),
            quote_volume: f(24),
        });
    }
    out
}

/// Unpacks the legacy `chunks` table's 24-byte rows, which carry a single wire `volume` figure
/// and no turnover of their own.
///
/// Pure byte decoder: no venue knowledge, no string parsing — `volume_is_quote` is resolved by
/// the caller ([`legacy_volume_is_quote`]) from the key this blob was read under. When `false`,
/// `volume` is taken as base and `quote_volume` is the OHLC4 estimate, exactly as before this
/// flag existed. When `true`, the stored `volume` slot IS quote money: `quote_volume` becomes
/// that figure and `volume` becomes the OHLC4-derived base estimate — see
/// [`crate::candles::split_wire_volume`] for the arithmetic and its error bound.
fn unpack_rows_v1(blob: &[u8], day_start: i64, volume_is_quote: bool) -> Vec<ChartCandle> {
    let mut out = Vec::with_capacity(blob.len() / ROW_BYTES_V1);
    for chunk in blob.chunks_exact(ROW_BYTES_V1) {
        let off = u32::from_le_bytes(chunk[0..4].try_into().unwrap());
        let f = |i: usize| f32::from_le_bytes(chunk[i..i + 4].try_into().unwrap());
        let (open, high, low, close, volume) = (f(4), f(8), f(12), f(16), f(20));
        let (volume, quote_volume) =
            candles::split_wire_volume(volume, open, high, low, close, volume_is_quote);
        out.push(ChartCandle {
            t_open_ms: (day_start + off as i64) as f64,
            open,
            high,
            low,
            close,
            volume,
            quote_volume,
        });
    }
    out
}

/// Whether a v1 (`chunks`) row stored under this key has its wire `volume` slot in quote money
/// rather than base coins.
///
/// `true` only when ALL of: the part of `exchange` before `':'` parses as a `u8`; that code's
/// venue is quote-denominated ([`crate::venue::deep_volume_is_quote`]); and `kind_min` is one of
/// the COARSE kinds 30, 60, 240 or 1440.
///
/// # Why parsing the key here is sound
/// The `exchange` key format (`"{code}:{dex}"`) is defined by this module's own doc above
/// (see this module's schema description), so decoding it here is not reaching into a stranger's private format
/// — the cache already owns that string's shape.
///
/// # Why reinterpreting ONLY these kinds is sound
/// The coarse kinds 30/60/240/1440 have exactly ONE producer under the real exchange key:
/// `deep_row_candle`'s writeback (`history.rs:645-650` native backfill, `:834` deep response). All
/// three lenses of the goal's plan review independently re-derived and confirmed this. Kinds 1 and
/// 5 are deliberately EXCLUDED even on a quote-denominated venue: kind 1 is also written by
/// the trade replay's REST fetch, and kind 5 also by the background recorder's
/// tick aggregation (`source/refresh.rs:198-207`), and a persisted row cannot say which producer
/// wrote it — reinterpreting it would be a coin flip. Those two age out in 30 and 15 days
/// (`retention_days`) and are superseded by correct v2 rows the next time a deep response arrives,
/// so the bounded staleness is left alone rather than guessed at. A magnitude heuristic ("does
/// `quote_volume` look like `estimate_quote_volume(volume, ..)`?") is REJECTED for the same
/// producer-ambiguous rows: EVERY v1 row satisfies it trivially, since v1 stores no turnover of
/// its own, and it would also misfire on legitimate base-denominated v2 rows.
///
/// An unknown or unparsable exchange code returns `false`, which keeps the shipped fixture
/// (`crates/moon-core/fixtures/chart-ace/klines.sqlite`, code `200`, `venue(200) == None`) byte-for-byte unchanged.
///
/// `chunks_v2` rows are NEVER reinterpreted on read: a v2 row stores both volumes. The v2 rows
/// written with the wrong unit are fixed once, in place or by deletion (module doc, `repair`).
fn legacy_volume_is_quote(exchange: &str, kind_min: u32) -> bool {
    let quote_kind = matches!(kind_min, 30 | 60 | 240 | 1440);
    let quote_venue = exchange
        .split(':')
        .next()
        .and_then(|s| s.parse::<u8>().ok())
        .map(crate::venue::deep_volume_is_quote)
        .unwrap_or(false);
    quote_kind && quote_venue
}

pub use kept::{KeptDay, MinuteInventory, TapesHeld};

#[cfg(test)]
mod tests;
