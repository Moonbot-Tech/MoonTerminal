//! Tape recorder: the station's tape around every trade (`docs-internal/STATION.md` §4.3), built
//! and measured inside the terminal first (phase T5).
//!
//! # Why a client of its own
//!
//! The terminal already holds every trade's prints in its live rings and files them at the close
//! (`trade_replay::worker::capture`). The station has no such rings: it selects a pair only for
//! as long as a trade of it needs recording. That cannot run through the terminal's own client —
//! its archive request would REPLACE the overlap in the live ring with the coarsened archive
//! (moonproto `docs/trades.md`), spoiling both the capture and the reference it is compared with.
//! So the recorder runs extra clients of its own — donors, with the same key — in the station's
//! mode ([`donor`]): one per exchange, a core of it that is not Compact when one can serve
//! ([`prefer`]); with only Compact cores, as few of them as load the pairs being recorded, each
//! pair from a core that loads it ([`route`]).
//!
//! # What it does
//!
//! Every trade the terminal sees open or close becomes a task of its key `(exchange, market)`
//! ([`plan`]). The recording follows moonproto's capture-station recipe ("Compact Capture
//! Stations"), its schedule set by the terminal's `[trade_replay]` window:
//!
//! - **entry** — the pair joins the donor's selection and its chart archive is asked ONCE: the
//!   run-up, as far back as the core still holds it;
//! - **position** — the pair stays selected and the donor's ring is drained by cursor every
//!   second; a ring that overwrote unread rows leaves an honest gap. No archive is asked again;
//! - **long position** — past `long_position_min` the pair is let go; at the exit it is selected
//!   again and the archive asked for the stretch before the exit;
//! - **exit** — the pair stays selected through the tuner's tail floor or the margin, whichever
//!   is longer, until that tail is filed;
//! - trades of one key, from any core, share one selection until the last of them is filed.
//!
//! There is no cap on pairs and no cancelled recording. Each flush lands in
//! `tape_recorder.sqlite` — the layout of `trades.sqlite`, a second [`TradeCache`] on its own
//! file — and is logged to `logs/<date>_tape_recorder.log`, with a summary line every minute.
//!
//! # A station's restart and its disk
//!
//! A trade open while the station restarts reaches the new process only through the core's
//! open-row check, stamped with its old entry. The terminal takes such an open for no entry and
//! skips it; a station RESUMES it: what the file already holds of the trade counts as filed, the
//! rest is recorded from the core's archive and the live stream as for any trade, the part out of
//! reach named lost. Station retention removes expired and disabled-emulator tape while
//! protecting live and in-range real windows. Separately, when disk space runs short the
//! station asks for room ([`free_disk`]): the prints filed longest ago go first, their pages
//! handed back to the disk.
//!
//! Once a closed trade is settled here, and the terminal's own close-time capture has had time to
//! land, the two tapes of it are read back and compared ([`compare`]): coverage, prints, volume and
//! the level touches the entry model fills on. The ring capture is the reference. A station has
//! no ring capture to compare with, so it never compares — nor opens `trades.sqlite` to find that
//! out.
//!
//! # The switch
//!
//! `channels.tape_recorder` in `cfg/diagnostics.toml`, off by default and re-read live. It is the
//! one key in that file that changes what the program does: on, it opens a connection to one core
//! per exchange (several Compact ones, when that is all an exchange has). It lives there because it is a measuring instrument, switched by the developer for
//! a run and off again, not a setting a user keeps. Off, nothing is connected and the trade events
//! are not even queued; switched off while running, the donors disconnect and the tasks are dropped.
//!
//! The thread, once started, stays for the rest of the process: switched off it only reads the
//! switch every two seconds.
//!
//! A host whose whole job this is — the station — turns it on for good with [`set_always_on`],
//! whatever the file says.
//!
//! Nothing here depends on the GUI, so it moves into the station crate as it is.

pub mod catchup;
mod donor;
mod peek;
mod route;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use donor::{Donor, Reply};
pub use moon_market_record::ids::TradeId;
use moon_market_record::tape::{Key, compare, plan};
pub use peek::{RecorderSpan, TapeMiss, TradeTape, market_tape, trade_tape};
pub use plan::tail_settles_at_ms;
use plan::{Filing, KeyTask, QUIET_TAIL_MS};
/// Active retention phase of the host writer, for resource diagnostics.
pub(crate) fn retention_phase() -> Option<&'static str> {
    INSTANCE.control.phase_name()
}

use crate::config::ServerConfig;
use crate::feed::Tick;
use crate::market::trade_replay::Coverage;
use crate::market::trade_replay::tick_tiles::TileSource;
use crate::market::trade_replay::trade_cache::TradeCache;
use crate::market::trade_replay::venue_caps::TickValue;
use crate::session::CoreId;

/// The recorder's undated base name, rotated by diagnostics into dated purgeable log files.
const LOG_FILE: &str = "tape_recorder.log";
/// How often the running recorder looks at its donors and its schedule.
const TICK: Duration = Duration::from_millis(250);
/// Longest a sheet can retain a recorder pair without renewing on the recorder's clock.
const MAX_WATCH_LEASE_MS: i64 = 60_000;
/// How often every recording pair's ring is drained.
const DRAIN_EVERY: Duration = Duration::from_secs(1);
/// How often a switched-off recorder looks at the switch.
const IDLE_TICK: Duration = Duration::from_secs(2);
/// Archive requests in flight across every donor. Not a cap on pairs — a selected pair records
/// its live rows while it waits — but on memory: an archive is unpacked at the core's size before
/// it is trimmed to the pair's ring (moonproto "Memory Estimate").
const MAX_IN_FLIGHT: usize = 4;
/// How long a core whose donor never finished Init is left alone.
const SHUN: Duration = Duration::from_secs(300);
/// A donor with nothing selected for this long disconnects.
const DONOR_IDLE: Duration = Duration::from_secs(600);
/// An open trade whose exit never arrived is forgotten after this long.
const OPEN_HORIZON_MS: i64 = 24 * 3_600_000;
/// An open older than this when it reaches the recorder is not an entry happening now: after a
/// (re)connect the core resends every open row (the open-row check), and the feed's tracker,
/// rebuilt with the connection, sees them for the first time.
const FRESH_OPEN_MS: i64 = 120_000;
/// How long a stopping recorder waits for its last writes.
const SHUTDOWN_SYNC: Duration = Duration::from_secs(5);
/// How often the summary line is written.
const SUMMARY_EVERY: Duration = Duration::from_secs(60);
/// How long after a trade settles here its comparison waits: the terminal's own capture files the
/// trail on its settle pass (`margin + 5 s` after the exit) through a queue of its own.
const COMPARE_DELAY: Duration = Duration::from_secs(30);

/// Whether the recorder is switched on (`channels.tape_recorder`, or [`set_always_on`]).
pub fn enabled() -> bool {
    INSTANCE
        .always_on
        .load(std::sync::atomic::Ordering::Relaxed)
        || crate::diagnostics::tape_recorder()
}

/// Record whatever `channels.tape_recorder` says: for a host whose whole job this is.
pub fn set_always_on() {
    INSTANCE
        .always_on
        .store(true, std::sync::atomic::Ordering::Relaxed);
}

/// A configured core the recorder may take as a donor.
struct Core {
    server: ServerConfig,
    /// `"{code}:{dex:08x}"`, once the core named its exchange.
    exchange: Option<String>,
    /// The endpoint the core's feed resolved for this configuration, once it did: a donor dials
    /// it instead of resolving a host name on the recorder's thread (`StationLink::connect`).
    endpoint: Option<crate::feed::CoreEndpoint>,
    /// The core's extreme RAM savings ("Compact") mode from its Ping, once its feed read one;
    /// `None` before that and for builds older than 7.73 N6, which never report it.
    compact: Option<bool>,
    /// The markets a Compact core loads, from its feed's latest list; `None` for any other core,
    /// which loads them all, and before the list was read. Decides which pairs it may record
    /// ([`route`]).
    catalog: Option<Arc<HashSet<Box<str>>>>,
}

