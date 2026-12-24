//! Price recorder: the market list's prices — bid, ask, mark and funding — around every trade,
//! filed into `market_prices.sqlite` by one mechanism on the terminal and on the station.
//!
//! # Why a recorder of its own
//!
//! The core sends its market list about every two seconds (`UpdateMarketsList`): per market the
//! bid and ask, the mark price with a flag saying the core has one, and funding. The client keeps
//! only the latest list, and its retained rings, where they exist, live in memory alone: after a
//! restart a closed trade has no mark left anywhere, and the core's chart archive never carried
//! it. So the mark before an entry exists only if it was already held when the entry came. That is
//! what this module does: it holds a short ring of every market ([`ring`]) and files the part each
//! trade needs ([`plan`]) as the trade goes, from before its entry to after its exit.
//!
//! # Where the lists come from
//!
//! Every core's client receives its core's list; one core per exchange and account currency is
//! the source ([`source`]), read right after the list was applied, before any filter of the station's
//! (the host feed adapter). Rows are taken as they arrived — nothing is recomputed, nothing
//! interpolated. Only markets with a mark are kept, so spot drops out by itself.
//!
//! # What lands on disk
//!
//! Per `(exchange, market)`, the union of its trades' windows, in segments of the stretch the lists
//! vouch for ([`store`]). A list that stops arriving leaves an honest gap: the segment ends and the
//! next begins when lists come again. Retention follows the tape's settings: a station drops what
//! is older than its tape's age limit, and either host drops the oldest first only when its disk
//! reaches the shared reserve ([`crate::disk`]), as the tape does, and on a terminal never what lies
//! over a tape it holds ([`RuntimeConfig::tapes`]) — so the file holds as far back as the tape. Emulator trades are recorded only while the tape records them, and when a switch
//! narrows, the tape's own retention pass hands its keep map here ([`Runtime::apply_keep`]), so the price
//! history of the trades the tape drops goes with it.
//!
//! # Hosts
//!
//! The terminal and the station's `Account` profile. A `Reports` station builds its clients
//! without the periodic list, so there is nothing to record and nothing here starts.
//!
//! One thread owns the rings, the plans and the writer; nothing here touches the GUI.
//!
//! # From the station
//!
//! A station records while the terminal is off. Once per run the terminal asks it for what its
//! own file lacks and files the answer beside its own segments ([`remote`]).

/// Keep the root and child logging targets compatible with existing application filters.
macro_rules! legacy_log_target {
    () => {
        "moon_core::market::price_recorder"
    };
    ($child:literal) => {
        concat!(legacy_log_target!(), "::", $child)
    };
}

mod codec;
mod lines;
mod plan;
pub mod remote;
mod ring;
#[doc(hidden)]
pub mod source;
mod store;

pub use lines::{StoredPriceLines, StoredPriceSpan, load_lines_at};
#[doc(hidden)]
pub use plan::Window;
#[doc(hidden)]
pub use ring::Row;
pub use store::{FundingRate, PriceSample, PriceSpan, read_at, read_bounded_at};

/// Basename shared by the terminal and station price databases.
pub const MARKET_PRICES_DB_FILE: &str = "market_prices.sqlite";

/// Keep the established application diagnostic target when embedded by the host.
const LOG_TARGET: &str = legacy_log_target!();

/// File two samples and a funding change using the live store's encoder and transaction.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn write_golden_fixture(
    path: &std::path::Path,
    exchange: &str,
    market: &str,
    start: i64,
) -> anyhow::Result<()> {
    let mut store = Store::open(path)?;
    let bytes = store.write(&[Filed {
        exchange: exchange.into(),
        market: market.into(),
        segment: ring::Segment {
            from_ms: start,
            to_ms: start + 4_000,
            points: vec![
                ring::Point {
                    t_ms: start,
                    bid: 10.0,
                    ask: 10.5,
                    mark: 10.25,
                },
                ring::Point {
                    t_ms: start + 2_000,
                    bid: 11.0,
                    ask: 11.5,
                    mark: 11.25,
                },
            ],
            funding: vec![ring::Funding {
                t_ms: start + 2_000,
                rate: -0.00025,
                next_ms: start + 28_800_000,
            }],
        },
    }])?;
    anyhow::ensure!(bytes > 0, "price fixture wrote no data");
    Ok(())
}

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use plan::KeyPlan;
use ring::ExchangeRing;
use store::{Filed, Packed, Store};

/// Headless quote writes share the price codec and never replace evidence already held on disk.
pub(crate) struct QuoteStore(Store);

impl QuoteStore {
    /// Keep the carried quote at the lower bound and no sample past either edge.
    pub(crate) fn read(
        &self,
        exchange: &str,
        market: &str,
        from: i64,
        to: i64,
    ) -> rusqlite::Result<Vec<PriceSpan>> {
        self.0.read_clipped(exchange, market, from, to)
    }

    /// Open the same schema as the hosted price recorder.
    pub(crate) fn open(path: &std::path::Path) -> rusqlite::Result<Self> {
        Store::open(path).map(Self)
    }

    /// File singleton stretches because a set of snapshots does not attest to the gaps.
    pub(crate) fn write(
        &mut self,
        exchange: &str,
        market: &str,
        samples: &[PriceSample],
    ) -> anyhow::Result<()> {
        let mut packed = Vec::with_capacity(samples.len());
        for sample in samples {
            anyhow::ensure!(
                [sample.bid, sample.ask, sample.mark]
                    .into_iter()
                    .all(f64::is_finite)
                    && sample
                        .funding
                        .is_none_or(|funding| funding.rate.is_finite()),
                "quote contains a non-finite value"
            );
            let segment = ring::Segment {
                from_ms: sample.t_ms,
                to_ms: sample.t_ms,
                points: vec![ring::Point {
                    t_ms: sample.t_ms,
                    bid: sample.bid,
                    ask: sample.ask,
                    mark: sample.mark,
                }],
                funding: sample
                    .funding
                    .map(|funding| ring::Funding {
                        t_ms: sample.t_ms,
                        rate: funding.rate,
                        next_ms: funding.next_ms,
                    })
                    .into_iter()
                    .collect(),
            };
            packed.push(Packed {
                exchange: exchange.to_owned(),
                market: market.to_owned(),
                from_ms: sample.t_ms,
                to_ms: sample.t_ms,
                data: codec::encode(&segment),
            });
        }
        self.0.insert_packed(&packed)?;
        Ok(())
    }
}

use crate::ids::KeepMap;
use crate::ids::TradeId;
use crate::store::trade::{SavedStretches, Spared, Words};
use moon_tape_model::coverage::Coverage;

/// What the file may hold in use: its size on disk plus what the disk can still spare above the
/// shared reserve, the tape's own rule ([`crate::disk`]). Below the reserve the ceiling falls under
/// the file's size by the shortfall, and retention frees that much, oldest end first. Freed pages
/// stay in the file and take the next writes, so the disk figure does not move and the next pass
/// finds nothing more to free: the file stops growing, save by what [`Store::trim`] spares. A disk
/// that cannot be measured imposes no ceiling.
///
/// Args:
///     file: Bytes of the file's pages, free ones included.
///     disk: `(free, total)` of the file's filesystem, when it could be measured.
fn ceiling(file: u64, disk: Option<(u64, u64)>) -> u64 {
    match disk {
        Some((free, total)) if total != 0 => file
            .saturating_add(free)
            .saturating_sub(crate::disk::reserve(total)),
        _ => u64::MAX,
    }
}

/// How often the thread looks at its queues.
const TICK: Duration = Duration::from_millis(250);
/// How often what is due is filed. Under [`RING_SPARE_MS`], so nothing due leaves the ring first.
const FLUSH_EVERY: Duration = Duration::from_secs(30);
/// A list stamped this close to a flush may still be on its way: the flush stops short of it.
const SETTLE_MS: i64 = 1_000;
/// The ring holds the tape's margin before an entry, but never more than this: at the longest
/// margin (two hours) a ring of every market would take hundreds of megabytes.
const LOOKBACK_CAP_MS: i64 = 600_000;
/// Ring depth past the margin: a report row may reach the recorder some seconds after the fill,
/// and a flush is up to [`FLUSH_EVERY`] away.
const RING_SPARE_MS: i64 = 60_000;
/// Kept past the tape's tail after an exit.
const TAIL_EXTRA_MS: i64 = 10_000;

/// How often retention runs; the first pass comes a minute after start.
const RETENTION_EVERY: Duration = Duration::from_secs(600);
/// How often the summary line is written to the application log.
const SUMMARY_EVERY: Duration = Duration::from_secs(300);
/// Lists queued for the thread. A full queue drops the list and breaks that currency group's run.
const PRICE_QUEUE: usize = 256;
/// Segments a failing file may hold back for the next flush; past it the oldest are lost.
const MAX_UNFILED: usize = 5_000;
/// An idle recorder writes its summary line only every this many periods (hourly).
const IDLE_SUMMARY_EVERY: u32 = 12;