/// The donor to take among an exchange's eligible cores: the lowest id that is not a confirmed
/// Compact core, else the lowest id.
///
/// A Compact core loads at most 400 whitelisted markets, so as a donor it can record only those;
/// every other market would wait for catch-up from the venue. A core whose mode is unknown counts
/// as full: a build older than 7.73 N6 never reports the mode, and it is a full core.
///
/// Args:
///     cores: `(core, compact mode)` of the eligible cores, in any order.
fn prefer(cores: impl Iterator<Item = (CoreId, Option<bool>)>) -> Option<CoreId> {
    cores
        .min_by_key(|&(id, compact)| (compact == Some(true), id))
        .map(|(id, _)| id)
}

/// Every running core, whether or not the recorder is on: switching it on must find them.
/// Tick-bearing backfills admitted at once; producers wait only on the catch-up thread.
const BACKFILL_QUEUE: usize = 64;

/// Small deal-rate events and bounded tick-vector recovery traffic use separate queues.
#[derive(Clone)]
struct RecorderTx {
    events: mpsc::Sender<Cmd>,
    backfills: mpsc::SyncSender<Cmd>,
}

impl RecorderTx {
    /// Send losslessly; only a backfill producer can wait, never the UI or station main loop.
    fn send(&self, cmd: Cmd) -> Result<(), mpsc::SendError<Cmd>> {
        match cmd {
            cmd @ Cmd::Backfilled { .. } => self.backfills.send(cmd),
            cmd => self.events.send(cmd),
        }
    }
}

/// Process-lifetime host recorder. Its queues start lazily and are never recreated.
#[derive(Default)]
struct HostRecorder {
    /// Set by a host that records regardless of the diagnostics setting.
    always_on: std::sync::atomic::AtomicBool,
    cores: Mutex<Vec<Core>>,
    /// Started by the first event that finds the switch on.
    tx: OnceLock<Option<RecorderTx>>,
    control: Arc<moon_market_record::tape::catchup::control::Control>,
}

static INSTANCE: LazyLock<HostRecorder> = LazyLock::new(HostRecorder::default);

/// Live events and off-thread recovery results, applied by the recorder's single cache owner.
enum Cmd {
    /// A live sheet keeps this market selected until its lease expires.
    Watch { key: Key, until_ms: i64 },
    /// The order book of a watched market ([`market_book`]).
    Book {
        key: Key,
        reply: Sender<Option<(crate::feed::OrderBook, i64)>>,
    },
    /// Read by market key even after the closed-trade id has expired from memory.
    PeekKey {
        key: Key,
        from_ms: i64,
        to_ms: i64,
        value: TickValue,
        reply: Sender<Result<RecorderSpan, TapeMiss>>,
    },
    /// Resolved closed rows whose tape may still be recovered from public sources.
    Catchup(Vec<catchup::CatchupTrade>),
    /// A successful listing follows all of its pages on this same queue.
    Listed { core: CoreId, generation: u64 },
    /// Coverage fetched off-thread, filed only through this recorder's cache handle.
    Backfilled {
        exchange: String,
        market: String,
        file: Coverage,
        /// The part of `file` a core answered: coins, where the exchange may count contracts.
        core: Coverage,
        ticks: Vec<Tick>,
    },
    /// Settlement follows every backfilled command on the recorder's queue.
    CatchupDone(catchup::PassResult),
    Opened {
        exchange: String,
        market: String,
        trade: TradeId,
        open_ms: i64,
        emulator: Option<bool>,
    },
    Closed {
        exchange: String,
        market: String,
        /// `None` for a venue this build's directory does not know: recorded live, never
        /// caught up from a public REST it has no route to.
        venue: Option<crate::venue::Venue>,
        trade: TradeId,
        open_ms: i64,
        close_ms: i64,
        emulator: Option<bool>,
    },
    /// A core's connection went away or was replaced: a donor on it must not be used again.
    CoreGone(CoreId),
    /// The server is short of this many bytes: evict the oldest prints.
    FreeDisk(i64),
    /// The process is stopping: file what is drained, and answer once it is on disk.
    Shutdown {
        reply: Sender<bool>,
        retry_until: Instant,
    },
    /// What the recorder holds of a closed trade ([`trade_tape`]).
    Peek {
        trade: TradeId,
        lead_ms: i64,
        tail_ms: i64,
        value: peek::MarketValue,
        reply: Sender<Result<TradeTape, TapeMiss>>,
    },
}

impl Cmd {
    /// Identify recording work that can justify reopening the store during shutdown.
    fn records_tape(&self) -> bool {
        matches!(
            self,
            Self::Watch { .. }
                | Self::Catchup(_)
                | Self::Backfilled { .. }
                | Self::CatchupDone(_)
                | Self::Opened { .. }
                | Self::Closed { .. }
        )
    }
}

fn cores() -> std::sync::MutexGuard<'static, Vec<Core>> {
    INSTANCE
        .cores
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A core's feed started (or restarted with a new configuration).
pub fn core_up(server: &ServerConfig) {
    let mut cores = cores();
    cores.retain(|c| c.server.id != server.id);
    cores.push(Core {
        server: server.clone(),
        exchange: None,
        endpoint: None,
        compact: None,
        catalog: None,
    });
    drop(cores);
    // A donor built from the previous configuration is stale.
    notify(Cmd::CoreGone(server.id));
}

/// A core named its exchange. The routes are made again on the recorder's next tick, from
/// whatever the registry holds then, so nothing has to be told.
pub fn core_exchange(id: CoreId, exchange_key: String) {
    if let Some(core) = cores().iter_mut().find(|c| c.server.id == id) {
        // Another venue's list says nothing about this one: the next list refills it. The first
        // name keeps a list the feed thread may have handed over before it.
        if core
            .exchange
            .as_deref()
            .is_some_and(|named| named != exchange_key)
        {
            core.catalog = None;
        }
        core.exchange = Some(exchange_key);
    }
}

/// A core's feed read its Compact mode: a Compact core also hands over the markets it loads, and
/// any other core drops a list it no longer needs ([`route`]).
///
/// The feed reads the names, not the recorder: the recorder names no client but its own
/// `StationLink` donors (`moon-station`'s `station_contract`).
///
/// Args:
///     id: The core.
///     compact: Its mode from the Ping.
///     catalog: For a Compact core, the markets its list holds; `None` while it lists none yet.
pub fn core_compact(id: CoreId, compact: Option<bool>, catalog: Option<HashSet<Box<str>>>) {
    let catalog = catalog.filter(|_| compact == Some(true)).map(Arc::new);
    if let Some(core) = cores().iter_mut().find(|c| c.server.id == id) {
        core.compact = compact;
        // A Ping can land before the list: a list not read yet keeps the one already held, so a
        // reconnect does not take every pair off the core and seed them again a moment later.
        core.catalog = match compact {
            Some(true) => catalog.or(core.catalog.take()),
            _ => None,
        };
    }
}

/// A Compact core's feed applied a market list — an `expand_compact`, or a whitelist change
/// after a restart, moves it. An empty list (`None`) keeps the one already held, and a core not
/// known to be Compact keeps none.
pub fn core_catalog(id: CoreId, catalog: Option<HashSet<Box<str>>>) {
    let Some(catalog) = catalog else {
        return;
    };
    if let Some(core) = cores()
        .iter_mut()
        .find(|c| c.server.id == id && c.compact == Some(true))
    {
        core.catalog = Some(Arc::new(catalog));
    }
}

/// A core's feed resolved the endpoint it dials.
pub fn core_endpoint(id: CoreId, endpoint: crate::feed::CoreEndpoint) {
    if let Some(core) = cores().iter_mut().find(|c| c.server.id == id) {
        core.endpoint = Some(endpoint);
    }
}

/// A core was removed or deactivated.
pub fn core_down(id: CoreId) {
    cores().retain(|c| c.server.id != id);
    notify(Cmd::CoreGone(id));
}

/// A trade opened on `exchange_key`/`market` at `open_ms` (true UTC).
pub fn trade_opened(
    exchange_key: &str,
    market: &str,
    trade: TradeId,
    open_ms: i64,
    emulator: Option<bool>,
) {
    if enabled() {
        send(Cmd::Opened {
            exchange: exchange_key.to_string(),
            market: market.to_string(),
            trade,
            open_ms,
            emulator,
        });
    }
}