/// Host policy read at the same points as the price writer consumes it.
#[derive(Clone, Copy)]
#[doc(hidden)]
pub struct RuntimeConfig {
    /// Resolve the file on the writer thread, including any host migrations.
    pub database_path: fn() -> PathBuf,
    /// Read the tape window in force right now.
    pub window: fn() -> Window,
    /// Read the host retention cutoff for the supplied Unix timestamp.
    pub retention_edge_ms: fn(i64) -> Option<i64>,
    /// Every stretch of prints a run may read the prices over: the size ceiling leaves them, and
    /// deletes nothing while this fails. Empty on a host whose tapes no run reads.
    pub tapes: SavedStretches,
}

impl RuntimeConfig {
    /// Read the latest tape window and keep the price writer's extra tail.
    fn current_window(self) -> Window {
        let mut window = (self.window)();
        window.tail_ms = window.tail_ms.saturating_add(TAIL_EXTRA_MS);
        window
    }
}

/// Access to the queues of the configured process writer.
#[derive(Clone, Copy)]
#[doc(hidden)]
pub struct Runtime<'a>(&'a Tx);

impl Runtime<'_> {
    /// Queue the elected group's rows while keeping full-queue gap tracking in the writer.
    pub fn record_prices(self, exchange: Arc<str>, t_ms: i64, rows: Vec<Row>) {
        self.queue_prices(exchange, t_ms, rows, false);
    }

    /// Queue the next observed list for a group after the producer missed one or more lists.
    /// The writer cuts the prior run at its last observed list when filing the queued coverage.
    pub fn record_prices_after_gap(self, exchange: Arc<str>, t_ms: i64, rows: Vec<Row>) {
        self.queue_prices(exchange, t_ms, rows, true);
    }

    /// Use the same bounded queue for ordinary and explicitly discontinuous lists.
    fn queue_prices(self, exchange: Arc<str>, t_ms: i64, rows: Vec<Row>, broken: bool) {
        send_prices(
            self.0,
            Batch {
                exchange,
                t_ms,
                rows,
                broken,
            },
        );
    }

    /// Keep a trade's pre-entry run once an open event reaches the writer.
    pub fn trade_opened(self, exchange: &str, market: &str, trade: TradeId, open_ms: i64) {
        send(
            self.0,
            Cmd::Opened {
                key: (exchange.to_owned(), market.to_owned()),
                trade,
                open_ms,
            },
        );
    }

    /// Set the end of the trade's recording window on close.
    pub fn trade_closed(
        self,
        exchange: &str,
        market: &str,
        trade: TradeId,
        open_ms: i64,
        close_ms: i64,
    ) {
        send(
            self.0,
            Cmd::Closed {
                key: (exchange.to_owned(), market.to_owned()),
                trade,
                open_ms,
                close_ms,
            },
        );
    }

    /// Forget a trade the active host policy excludes.
    pub fn drop_trade(self, exchange: &str, market: &str, trade: TradeId) {
        send(
            self.0,
            Cmd::Dropped {
                key: (exchange.to_owned(), market.to_owned()),
                trade,
            },
        );
    }

    /// Apply the tape retention pass's keep map from the ordered event queue.
    pub fn apply_keep(self, keep: Arc<KeepMap>) {
        send(self.0, Cmd::Keep(keep));
    }
}

/// `(exchange key, market)`.
type Key = (String, String);

/// One list of one exchange and currency group, using its stable in-memory group key.
struct Batch {
    exchange: Arc<str>,
    t_ms: i64,
    rows: Vec<Row>,
    /// A list of this group before this one was lost by the producer or on a full queue.
    broken: bool,
}

enum Cmd {
    Opened {
        key: Key,
        trade: TradeId,
        open_ms: i64,
    },
    Closed {
        key: Key,
        trade: TradeId,
        open_ms: i64,
        close_ms: i64,
    },
    /// An emulator trade the tape leaves out closed: forget it.
    Dropped {
        key: Key,
        trade: TradeId,
    },
    /// The tape's retention keep map, built under a narrowed emulator or tuner-only switch.
    Keep(Arc<KeepMap>),
    Shutdown(Sender<Result<(), ShutdownError>>),
}