/// Keep a market's recorder pair wanted until `until_ms` (UTC), subject to the recorder switch.
/// Renewed sheets share the existing plan; at most eight pairs are watched at once, and the
/// recorder clamps each lease to sixty seconds on its own clock.
pub fn watch_market(exchange_key: &str, market: &str, until_ms: i64) {
    if enabled() {
        send(Cmd::Watch {
            key: (exchange_key.to_owned(), market.to_owned()),
            until_ms,
        });
    }
}

/// The order book of `exchange_key`/`market` while a chart watches it ([`watch_market`]): its
/// levels and when the recorder first saw this revision of it (true-UTC milliseconds).
///
/// The book is subscribed on the pair's donor only for the lease, and let go with it; a market
/// nobody watches, a book whose first snapshot has not come, or a recorder that is off or busy
/// past `timeout` all answer `None`.
pub fn market_book(
    exchange_key: &str,
    market: &str,
    timeout: Duration,
) -> Option<(crate::feed::OrderBook, i64)> {
    let tx = INSTANCE.tx.get()?.as_ref()?;
    let (reply, answer) = mpsc::channel();
    tx.send(Cmd::Book {
        key: (exchange_key.to_owned(), market.to_owned()),
        reply,
    })
    .ok()?;
    answer.recv_timeout(timeout).ok().flatten()
}

/// A trade closed on `exchange_key`/`market` (true UTC). `venue` is `None` for a venue the
/// exchange directory does not know: its tape is recorded live like any other, and only the
/// catch-up — which fetches a venue's public REST — leaves it out.
pub fn trade_closed(
    exchange_key: &str,
    market: &str,
    trade: TradeId,
    open_ms: i64,
    close_ms: i64,
    emulator: Option<bool>,
    venue: Option<crate::venue::Venue>,
) {
    if enabled() {
        send(Cmd::Closed {
            exchange: exchange_key.to_string(),
            market: market.to_string(),
            venue,
            trade,
            open_ms,
            close_ms,
            emulator,
        });
    }
}

/// The server is short of `bytes` of free space (a station's own reckoning): the prints filed
/// longest ago leave the file until that much is gone, and the file shrinks by it. Starts the
/// recorder if it is not running yet — a file from before the restart is on the disk all the same.
pub fn free_disk(bytes: i64) {
    if enabled() && bytes > 0 {
        send(Cmd::FreeDisk(bytes));
    }
}

/// Stop the recorder for good, as the process exits: every recording files what it drained up to
/// its stream's frontier, the donors disconnect, the summary is written, and the call returns once
/// the file has taken it — or after `timeout`. A recorder that never started returns at once.
///
/// Returns:
///     Whether everything was on disk in time.
pub fn shutdown(timeout: Duration) -> bool {
    catchup::stop_worker();
    let Some(Some(tx)) = INSTANCE.tx.get() else {
        return true;
    };
    let (reply, done) = mpsc::channel();
    let retry_until = Instant::now() + timeout.min(SHUTDOWN_SYNC);
    tx.send(Cmd::Shutdown { reply, retry_until }).is_ok()
        && done.recv_timeout(timeout).unwrap_or(false)
}

/// Send to a thread that is already running; never starts one.
fn notify(cmd: Cmd) {
    if let Some(Some(tx)) = INSTANCE.tx.get() {
        let _ = tx.send(cmd);
    }
}

/// Send, starting the thread on first use.
fn send(cmd: Cmd) {
    let tx = INSTANCE.tx.get_or_init(|| {
        let (events, rx) = mpsc::channel();
        let (backfills, backfill_rx) = mpsc::sync_channel(BACKFILL_QUEUE);
        std::thread::Builder::new()
            .name("tape-recorder".into())
            .spawn(move || {
                run(
                    &rx,
                    &backfill_rx,
                    enabled,
                    crate::config::paths::tape_recorder_db_path,
                )
            })
            .map_err(|e| log::warn!("tape recorder thread not started: {e}"))
            .ok()?;
        Some(RecorderTx { events, backfills })
    });
    if let Some(tx) = tx {
        let _ = tx.send(cmd);
    }
}

fn line(msg: &str) {
    crate::diagnostics::stamped_line(LOG_FILE, msg);
}

/// Keep every backfill ahead of settlement and lifecycle commands without reordering either group.
fn backfills_first(pending: &mut [Cmd]) {
    pending.sort_by_key(|cmd| !matches!(cmd, Cmd::Backfilled { .. }));
}