/// Trade events are rare and never dropped; lists are bounded.
struct Tx {
    events: Sender<Cmd>,
    prices: SyncSender<Batch>,
    config: RuntimeConfig,
    path: Arc<OnceLock<PathBuf>>,
    worker: std::thread::JoinHandle<()>,
    shared: Arc<PriceState>,
}

/// A lazily started writer and the watermarks of its own queue.
#[derive(Default)]
pub struct Writer {
    tx: OnceLock<Option<Tx>>,
    shared: Arc<PriceState>,
}

/// Why the price writer could not confirm a complete final flush.
#[derive(Debug)]
pub enum ShutdownError {
    /// The writer did not answer within the caller's timeout.
    TimedOut,
    /// The writer's channel closed without a final result.
    Disconnected,
    /// The price database rejected the last batch and segments remained unfiled.
    Unfiled {
        /// How many segments remained queued when the writer stopped.
        segments: usize,
        /// The database error from the last filing attempt.
        source: rusqlite::Error,
    },
}

impl std::fmt::Display for ShutdownError {
    /// Describe the shutdown outcome for host logs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TimedOut => f.write_str("timed out waiting for the recorder"),
            Self::Disconnected => f.write_str("recorder disconnected without a final result"),
            Self::Unfiled { segments, source } => {
                write!(f, "{segments} segments remained unfiled: {source}")
            }
        }
    }
}

impl std::error::Error for ShutdownError {
    /// Preserve the underlying database failure for callers that inspect the error chain.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Unfiled { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl Writer {
    /// Start this writer or reopen its handle under the same policy.
    /// If the database lease cannot be acquired, price recording stays off for this session.
    pub fn start(&self, config: RuntimeConfig) -> std::io::Result<Runtime<'_>> {
        tx(self, config).map(Runtime)
    }

    /// The oldest list queued by this writer for the requested currency group.
    pub fn recording_since_ms(&self, exchange_key: &str) -> Option<i64> {
        self.shared.recording_since_ms(exchange_key)
    }

    /// File what is due up to now and stop within the caller's wait budget.
    /// An inactive recorder succeeds immediately. A failed final write, timeout, or disconnect
    /// is returned to the caller.
    pub fn shutdown(&self, timeout: Duration) -> Result<(), ShutdownError> {
        let Some(Some(tx)) = self.tx.get() else {
            return Ok(());
        };
        let (reply, done) = mpsc::channel();
        tx.events
            .send(Cmd::Shutdown(reply))
            .map_err(|_| ShutdownError::Disconnected)?;
        done.recv_timeout(timeout).map_err(|error| match error {
            RecvTimeoutError::Timeout => ShutdownError::TimedOut,
            RecvTimeoutError::Disconnected => ShutdownError::Disconnected,
        })?
    }
}

/// Queue metadata shared by a writer and its producers.
#[derive(Default)]
struct PriceState {
    dropped: Mutex<Vec<Arc<str>>>,
    dropped_lists: AtomicU64,
    recording_since: Mutex<Vec<(Arc<str>, i64)>>,
}

impl PriceState {
    /// The earliest queued stamp for the currency group addressed by this storage key.
    /// A coarse key denotes the current primary group; `None` means no list for that group yet.
    ///
    /// A list is stamped by the process clock when it arrives, an exchange's ring vouches only from
    /// its own first list, and a filed segment starts at one of its points or later — so nothing this
    /// process files for that exchange speaks for ground before this moment. The price pull reads it
    /// to take everything older from the station, rather than leave the stretch between its own edge
    /// and this start empty for the whole run. Per exchange: one whose core connects later starts
    /// later. The underlying timestamps use stable currency identities even when the primary changes.
    pub fn recording_since_ms(&self, exchange_key: &str) -> Option<i64> {
        let group = source::recording_key(exchange_key);
        self.recording_since
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .find(|(exchange, _)| exchange.as_ref() == group.as_str())
            .map(|&(_, since)| since)
    }

    /// Note a list of `exchange` stamped `t_ms` as queued.
    fn note_recording(&self, exchange: &Arc<str>, t_ms: i64) {
        let mut since = self
            .recording_since
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match since.iter_mut().find(|(e, _)| e == exchange) {
            Some((_, first)) => *first = (*first).min(t_ms),
            None => since.push((exchange.clone(), t_ms)),
        }
    }
}

/// Start the writer once. Later callers must match its file and policy before receiving its queues.
fn tx(writer: &Writer, config: RuntimeConfig) -> std::io::Result<&Tx> {
    let mut started = false;
    let mut startup_error = None;
    let active =
        writer
            .tx
            .get_or_init(|| {
                started = true;
                let (events, events_rx) = mpsc::channel();
                let (prices, prices_rx) = mpsc::sync_channel(PRICE_QUEUE);
                let (ready, opened) = mpsc::channel();
                let path = Arc::new(OnceLock::new());
                let writer_path = path.clone();
                let shared = writer.shared.clone();
                let run_shared = shared.clone();
                #[cfg(any(test, feature = "test-support"))]
                let clock = crate::clock::frozen_clock();
                let worker = std::thread::Builder::new()
                .name("price-recorder".into())
                .spawn(move || {
                    #[cfg(any(test, feature = "test-support"))]
                    let _clock = crate::clock::freeze_clock(clock);
                    let path = writer_path.get_or_init(|| resolve_config_path(config));
                    match crate::sqlite::lease::PathLease::acquire(path) {
                        Ok(lease) => {
                            let _ = ready.send(Ok(()));
                            run(&events_rx, &prices_rx, config, path.clone(), &run_shared, lease);
                        }
                        Err(error) => {
                            log::error!(
                                target: LOG_TARGET,
                                "could not acquire price store lease ({}): {error}; price recording is off for this session",
                                path.display(),
                            );
                            let _ = ready.send(Err(error));
                        }
                    }
                })
                .map_err(
                    |e| log::warn!(target: LOG_TARGET, "price recorder thread not started: {e}"),
                )
                .ok()?;
                match opened.recv() {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        startup_error = Some(error);
                        let _ = worker.join();
                        return None;
                    }
                    Err(_) => {
                        let _ = worker.join();
                        return None;
                    }
                }
                Some(Tx {
                    events,
                    prices,
                    config,
                    path,
                    worker,
                    shared,
                })
            })
            .as_ref()
            .ok_or_else(|| {
                startup_error
                    .unwrap_or_else(|| std::io::Error::other("price recorder thread not started"))
            })?;
    if !started
        && (!std::ptr::fn_addr_eq(active.config.window, config.window)
            || !std::ptr::fn_addr_eq(active.config.retention_edge_ms, config.retention_edge_ms)
            || !std::ptr::fn_addr_eq(active.config.tapes, config.tapes)
            || !same_path(
                active
                    .path
                    .get_or_init(|| resolve_config_path(active.config)),
                &resolve_config_path(config),
            ))
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "price recorder is already running with a different configuration",
        ));
    }
    Ok(active)
}

/// Pin a relative path to the working directory when the resolver is evaluated.
fn resolve_config_path(config: RuntimeConfig) -> PathBuf {
    let path = (config.database_path)();
    if path == std::path::Path::new(":memory:") {
        return path;
    }
    std::path::absolute(&path).unwrap_or(path)
}