/// Drain bounded backfills before the settlement event their producer sends afterwards.
fn run(
    rx: &Receiver<Cmd>,
    backfill_rx: &Receiver<Cmd>,
    enabled: impl Fn() -> bool,
    path: impl Fn() -> std::path::PathBuf,
) {
    let mut recorder: Option<Recorder> = None;
    let mut pending = Vec::new();
    loop {
        pending.extend(backfill_rx.try_iter());
        let wait = if recorder.is_some() { TICK } else { IDLE_TICK };
        match rx.recv_timeout(wait) {
            Ok(cmd) => pending.push(cmd),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        pending.extend(rx.try_iter());
        // CatchupDone is sent after every Backfilled command; application order must match it.
        pending.extend(backfill_rx.try_iter());
        backfills_first(&mut pending);
        if let Some(at) = pending
            .iter()
            .position(|c| matches!(c, Cmd::Shutdown { .. }))
        {
            let Cmd::Shutdown { reply, retry_until } = pending.remove(at) else {
                return;
            };
            let drained = drain_shutdown(recorder.take(), pending, enabled(), path, retry_until);
            let _ = reply.send(drained);
            return;
        }
        if !enabled() {
            if let Some(stopped) = recorder.take() {
                stopped.summary("stopped");
                INSTANCE.control.publish_phase(0);
            }
            pending.clear();
            continue;
        }
        let rec = match recorder.as_mut() {
            Some(rec) => rec,
            None => match start_pending(path(), &mut pending) {
                Some(rec) => recorder.insert(rec),
                None => continue,
            },
        };
        let now_ms = crate::util::now_unix_ms_i64();
        for cmd in pending.drain(..) {
            rec.apply(cmd, now_ms);
        }
        rec.tick(Instant::now(), now_ms);
    }
}

/// Drain an existing writer. Reopen for pending recording work only while recording is enabled.
fn drain_shutdown(
    recorder: Option<Recorder>,
    pending: Vec<Cmd>,
    enabled: bool,
    path: impl FnOnce() -> std::path::PathBuf,
    retry_until: Instant,
) -> bool {
    let mut recorder = match recorder {
        Some(recorder) => recorder,
        None if !enabled || !pending.iter().any(Cmd::records_tape) => return true,
        None => {
            let path = path();
            loop {
                match Recorder::start(path.clone()) {
                    Ok(recorder) => break recorder,
                    Err(error) => {
                        let remaining = retry_until.saturating_duration_since(Instant::now());
                        if error.kind() != std::io::ErrorKind::AlreadyExists || remaining.is_zero()
                        {
                            line(&format!(
                                "stopped without applying {} queued tape commands: {error}",
                                pending.len()
                            ));
                            return false;
                        }
                        std::thread::sleep(remaining.min(TICK));
                    }
                }
            }
        }
    };
    let now_ms = crate::util::now_unix_ms_i64();
    for cmd in pending {
        recorder.apply(cmd, now_ms);
    }
    recorder.shutdown()
}

/// Retry after the previous writer releases its path, keeping the commands for the next pass.
fn start_pending(path: std::path::PathBuf, pending: &mut Vec<Cmd>) -> Option<Recorder> {
    match Recorder::start(path) {
        Ok(recorder) => Some(recorder),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => None,
        Err(err) => {
            line(&format!(
                "not started: could not open the tape store: {err}"
            ));
            pending.clear();
            None
        }
    }
}

/// Counters for the summary line.
#[derive(Default)]
struct Stats {
    /// Archives asked, answered, failed or never answered.
    requests: u64,
    answers: u64,
    failed: u64,
    prints: u64,
    spans: u64,
    gaps: u64,
    lost_ms: i64,
    /// Named lost and found after all in a ring read later — an archive that answered past its
    /// wait; `lost_ms` keeps counting what was named, so the two are read together.
    regained_ms: i64,
    /// Drains that found unread rows overwritten.
    clipped: u64,
    /// Prints that arrived stamped behind what was already filed.
    late: u64,
    /// Recordings whose stream broke and were seeded again.
    breaks: u64,
    /// Opens that were no entry: resent open rows after a (re)connect.
    stale_opens: u64,
    /// Open trades a station took up again after its own restart (resent open rows).
    resumed: u64,
    /// Settled trades compared with the ring capture, and their sums.
    compared: u64,
    needed_ms: i64,
    recorded_ms: i64,
    captured_ms: i64,
    common_ms: i64,
    touches: compare::Touches,
}

/// A settled trade waiting for the terminal's capture to land before it is compared.
struct PendingCompare {
    due: Instant,
    exchange: String,
    market: String,
    open_ms: i64,
    close_ms: i64,
    needed: Coverage,
}

/// Own the station tape cache and coordinate live recording with serial historical recovery.
struct Recorder {
    cache: TradeCache,
    /// Catch-up owns its latches, but all cache reads and filings stay on this thread.
    catchup: catchup::RecorderCatchup,
    tasks: HashMap<Key, KeyTask>,
    /// One per core recording something, keyed by core: an exchange of Compact cores alone can
    /// have several.
    donors: HashMap<CoreId, Donor>,
    /// The core each wanted key is recorded from ([`route`]); a key no eligible core loads has
    /// none.
    routes: HashMap<Key, CoreId>,
    shunned: HashMap<CoreId, Instant>,
    stats: Stats,
    last_summary: Instant,
    next_drain: Instant,
    replies: Vec<Reply>,
    ticks: Vec<Tick>,
    compares: Vec<PendingCompare>,
    /// Closes a reader may still ask about ([`trade_tape`]).
    closed: peek::ClosedTrades,
    /// Outstanding backfill bytes remain reserved until the cache queue confirms their writes.
    pending_bytes: Arc<AtomicU64>,
    /// Live protection, recomputed only when a task's needed-window revision changes.
    live: HashMap<Key, Coverage>,
    /// Task identity and needed-window revision each entry of [`Self::live`] was built from.
    live_revisions: HashMap<Key, (u64, u64)>,
}

/// Account one backfill batch until the writer drops its queue barrier token.
struct BackfillReservation {
    pending: Arc<AtomicU64>,
    bytes: u64,
}
impl Drop for BackfillReservation {
    /// Completed or refused batches release exactly their outstanding reservation.
    fn drop(&mut self) {
        self.pending.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

/// Admit against all outstanding writes, releasing a rejected reservation immediately.
fn reserve_backfill(
    pending: &Arc<AtomicU64>,
    bytes: u64,
    room: impl FnOnce(u64) -> bool,
) -> Option<BackfillReservation> {
    let before = pending.fetch_add(bytes, Ordering::AcqRel);
    let reservation = BackfillReservation {
        pending: pending.clone(),
        bytes,
    };
    room(bytes.saturating_add(before)).then_some(reservation)
}

impl Recorder {
    /// Expire leases before any plan decision so a closed sheet cannot retain a donor.
    fn expire_watches(&mut self, now_ms: i64) {
        for task in self.tasks.values_mut() {
            task.expire_watch(now_ms);
        }
    }

    /// Clamp a lease and evict the earliest-expiring watch when eight distinct pairs are watched.
    fn watch_key(&mut self, key: Key, until_ms: i64, now_ms: i64) {
        self.expire_watches(now_ms);
        let until_ms = until_ms.min(now_ms.saturating_add(MAX_WATCH_LEASE_MS));
        if until_ms <= now_ms {
            return;
        }
        if let Some(task) = self.tasks.get_mut(&key) {
            if task.watch_until().is_some() {
                task.watch(now_ms.saturating_sub(900_000), until_ms);
                return;
            }
        }
        let mut count = 0;
        let mut oldest = None;
        for (key, task) in &self.tasks {
            if let Some(until) = task.watch_until() {
                count += 1;
                if oldest.is_none_or(|(_, at)| until < at) {
                    oldest = Some((key, until));
                }
            }
        }
        let evict = oldest.filter(|_| count >= 8).map(|(key, _)| key.clone());
        if let Some(task) = evict.and_then(|key| self.tasks.get_mut(&key)) {
            task.clear_watch();
        }
        self.tasks
            .entry(key)
            .or_default()
            .watch(now_ms.saturating_sub(900_000), until_ms);
    }

    /// Open the recorder's own tape store and initialize catch-up without starting its fetcher.
    fn start(path: std::path::PathBuf) -> std::io::Result<Self> {
        // No size ceiling here: eviction would remove spans before they are compared.
        // Keep them whole until a station runs short of disk
        // ([`free_disk`]), then shrunk by what it must give back.
        let cache = TradeCache::open_evictable(path.clone())?;
        line(&format!("started, writing {}", path.display()));
        let now = Instant::now();
        Ok(Self {
            cache,
            catchup: catchup::new_recorder_catchup(),
            tasks: HashMap::new(),
            donors: HashMap::new(),
            routes: HashMap::new(),
            shunned: HashMap::new(),
            stats: Stats::default(),
            last_summary: now,
            next_drain: now,
            replies: Vec::new(),
            ticks: Vec::new(),
            compares: Vec::new(),
            closed: peek::ClosedTrades::default(),
            pending_bytes: Arc::default(),
            live: HashMap::new(),
            live_revisions: HashMap::new(),
        })
    }

    /// Apply events and reserve-checked recovery filings on the recorder thread alone.
    fn apply(&mut self, cmd: Cmd, now_ms: i64) {
        match cmd {
            Cmd::Watch { key, until_ms } => self.watch_key(key, until_ms, now_ms),
            Cmd::Book { key, reply } => {
                let book = self
                    .routes
                    .get(&key)
                    .and_then(|core| self.donors.get_mut(core))
                    .and_then(|donor| donor.book(&key.1, now_ms));
                let _ = reply.send(book);
            }
            Cmd::Listed { core, generation } => catchup::listing_applied(core, generation),
            Cmd::Catchup(trades) => {
                self.closed.listed(&trades);
                self.catchup.submit(trades);
            }
            Cmd::Backfilled {
                exchange,
                market,
                file,
                core,
                ticks,
            } => {
                let bytes = (ticks.len() as u64)
                    .saturating_mul(std::mem::size_of::<Tick>() as u64)
                    .saturating_add((file.spans().len() as u64).saturating_mul(128));
                let Some(reservation) = reserve_backfill(
                    &self.pending_bytes,
                    bytes,
                    crate::market::trade_replay::archive::room_for,
                ) else {
                    line(&format!(
                        "catch-up filing deferred for {exchange} {market}: disk reserve"
                    ));
                    self.catchup.filing_refused(exchange, market);
                    return;
                };
                // Coverage already merges every overlapping or adjacent span; keep holes intact.
                for (part, source) in [
                    (file.minus(&core), TileSource::Venue),
                    (core, TileSource::Core),
                ] {
                    for &(from, to) in part.spans() {
                        let inside = slice(&ticks, from, to);
                        self.cache
                            .insert(&exchange, &market, from, to, inside, source);
                    }
                }
                self.cache.release_after_writes(reservation);
                self.catchup.filed(&self.cache, &exchange, &market);
            }
            Cmd::CatchupDone(result) => self.catchup.finish(&self.cache, result, now_ms),
            Cmd::Opened {
                exchange,
                market,
                trade,
                open_ms,
                emulator,
            } => {
                let shape = catchup::current_shape();
                if emulator == Some(true) && !catchup::record_emulator() {
                    return;
                }
                let key = (exchange, market);
                let station = crate::feed::station::enabled();
                let known = self.tasks.get(&key).is_some_and(|t| t.knows(trade));
                let verdict = open_verdict(station, now_ms - open_ms, known);
                if verdict == OpenVerdict::Skip {
                    // Hundreds at every (re)connect: counted, not logged one by one.
                    self.stats.stale_opens += 1;
                    return;
                }
                let what = match verdict {
                    OpenVerdict::Resume => {
                        self.stats.resumed += 1;
                        "resume"
                    }
                    _ => "open",
                };
                line(&format!("{what} {} {} at {open_ms}", key.0, key.1));
                // What the file already holds of a trade open across the station's restart is
                // not recorded twice.
                if verdict == OpenVerdict::Resume {
                    self.prime(&key, open_ms.saturating_sub(shape.margin_ms), now_ms);
                }
                let task = self.tasks.entry(key).or_default();
                task.opened(trade, open_ms, &shape, emulator);
            }
            Cmd::Closed {
                exchange,
                market,
                venue,
                trade,
                open_ms,
                close_ms,
                emulator,
            } => {
                let shape = catchup::current_shape();
                line(&format!("close {exchange} {market} {open_ms}..{close_ms}"));
                let key = (exchange, market);
                self.closed.closed(trade, &key, open_ms, close_ms);
                // A station's close of a trade it never saw open — it opened before a restart and
                // its resent open did not come first: what the file holds of it counts as filed.
                let known = self.tasks.get(&key).is_some_and(|t| t.knows(trade));
                if crate::feed::station::enabled()
                    && !known
                    && (emulator != Some(true) || catchup::record_emulator())
                {
                    self.prime(
                        &key,
                        open_ms.saturating_sub(shape.margin_ms),
                        close_ms.saturating_add(shape.tail_ms),
                    );
                }
                let task = self.tasks.entry(key.clone()).or_default();
                task.closed(trade, open_ms, close_ms, &shape, emulator);
                if !catchup::record_emulator() {
                    task.discard_emulator();
                    if task.is_done() {
                        self.tasks.remove(&key);
                    }
                }
                // Retention also needs known windows on cores without a public venue route.
                if catchup::enabled() && emulator != Some(true) {
                    self.catchup.protect(vec![catchup::CatchupTrade {
                        id: trade,
                        exchange: key.0,
                        market: key.1,
                        venue,
                        core: None,
                        open_ms,
                        close_ms,
                        emulator: false,
                        // A live close carries the core's millisecond stamps.
                        tunable: true,
                    }]);
                }
            }
            // Taken by `run` before a command reaches here.
            Cmd::Shutdown { .. } => {}
            Cmd::Peek {
                trade,
                lead_ms,
                tail_ms,
                value,
                reply,
            } => {
                let _ = reply.send(self.peek(trade, lead_ms, tail_ms, value));
            }
            Cmd::PeekKey {
                key,
                from_ms,
                to_ms,
                value,
                reply,
            } => {
                let _ = reply.send(self.read_key(&key, from_ms, to_ms, value));
            }
            Cmd::FreeDisk(bytes) => {
                line(&format!(
                    "the server is short of {} KB: the oldest prints go",
                    bytes / 1_000
                ));
                self.cache.evict_oldest(bytes);
                self.catchup.evicted();
            }
            Cmd::CoreGone(core) => self.drop_donor(core, "its core went away"),
        }
    }

    /// The donor `key` is recorded from, if it has a route and that donor is connected.
    fn donor_of(&self, key: &Key) -> Option<&Donor> {
        self.donors.get(self.routes.get(key)?)
    }

    /// Count as filed what the file already holds of `key` over `[from_ms, to_ms]`. Maintenance
    /// leaves the live task unprimed rather than blocking it behind a trim. A read the
    /// worker did not answer in time leaves nothing counted: the stretch is recorded again, and
    /// the file keeps only what it does not already hold.
    fn prime(&mut self, key: &Key, from_ms: i64, to_ms: i64) {
        if self.catchup.maintenance_busy() {
            return;
        }
        let held = self.cache.held_spans(&key.0, &key.1, from_ms, to_ms);
        match &held {
            Some(spans) if !spans.is_empty() => line(&format!(
                "{} {}: {} span(s) already in the file",
                key.0,
                key.1,
                spans.len()
            )),
            Some(_) => {}
            None => line(&format!(
                "{} {}: the file did not answer what it holds; recorded again where held",
                key.0, key.1
            )),
        }
        if let Some(spans) = held {
            self.tasks
                .entry(key.clone())
                .or_default()
                .filed_before(&spans);
        }
    }

    /// Advance live recording while polling maintenance; recovery starts only after both settle.
    fn tick(&mut self, now: Instant, now_ms: i64) {
        self.expire_watches(now_ms);
        self.drop_emulator_tasks();
        sync_live(&self.tasks, &mut self.live_revisions, &mut self.live);
        let shape = catchup::current_shape();
        let purging = self
            .catchup
            .retention_tick(&self.cache, now_ms, &self.live, &shape);
        if !purging {
            self.catchup.tick(&self.cache, now_ms, &shape);
        }
        for row in self.catchup.take_expired() {
            self.closed.expired(row, now);
        }
        self.collect_replies(now, now_ms);
        self.expire(now);
        self.closed.prune(now);
        if now >= self.next_drain {
            self.next_drain = now + DRAIN_EVERY;
            self.drain();
        }
        self.reconcile(now, now_ms);
        let compares = !crate::feed::station::enabled();
        for (key, task) in &mut self.tasks {
            let forgotten = task.drop_stale_opens(now_ms - OPEN_HORIZON_MS);
            if forgotten > 0 {
                log::info!(
                    "tape recorder: forgot {forgotten} open trade(s) past the 24 h horizon on {} {}",
                    key.0,
                    key.1
                );
            }
            if task.overdue(now_ms) {
                let lost = task.give_up();
                note_lost(&mut self.stats, key, &lost, "gave up");
            }
            let settled = task.take_settled();
            if !compares {
                continue;
            }
            for (open_ms, close_ms, needed) in settled {
                self.compares.push(PendingCompare {
                    due: now + COMPARE_DELAY,
                    exchange: key.0.clone(),
                    market: key.1.clone(),
                    open_ms,
                    close_ms,
                    needed,
                });
            }
        }
        if !self.catchup.maintenance_busy() {
            self.run_compares(now);
        }
        // A key done here is dropped from its donor's selection by the next reconcile.
        self.tasks.retain(|_, task| !task.is_done());
        let idle: Vec<CoreId> = self
            .donors
            .iter()
            .filter(|(core, d)| {
                d.selected() == 0
                    && now.duration_since(d.last_used) > DONOR_IDLE
                    && !self.routes.values().any(|routed| routed == *core)
            })
            .map(|(core, _)| *core)
            .collect();
        for core in idle {
            self.drop_donor(core, "idle");
        }
        if now.duration_since(self.last_summary) >= SUMMARY_EVERY {
            self.last_summary = now;
            self.summary("summary");
        }
    }

    /// Remove disabled emulator recordings before processing replies, drains or pending seeds.
    fn drop_emulator_tasks(&mut self) {
        if !catchup::record_emulator() {
            for task in self.tasks.values_mut() {
                task.discard_emulator();
            }
            self.tasks.retain(|_, task| !task.is_done());
        }
    }

    /// Pump every donor and seed what its archive answers brought.
    fn collect_replies(&mut self, now: Instant, now_ms: i64) {
        let cores: Vec<CoreId> = self.donors.keys().copied().collect();
        for core in cores {
            let mut replies = std::mem::take(&mut self.replies);
            let Some(donor) = self.donors.get_mut(&core) else {
                continue;
            };
            let was_ready = donor.is_ready();
            donor.pump(now, now_ms, &mut replies);
            if let Some(took) = donor.init_took().filter(|_| !was_ready) {
                line(&format!(
                    "donor {} core={} ready after {} ms",
                    donor.exchange,
                    crate::feed::core_label(core),
                    took.as_millis()
                ));
            }
            for reply in replies.drain(..) {
                self.on_reply(core, reply, now_ms);
            }
            self.replies = replies;
        }
    }

    fn on_reply(&mut self, core: CoreId, reply: Reply, now_ms: i64) {
        let Some(donor) = self.donors.get_mut(&core) else {
            return;
        };
        let market = match &reply {
            Reply::Ready(market) | Reply::Failed(market, _) => market.clone(),
        };
        let key = (donor.exchange.clone(), market);
        // An answer for a pair let go in the meantime, or moved to another core's donor.
        if self.routes.get(&key) != Some(&core) {
            return;
        }
        let Some(task) = self.tasks.get_mut(&key).filter(|t| t.wants_pair()) else {
            return;
        };
        match reply {
            Reply::Ready(market) => {
                self.stats.answers += 1;
                // A recording already running files what it drained before the ring is read
                // again from its oldest row: the new ring may no longer reach back that far.
                let alive_ms = task
                    .live_epoch()
                    .and_then(|epoch| donor.frontier_ms(&market, epoch));
                if let Some(filing) = flush_to(task, alive_ms, true) {
                    file(&self.cache, &mut self.stats, &key, filing);
                }
                donor.restart(&market);
                let mut ticks = std::mem::take(&mut self.ticks);
                ticks.clear();
                // Overwritten while it was read: the recording starts where the read resumed.
                if let Some(resumed_ms) = donor.drain(&market, &mut ticks).resumed_ms {
                    self.stats.clipped += 1;
                    ticks.retain(|t| t.time_ms as i64 >= resumed_ms);
                }
                // An answer nobody waits for any more — moonproto's own retry of an ask that
                // timed out here — still rewrote the ring: it seeds the recording again.
                let (asked_ms, epoch) = task
                    .seed()
                    .map_or((now_ms, donor.epoch()), |s| (s.asked_ms, s.epoch));
                let oldest = ticks.iter().map(|t| t.time_ms as i64).min().unwrap_or(0);
                let newest = ticks.iter().map(|t| t.time_ms as i64).max().unwrap_or(0);
                let count = ticks.len();
                let plan::Seeded { lost, regained } = task.seeded(ticks, asked_ms, epoch);
                line(&format!(
                    "archive {} {} core={}: ring {count} prints {oldest}..{newest} ({} s deep), lost {lost}, regained {regained}",
                    key.0,
                    key.1,
                    crate::feed::core_label(donor.core),
                    (newest - oldest) / 1_000,
                ));
                self.stats.regained_ms += regained.width_ms();
                note_lost(&mut self.stats, &key, &lost, "");
            }
            Reply::Failed(market, error) => {
                self.stats.failed += 1;
                line(&format!("failed {} {}: {error}", key.0, key.1));
                if task.seed().is_some() {
                    let fresh = !task.is_live();
                    let lost = task.seed_failed();
                    if fresh {
                        donor.restart(&market);
                    }
                    note_lost(
                        &mut self.stats,
                        &key,
                        &lost,
                        "recording the live rows alone",
                    );
                }
            }
        }
    }

    /// Record archives that never came from the live rows alone, and drop donors that never
    /// finished Init.
    fn expire(&mut self, now: Instant) {
        for (core, donor) in &mut self.donors {
            for market in donor.expired(now) {
                let key = (donor.exchange.clone(), market);
                // A pair moved to another core's donor is seeded there, not here.
                if self.routes.get(&key) != Some(core) {
                    continue;
                }
                self.stats.failed += 1;
                line(&format!("no answer {} {}", key.0, key.1));
                if let Some(task) = self.tasks.get_mut(&key) {
                    let fresh = !task.is_live();
                    let lost = task.seed_failed();
                    if fresh {
                        donor.restart(&key.1);
                    }
                    note_lost(
                        &mut self.stats,
                        &key,
                        &lost,
                        "recording the live rows alone",
                    );
                }
            }
        }
        let stalled: Vec<CoreId> = self
            .donors
            .iter()
            .filter(|(_, d)| d.stalled(now))
            .map(|(core, _)| *core)
            .collect();
        for core in stalled {
            self.shunned.insert(core, now);
            self.drop_donor(core, "Init did not finish");
        }
        // Shunned although the core is healthy: the registry keeps the old exchange key until the
        // main feed's identity respawn, which `MIN_RESPAWN_GAP` may hold back, and a donor rebuilt
        // before that would file the new venue's prints under the old key. [`SHUN`] outlasts it.
        let switched: Vec<CoreId> = self
            .donors
            .iter()
            .filter(|(_, d)| d.market_changed())
            .map(|(core, _)| *core)
            .collect();
        for core in switched {
            self.shunned.insert(core, now);
            self.drop_donor(core, "its core changed market");
        }
        self.shunned.retain(|_, at| now.duration_since(*at) < SHUN);
    }

    /// Drain every recording pair's ring into its key and file what the frontier passed.
    fn drain(&mut self) {
        for (key, task) in &mut self.tasks {
            let Some(epoch) = task.live_epoch() else {
                continue;
            };
            let Some(donor) = self
                .routes
                .get(key)
                .and_then(|core| self.donors.get_mut(core))
            else {
                task.stop();
                continue;
            };
            self.ticks.clear();
            let drained = donor.drain(&key.1, &mut self.ticks);
            if let Some(resumed_ms) = drained.resumed_ms {
                self.stats.clipped += 1;
                let lost = task.clipped(resumed_ms);
                let why = if drained.late {
                    "the donor's ring for this market appeared late"
                } else {
                    "ring overwrote unread rows"
                };
                note_lost(&mut self.stats, key, &lost, why);
            }
            self.stats.late += task.drained(&self.ticks) as u64;
            let broke = epoch != donor.epoch();
            if let Some(filing) = flush_to(task, donor.frontier_ms(&key.1, epoch), broke) {
                file(&self.cache, &mut self.stats, key, filing);
            }
            if broke {
                self.stats.breaks += 1;
                task.stop();
                line(&format!(
                    "stream broke {} {} core={}, seeding again",
                    key.0,
                    key.1,
                    crate::feed::core_label(donor.core)
                ));
            }
        }
    }

    /// Let go of the pairs nobody needs, route every wanted pair to the core that records it
    /// ([`Self::reroute`]), keep every donor's selection the complete set routed to it, and ask the
    /// archive for every pair that must be seeded.
    fn reconcile(&mut self, now: Instant, now_ms: i64) {
        let mut wanted: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (key, task) in &mut self.tasks {
            if task.wants_pair() {
                wanted
                    .entry(key.0.clone())
                    .or_default()
                    .insert(key.1.clone());
                continue;
            }
            if !task.is_live() && task.seed().is_none() {
                continue;
            }
            let alive_ms = task.live_epoch().and_then(|epoch| {
                self.donors
                    .get(self.routes.get(key)?)?
                    .frontier_ms(&key.1, epoch)
            });
            if let Some(filing) = flush_to(task, alive_ms, true) {
                file(&self.cache, &mut self.stats, key, filing);
            }
            task.stop();
            line(&format!("released {} {}", key.0, key.1));
        }
        self.routes
            .retain(|key, _| wanted.get(&key.0).is_some_and(|m| m.contains(&key.1)));
        self.reroute(&wanted);
        // Every donor gets its complete set, an empty one included: that lets its last pair go.
        let mut selections: BTreeMap<CoreId, BTreeSet<String>> = self
            .donors
            .keys()
            .map(|&core| (core, BTreeSet::new()))
            .collect();
        for ((_, market), &core) in &self.routes {
            selections.entry(core).or_default().insert(market.clone());
        }
        let mut in_flight: usize = self.donors.values().map(Donor::in_flight).sum();
        for (core, markets) in selections {
            if !markets.is_empty()
                && !self.donors.contains_key(&core)
                && !self.connect_donor(core, now)
            {
                continue;
            }
            let Some(donor) = self.donors.get_mut(&core) else {
                continue;
            };
            if !donor.is_ready() {
                continue;
            }
            if let Err(e) = donor.select(&markets, now) {
                line(&format!(
                    "select {} core={} ({} pairs): {e}",
                    donor.exchange,
                    crate::feed::core_label(core),
                    markets.len()
                ));
                continue;
            }
            // A watched pair — a Mini App chart holding it — keeps its order book, and only while
            // the lease runs: `expire_watches` ran at the top of this tick, so a lapsed one is out.
            let books: BTreeSet<String> = markets
                .iter()
                .filter(|market| {
                    self.tasks
                        .get(&(donor.exchange.clone(), (*market).clone()))
                        .is_some_and(|task| task.watch_until().is_some())
                })
                .cloned()
                .collect();
            if let Err(e) = donor.watch_books(&books) {
                line(&format!(
                    "order books {} core={} ({} wanted): {e}",
                    donor.exchange,
                    crate::feed::core_label(core),
                    books.len()
                ));
            }
            for market in markets {
                if in_flight >= MAX_IN_FLIGHT {
                    break;
                }
                let key = (donor.exchange.clone(), market);
                let Some(task) = self.tasks.get_mut(&key).filter(|t| t.needs_seed()) else {
                    continue;
                };
                self.stats.requests += 1;
                let fresh = !task.is_live();
                task.seed_asked(now_ms, donor.epoch());
                match donor.ask(&key.1, now) {
                    Ok(()) => {
                        in_flight += 1;
                        line(&format!(
                            "asked {} {} core={}{}",
                            key.0,
                            key.1,
                            crate::feed::core_label(core),
                            if fresh {
                                ""
                            } else {
                                " again, for a need behind the frontier"
                            }
                        ));
                    }
                    Err(e) => {
                        self.stats.failed += 1;
                        line(&format!("refused {} {}: {e}", key.0, key.1));
                        let lost = task.seed_failed();
                        if fresh {
                            donor.restart(&key.1);
                        }
                        note_lost(
                            &mut self.stats,
                            &key,
                            &lost,
                            "recording the live rows alone",
                        );
                    }
                }
            }
        }
    }

    /// Route every wanted pair to the core that records it ([`route::route`]), from the registry
    /// as it is now: modes, lists and names arrive on the feed threads, and a pass every tick
    /// picks them up without being told. A pair whose core changes is moved
    /// ([`Self::move_key`]).
    ///
    /// Args:
    ///     wanted: The pairs some recording wants selected, by exchange.
    fn reroute(&mut self, wanted: &BTreeMap<String, BTreeSet<String>>) {
        self.drop_moved_donors();
        let mut moves: Vec<(Key, Option<CoreId>)> = Vec::new();
        let registry = cores();
        for (exchange, markets) in wanted {
            let candidates: Vec<route::Candidate<'_>> = registry
                .iter()
                .filter(|c| c.exchange.as_deref() == Some(exchange.as_str()))
                .filter(|c| !self.shunned.contains_key(&c.server.id))
                .map(|c| route::Candidate {
                    id: c.server.id,
                    compact: c.compact,
                    catalog: c.catalog.as_deref(),
                    running: self.donors.contains_key(&c.server.id),
                })
                .collect();
            let current: HashMap<Box<str>, CoreId> = self
                .routes
                .iter()
                .filter(|(key, _)| key.0 == *exchange)
                .map(|(key, &core)| (Box::from(key.1.as_str()), core))
                .collect();
            let routed = route::route(&candidates, markets, &current);
            for market in markets {
                let to = routed.get(market).copied();
                if current.get(market.as_str()).copied() != to {
                    moves.push(((exchange.clone(), market.clone()), to));
                }
            }
        }
        drop(registry);
        for (key, to) in moves {
            self.move_key(key, to);
        }
    }

    /// Drop every donor whose core no longer names the exchange the donor was connected for. A
    /// feed that reconnects onto another venue renames its core without restarting it
    /// (`FeedMsg::Identity`), and a donor keys its pairs by the exchange it was connected for: kept,
    /// it would be handed the new venue's pairs and look them up under the old key.
    fn drop_moved_donors(&mut self) {
        let moved: Vec<CoreId> = {
            let registry = cores();
            self.donors
                .iter()
                .filter(|(core, donor)| {
                    registry
                        .iter()
                        .find(|c| c.server.id == **core)
                        .and_then(|c| c.exchange.as_deref())
                        != Some(donor.exchange.as_str())
                })
                .map(|(core, _)| *core)
                .collect()
        };
        for core in moved {
            self.drop_donor(core, "its core no longer names this exchange");
        }
    }

    /// Route `key` to `to`, or to no core. A recording running on the previous core files what
    /// that donor's stream brought and stops; the new core seeds it again on this same pass.
    fn move_key(&mut self, key: Key, to: Option<CoreId>) {
        let from = match to {
            Some(core) => self.routes.insert(key.clone(), core),
            None => self.routes.remove(&key),
        };
        let Some(from) = from else {
            return;
        };
        if let Some(task) = self.tasks.get_mut(&key) {
            let alive_ms = task
                .live_epoch()
                .and_then(|epoch| self.donors.get(&from)?.frontier_ms(&key.1, epoch));
            if let Some(filing) = flush_to(task, alive_ms, true) {
                file(&self.cache, &mut self.stats, &key, filing);
            }
            task.stop();
        }
        let to = to.map_or_else(
            || "none (no eligible core loads it)".to_string(),
            |core| format!("core={}", crate::feed::core_label(core)),
        );
        line(&format!(
            "moved {} {}: core={} -> {to}",
            key.0,
            key.1,
            crate::feed::core_label(from)
        ));
    }

    /// Connect a donor of `core`, the core a pair was routed to, while the registry still holds
    /// it under an exchange.
    fn connect_donor(&mut self, core: CoreId, now: Instant) -> bool {
        let picked = cores()
            .iter()
            .find(|c| c.server.id == core)
            .and_then(|c| Some((c.server.clone(), c.endpoint, c.exchange.clone()?)));
        let Some((server, endpoint, exchange)) = picked else {
            return false;
        };
        match Donor::connect(&server, endpoint, exchange.clone(), now) {
            Ok(donor) => {
                line(&format!(
                    "donor {exchange} core={}: connecting",
                    crate::feed::core_label(core)
                ));
                self.donors.insert(core, donor);
                true
            }
            // Its feed has not resolved the host name yet: the next tick tries again, and a shun
            // would hold a healthy core back for minutes.
            Err(e)
                if e.downcast_ref::<crate::feed::station::NotResolvedYet>()
                    .is_some() =>
            {
                false
            }
            Err(e) => {
                self.shunned.insert(core, now);
                line(&format!(
                    "donor {exchange} core={}: connect failed: {e:#}",
                    crate::feed::core_label(core)
                ));
                false
            }
        }
    }

    /// Disconnect a donor. The recordings routed to it file what its stream brought, stop, and
    /// lose their route; the next pass routes them again.
    fn drop_donor(&mut self, core: CoreId, why: &str) {
        let Some(donor) = self.donors.remove(&core) else {
            return;
        };
        let routed: Vec<Key> = self
            .routes
            .iter()
            .filter(|(_, routed)| **routed == core)
            .map(|(key, _)| key.clone())
            .collect();
        for key in routed {
            self.routes.remove(&key);
            let Some(task) = self.tasks.get_mut(&key) else {
                continue;
            };
            let alive_ms = task
                .live_epoch()
                .and_then(|epoch| donor.frontier_ms(&key.1, epoch));
            if let Some(filing) = flush_to(task, alive_ms, true) {
                file(&self.cache, &mut self.stats, &key, filing);
            }
            task.stop();
        }
        line(&format!(
            "donor {} core={}: dropped ({why})",
            donor.exchange,
            crate::feed::core_label(core)
        ));
    }

    /// File every recording up to its frontier, disconnect the donors, write the summary, and
    /// wait for the file to take it all.
    fn shutdown(&mut self) -> bool {
        let cores: Vec<CoreId> = self.donors.keys().copied().collect();
        for core in cores {
            self.drop_donor(core, "stopping");
        }
        self.summary("stopped");
        if let Err(error) = self.cache.sync(SHUTDOWN_SYNC) {
            line(&format!("stopped with unconfirmed tape writes: {error}"));
            return false;
        }
        true
    }

    /// Compare every settled trade whose delay ran out.
    fn run_compares(&mut self, now: Instant) {
        let (due, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.compares)
            .into_iter()
            .partition(|c| c.due <= now);
        self.compares = waiting;
        for pending in due {
            self.compare_one(&pending);
        }
    }

    /// Read one trade back from both files and log the verdict.
    fn compare_one(&mut self, p: &PendingCompare) {
        let Some((from_ms, to_ms)) = p.needed.hull() else {
            return;
        };
        let what = format!(
            "compare {} {} {}..{}",
            p.exchange, p.market, p.open_ms, p.close_ms
        );
        let Some(reference) = crate::market::trade_replay::trade_cache::handle() else {
            line(&format!(
                "{what}: trades.sqlite is switched off, nothing to compare with"
            ));
            return;
        };
        let (Some(recorded), Some(captured)) = (
            self.cache.read(&p.exchange, &p.market, from_ms, to_ms),
            reference.read(&p.exchange, &p.market, from_ms, to_ms),
        ) else {
            line(&format!("{what}: a read timed out, skipped"));
            return;
        };
        // The ring capture alone: a venue walk in the same file is another source altogether.
        let captured: Vec<_> = captured
            .into_iter()
            .filter(|s| s.source == TileSource::Core)
            .collect();
        let (recorded_cov, recorded_ticks) = flatten(recorded);
        let (captured_cov, captured_ticks) = flatten(captured);
        let c = compare::compare(
            &p.needed,
            compare::Tape {
                covered: &recorded_cov,
                ticks: &recorded_ticks,
            },
            compare::Tape {
                covered: &captured_cov,
                ticks: &captured_ticks,
            },
        );
        let s = &mut self.stats;
        s.compared += 1;
        s.needed_ms += c.needed_ms;
        s.recorded_ms += c.recorded_ms;
        s.captured_ms += c.captured_ms;
        s.common_ms += c.common_ms;
        s.touches.add(c.touches);
        let t = c.touches;
        line(&format!(
            "{what}: needed {} s, recorded {} s, ring {} s, both {} s; prints recorded {} / ring {}, volume {:.4} / {:.4}; touches both {} (same ms {}, <=100 ms {}), ring only {}, recorded only {}",
            c.needed_ms / 1_000,
            c.recorded_ms / 1_000,
            c.captured_ms / 1_000,
            c.common_ms / 1_000,
            c.recorded_prints,
            c.captured_prints,
            c.recorded_volume,
            c.captured_volume,
            t.both,
            t.same_ms,
            t.near,
            t.only_captured,
            t.only_recorded,
        ));
    }

    fn summary(&self, what: &str) {
        let s = &self.stats;
        let ready = self.donors.values().filter(|d| d.is_ready()).count();
        let pairs: usize = self.donors.values().map(Donor::selected).sum();
        let asking: usize = self.donors.values().map(Donor::in_flight).sum();
        // A live task whose donor has no observed ring for the market records nothing: it is
        // counted apart, so the summary does not report as recording what files nothing.
        let (recording, unobserved) = self
            .tasks
            .iter()
            .filter_map(|(key, task)| task.live_epoch().map(|epoch| (key, epoch)))
            .fold((0usize, 0usize), |(rec, blind), (key, epoch)| {
                let observed = self
                    .donor_of(key)
                    .and_then(|d| d.frontier_ms(&key.1, epoch))
                    .is_some();
                if observed {
                    (rec + 1, blind)
                } else {
                    (rec, blind + 1)
                }
            });
        // Wanted pairs no eligible core loads: their tape is left to catch-up from the venue.
        let unrouted = self
            .tasks
            .iter()
            .filter(|(key, task)| task.wants_pair() && !self.routes.contains_key(*key))
            .count();
        let (known, queued, skipped) = self.catchup.sizes();
        let (live_closes, listed_closes) = self.closed.sizes();
        line(&format!(
            "{what}: keys {} (recording {recording}, no ring {unobserved}, no core {unrouted}), pairs {pairs} (asking {asking}), donors {} ({ready} ready), requests {}, answers {}, failed {}, filed {} prints in {} spans, lost {} s in {} gaps (regained {} s), clipped {}, late {}, breaks {}, stale opens skipped {}, resumed {}, known trades {known} (queued {queued}, skipped {skipped}), chart closes {live_closes} live + {listed_closes} listed, {}",
            self.tasks.len(),
            self.donors.len(),
            s.requests,
            s.answers,
            s.failed,
            s.prints,
            s.spans,
            s.lost_ms / 1_000,
            s.gaps,
            s.regained_ms / 1_000,
            s.clipped,
            s.late,
            s.breaks,
            s.stale_opens,
            s.resumed,
            crate::metrics::memory_now(),
        ));
        if s.compared > 0 {
            let t = s.touches;
            line(&format!(
                "{what}: compared {} trades - needed {} s, recorded {} s, ring {} s, both {} s; touches both {} (same ms {}, <=100 ms {}), ring only {}, recorded only {}",
                s.compared,
                s.needed_ms / 1_000,
                s.recorded_ms / 1_000,
                s.captured_ms / 1_000,
                s.common_ms / 1_000,
                t.both,
                t.same_ms,
                t.near,
                t.only_captured,
                t.only_recorded,
            ));
        }
    }
}

/// What an open does to the recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpenVerdict {
    /// An entry happening now — or a resend of a trade already recorded.
    Open,
    /// A station's trade open across its own restart: taken up again.
    Resume,
    /// No entry: a resent open row the terminal does not record, or one past the horizon.
    Skip,
}

/// The verdict on an open `age_ms` old when it reaches the recorder.
///
/// Args:
///     station: The process is a station, which resumes its trades after a restart.
///     age_ms: How long ago the trade opened.
///     known: The trade is already in its key's plan — a resend after a reconnect.
fn open_verdict(station: bool, age_ms: i64, known: bool) -> OpenVerdict {
    if age_ms <= FRESH_OPEN_MS {
        OpenVerdict::Open
    } else if station && !known && age_ms <= OPEN_HORIZON_MS {
        OpenVerdict::Resume
    } else {
        OpenVerdict::Skip
    }
}

/// Drop disabled emulator needs before every flush, including shutdown and stream-break paths.
/// Flush up to [`QUIET_TAIL_MS`] behind the stream's last sign of life, if it has one.
fn flush_to(task: &mut KeyTask, alive_ms: Option<i64>, force: bool) -> Option<Filing> {
    if !catchup::record_emulator() {
        task.discard_emulator();
    }
    task.flush(alive_ms? - QUIET_TAIL_MS, force)
}

/// Write one flush of `key` and log it.
fn file(cache: &TradeCache, stats: &mut Stats, key: &Key, filing: Filing) {
    if filing.file.is_empty() {
        return;
    }
    for &(from_ms, to_ms) in filing.file.spans() {
        let inside = slice(&filing.ticks, from_ms, to_ms);
        stats.prints += inside.len() as u64;
        cache.insert(&key.0, &key.1, from_ms, to_ms, inside, TileSource::Core);
    }
    stats.spans += filing.file.spans().len() as u64;
    line(&format!(
        "filed {} {} {} ({} prints)",
        key.0,
        key.1,
        filing.file,
        filing.ticks.len()
    ));
}

/// Count and log what a key just lost; nothing for an empty loss.
fn note_lost(stats: &mut Stats, key: &Key, lost: &Coverage, why: &str) {
    if lost.is_empty() {
        return;
    }
    stats.gaps += lost.spans().len() as u64;
    stats.lost_ms += lost.width_ms();
    let why = if why.is_empty() {
        String::new()
    } else {
        format!(" ({why})")
    };
    line(&format!("lost {} {} {lost}{why}", key.0, key.1));
}

/// Stored spans as one coverage and one ascending run of prints.
fn flatten(
    spans: Vec<crate::market::trade_replay::trade_cache::StoredSpan>,
) -> (Coverage, Vec<Tick>) {
    let mut covered = Coverage::none();
    let mut ticks = Vec::new();
    for span in spans {
        covered.add((span.from_ms, span.to_ms));
        ticks.extend(span.ticks);
    }
    ticks.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
    (covered, ticks)
}

/// Refresh only changed live windows, retaining exact coverage and key ownership between ticks.
fn sync_live(
    tasks: &HashMap<Key, KeyTask>,
    revisions: &mut HashMap<Key, (u64, u64)>,
    live: &mut HashMap<Key, Coverage>,
) {
    revisions.retain(|key, _| tasks.contains_key(key));
    live.retain(|key, _| tasks.contains_key(key));
    for (key, task) in tasks {
        let version = (task.instance_id(), task.needed_revision());
        if revisions.get(key) == Some(&version) {
            continue;
        }
        live.insert(key.clone(), task.real_needed());
        revisions.insert(key.clone(), version);
    }
}

/// The prints of an ascending run inside `[from_ms, to_ms]`.
fn slice(ticks: &[Tick], from_ms: i64, to_ms: i64) -> Vec<Tick> {
    ticks
        .iter()
        .filter(|t| {
            let at = t.time_ms as i64;
            at >= from_ms && at <= to_ms
        })
        .copied()
        .collect()
}

#[cfg(test)]
mod tests;