/// Match the configured path or an alias of the same existing file.
fn same_path(left: &std::path::Path, right: &std::path::Path) -> bool {
    left == right || matches!((left.canonicalize(), right.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// Whether the caller is reading the file whose in-flight ground the writer owns.
impl Writer {
    fn owns_path(&self, path: &std::path::Path) -> bool {
        self.tx
            .get()
            .and_then(Option::as_ref)
            .is_some_and(|active| {
                !active.worker.is_finished()
                    && active
                        .path
                        .get()
                        .is_some_and(|current| same_path(current, path))
            })
    }
}

/// Send a trade or retention event without dropping it on a full price queue.
fn send(tx: &Tx, cmd: Cmd) {
    let _ = tx.events.send(cmd);
}

/// Queue a list without stalling the feed and mark the next list if this one drops.
fn send_prices(tx: &Tx, mut batch: Batch) {
    // The mark rides on the first list that gets through after the loss, so the run breaks at
    // the seam where lists are actually missing, not at whatever the queue held before.
    let mut dropped = tx
        .shared
        .dropped
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let marked = dropped.iter().position(|e| *e == batch.exchange);
    batch.broken |= marked.is_some();
    let (exchange, t_ms) = (batch.exchange.clone(), batch.t_ms);
    match tx.prices.try_send(batch) {
        Ok(()) => {
            tx.shared.note_recording(&exchange, t_ms);
            if let Some(at) = marked {
                dropped.swap_remove(at);
            }
        }
        Err(TrySendError::Full(batch)) => {
            if marked.is_none() {
                dropped.push(batch.exchange);
            }
            tx.shared.dropped_lists.fetch_add(1, Ordering::Relaxed);
        }
        Err(TrySendError::Disconnected(_)) => {}
    }
}

/// The longest stretch one filed segment can speak for: a flush files ground the ring still holds,
/// and a pulled or cut piece is a part of such a segment. Bounds the purge's index seek.
const MAX_SEGMENT_MS: i64 = LOOKBACK_CAP_MS + RING_SPARE_MS + 2 * FLUSH_EVERY.as_millis() as i64;

/// How far back the ring reaches under a margin.
fn ring_depth_ms(margin_ms: i64) -> i64 {
    margin_ms.clamp(0, LOOKBACK_CAP_MS) + RING_SPARE_MS
}

/// Own the rings and store on the worker thread and read the host policy lazily.
fn run(
    events: &Receiver<Cmd>,
    prices: &Receiver<Batch>,
    config: RuntimeConfig,
    path: PathBuf,
    shared: &PriceState,
    lease: Option<crate::sqlite::lease::PathLease>,
) {
    let store = match Store::open(&path) {
        Ok(store) => {
            log::info!(target: LOG_TARGET, "price recorder: started ({})", path.display());
            Some(store)
        }
        Err(e) => {
            log::error!(target: LOG_TARGET, "price recorder: cannot open {}: {e}", path.display());
            None
        }
    };
    let mut rec = Recorder::new(store);
    let words = Words {
        target: LOG_TARGET,
        file: "price recorder",
        owner: "tapes held or still to come",
    };
    let mut spared = Spared::of(config.tapes, words);
    rec.path = Some(path);
    let started = Instant::now();
    let mut next_flush = started + FLUSH_EVERY;
    let mut next_retention = started + Duration::from_secs(60);
    let mut next_summary = started + SUMMARY_EVERY;
    let mut cmds = Vec::new();
    loop {
        match events.recv_timeout(TICK) {
            Ok(cmd) => cmds.push(cmd),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        cmds.extend(events.try_iter());
        for batch in prices.try_iter() {
            rec.list(batch);
        }
        let now_ms = crate::clock::now_unix_ms_i64();
        for cmd in cmds.drain(..) {
            match cmd {
                Cmd::Opened {
                    key,
                    trade,
                    open_ms,
                } => rec.plan(key).opened(trade, open_ms),
                Cmd::Closed {
                    key,
                    trade,
                    open_ms,
                    close_ms,
                } => rec.plan(key).closed(trade, open_ms, close_ms),
                Cmd::Dropped { key, trade } => {
                    if let Some(plan) = rec.keys.get_mut(&key) {
                        plan.forget(trade);
                    }
                }
                Cmd::Keep(keep) => rec.apply_keep(&keep),
                Cmd::Shutdown(reply) => {
                    let result =
                        rec.flush(now_ms, now_ms, config.current_window())
                            .map_err(|source| ShutdownError::Unfiled {
                                segments: rec.unfiled.len(),
                                source,
                            });
                    rec.summary(true, &shared.dropped_lists);
                    drop(rec);
                    drop(lease);
                    let _ = reply.send(result);
                    return;
                }
            }
        }
        let now = Instant::now();
        if now >= next_flush {
            next_flush = now + FLUSH_EVERY;
            // The failed batch remains queued for the next flush.
            let _ = rec.flush(now_ms, now_ms - SETTLE_MS, config.current_window());
        }
        if now >= next_retention {
            next_retention = now + RETENTION_EVERY;
            rec.retention(now_ms, config.retention_edge_ms, &mut spared);
        }
        if now >= next_summary {
            next_summary = now + SUMMARY_EVERY;
            rec.summary(false, &shared.dropped_lists);
        }
    }
}

/// Counters for the summary line, reset with each line except where noted.
#[derive(Default)]
struct Stats {
    lists: u64,
    points: u64,
    segments: u64,
    bytes: u64,
    /// Milliseconds a trade needed that no list vouched for: before the ring, or a gap.
    lost_ms: i64,
    /// Due stretches of a market the lists carry nothing for (a spot trade).
    no_data: u64,
    write_failed: u64,
    /// Segments a failing file held back past [`MAX_UNFILED`], lost for good.
    unfiled_lost: u64,
}

struct Recorder {
    store: Option<Store>,
    /// Where the store lives, to open it again after a failed open; `None` in tests.
    path: Option<PathBuf>,
    rings: HashMap<String, ExchangeRing>,
    keys: HashMap<Key, KeyPlan>,
    /// What done keys filed, while it can still overlap a new trade's window: a next trade of
    /// the same market must not file that ground a second time.
    recent: HashMap<Key, Coverage>,
    /// Segments the file refused, retried on the next flush.
    unfiled: Vec<Filed>,
    stats: Stats,
    /// Summary periods skipped while idle.
    idle_periods: u32,
}

impl Recorder {
    fn new(store: Option<Store>) -> Self {
        Self {
            store,
            path: None,
            rings: HashMap::new(),
            keys: HashMap::new(),
            recent: HashMap::new(),
            unfiled: Vec::new(),
            stats: Stats::default(),
            idle_periods: 0,
        }
    }

    /// The plan of `key`, taken up again with what its last done plan filed.
    fn plan(&mut self, key: Key) -> &mut KeyPlan {
        let recent = &mut self.recent;
        self.keys
            .entry(key)
            .or_insert_with_key(|key| KeyPlan::resuming(recent.remove(key).unwrap_or_default()))
    }

    /// Take one list into its exchange's ring.
    fn list(&mut self, batch: Batch) {
        let broken = batch.broken;
        if !self.rings.contains_key(&*batch.exchange) {
            self.rings
                .insert(batch.exchange.to_string(), ExchangeRing::default());
        }
        let Some(ring) = self.rings.get_mut(&*batch.exchange) else {
            return;
        };
        self.stats.points += ring.apply(batch.t_ms, batch.rows, broken) as u64;
        self.stats.lists += 1;
    }

    /// File every key's due ground up to `horizon_ms` and return any write failure.
    fn flush(&mut self, now_ms: i64, horizon_ms: i64, window: Window) -> rusqlite::Result<()> {
        let floor = now_ms.saturating_sub(ring_depth_ms(window.margin_ms));
        for ring in self.rings.values_mut() {
            ring.trim(floor);
        }
        let bounds = Coverage::one((floor, horizon_ms));
        let up_to_horizon = Coverage::one((i64::MIN, horizon_ms));
        let mut filed = Vec::new();
        let rings = &self.rings;
        let stats = &mut self.stats;
        let recent = &mut self.recent;
        // Filed ground older than the ring can never be due again: nothing is left to file it from.
        recent.retain(|_, settled| settled.hull().is_some_and(|(_, end)| end >= floor));
        self.keys.retain(|key, plan| {
            let (exchange, market) = key;
            plan.expire(now_ms);
            let due = plan.need(window).clip(&up_to_horizon).minus(&plan.settled);
            if !due.is_empty() {
                let (storage_key, ring_key) = source::market_keys(exchange, market);
                let ring = rings.get(ring_key.as_str());
                let valid = ring.map_or_else(Coverage::none, |r| r.valid(horizon_ms).clip(&bounds));
                let writable = due.clip(&valid);
                for &(from, to) in writable.spans() {
                    match ring.and_then(|r| r.segment(market, from, to)) {
                        Some(segment) => filed.push(Filed {
                            exchange: storage_key.clone(),
                            market: market.clone(),
                            segment,
                        }),
                        None => stats.no_data += 1,
                    }
                }
                stats.lost_ms += due.minus(&writable).width_ms();
                for &span in due.spans() {
                    plan.settled.add(span);
                }
            }
            if plan.done(window, horizon_ms) {
                recent.insert(key.clone(), std::mem::take(&mut plan.settled));
                return false;
            }
            true
        });
        self.file(filed)
    }

    /// Write `filed` behind whatever the file refused before; what it refuses now waits for the
    /// next flush. A store that never opened is tried again here.
    fn file(&mut self, mut filed: Vec<Filed>) -> rusqlite::Result<()> {
        let mut batch = std::mem::take(&mut self.unfiled);
        batch.append(&mut filed);
        if batch.is_empty() {
            return Ok(());
        }
        match self.write(&batch) {
            Ok(bytes) => {
                self.stats.segments += batch.len() as u64;
                self.stats.bytes += bytes as u64;
                Ok(())
            }
            Err(e) => {
                self.stats.write_failed += 1;
                log::warn!(
                    target: LOG_TARGET,
                    "price recorder: {} segments not filed yet: {e}",
                    batch.len()
                );
                if batch.len() > MAX_UNFILED {
                    let lost = batch.len() - MAX_UNFILED;
                    self.stats.unfiled_lost += lost as u64;
                    batch.drain(..lost);
                }
                self.unfiled = batch;
                Err(e)
            }
        }
    }

    /// Retry a failed database open and preserve the underlying failure for the caller.
    fn write(&mut self, batch: &[Filed]) -> rusqlite::Result<usize> {
        if let Some(store) = self.store.as_mut() {
            return store.write(batch);
        }
        let path = self
            .path
            .as_deref()
            .ok_or_else(|| rusqlite::Error::InvalidPath(PathBuf::new()))?;
        let mut store = Store::open(path)?;
        log::info!(target: LOG_TARGET, "price recorder: opened {} on retry", path.display());
        let result = store.write(batch);
        self.store = Some(store);
        result
    }

    /// Age (a station's tape limit) and disk retention.
    fn retention(
        &mut self,
        now_ms: i64,
        retention_edge_ms: fn(i64) -> Option<i64>,
        spared: &mut Spared,
    ) {
        let Some(store) = self.store.as_mut() else {
            return;
        };
        let edge = retention_edge_ms(now_ms);
        let file = match store.file_bytes() {
            Ok(file) => file,
            Err(e) => {
                log::warn!(target: LOG_TARGET, "price recorder: retention could not size the file: {e}");
                return;
            }
        };
        let disk = self
            .path
            .as_deref()
            .and_then(std::path::Path::parent)
            .and_then(crate::disk::disk_space);
        match store.trim(edge, ceiling(file, disk), spared, now_ms) {
            Ok(0) => {}
            Ok(rows) => {
                log::info!(target: LOG_TARGET, "price recorder: retention removed {rows} segments")
            }
            Err(e) => log::warn!(target: LOG_TARGET, "price recorder: retention failed: {e}"),
        }
    }

    /// Keep only what the tape's retention keeps (`keep`, per market), as a narrowed emulator or
    /// tuner-only switch drops it from the tape — on every whole pass the tape makes under such a
    /// rule, so what an emulator trade filed before its flag was known goes on the next one. Each
    /// pass reads only the segments inside the keep map's interior gaps, not the file.
    fn apply_keep(&mut self, keep: &KeepMap) {
        let Some(store) = self.store.as_mut() else {
            return;
        };
        let mut removed = 0;
        for ((exchange, market), keep) in keep {
            match store.keep_only(exchange, market, keep, MAX_SEGMENT_MS) {
                Ok(n) => removed += n,
                Err(e) => {
                    log::warn!(target: LOG_TARGET, "price recorder: purge of {exchange} {market} failed: {e}");
                    return;
                }
            }
        }
        if removed > 0 {
            log::info!(
                target: LOG_TARGET,
                "price recorder: tape retention applied over {} market(s), {removed} segment(s) removed or cut",
                keep.len()
            );
        }
    }

    /// One line on what the rings hold and what was filed since the last line; while nothing is
    /// recorded and nothing went wrong, one line an hour. `last` writes it whatever: the process
    /// is stopping.
    fn summary(&mut self, last: bool, dropped_lists: &AtomicU64) {
        let s = &self.stats;
        let idle = self.keys.is_empty()
            && self.unfiled.is_empty()
            && s.segments == 0
            && s.lost_ms == 0
            && s.write_failed == 0
            && s.unfiled_lost == 0
            && dropped_lists.load(Ordering::Relaxed) == 0;
        if !last && idle && self.idle_periods + 1 < IDLE_SUMMARY_EVERY {
            self.idle_periods += 1;
            return;
        }
        self.idle_periods = 0;
        let (mut markets, mut points) = (0, 0);
        for ring in self.rings.values() {
            let (m, p) = ring.size();
            markets += m;
            points += p;
        }
        let s = std::mem::take(&mut self.stats);
        let dropped = dropped_lists.swap(0, Ordering::Relaxed);
        log::info!(
            target: LOG_TARGET,
            "price recorder: {} exchanges, {markets} markets, {points} points held (~{} MB), \
             {} keys; since last line: {} lists, {} points, {} segments, {} KB filed, \
             {} s lost, {} without data, {} lists dropped, {} writes failed, {} unfiled lost",
            self.rings.len(),
            points * std::mem::size_of::<ring::Point>() / 1_000_000,
            self.keys.len(),
            s.lists,
            s.points,
            s.segments,
            s.bytes / 1_000,
            s.lost_ms / 1_000,
            s.no_data,
            dropped,
            s.write_failed,
            s.unfiled_lost,
        );
    }
}

#[cfg(test)]
mod tests;
