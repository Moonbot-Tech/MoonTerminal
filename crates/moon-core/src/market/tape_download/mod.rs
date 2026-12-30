//! The download of tapes for the Backtest page: jobs that read a period of many coins from an
//! exchange's archives, keep what their conditions ask for, and fill a collection coin by coin.
//!
//! What there is to do and what is done lies in the sets' own file (`db::backtest_downloads`), and
//! that is all there is to tell a job by: whoever creates, pauses or stops one writes it there and
//! calls [`TapeDownload::refresh`]. A thread of its own goes by the file: it works on the first job
//! that is running, and drops the work within a second when it is not running any more. Nothing
//! begins by itself: a job left running by an earlier process reads as paused.
//!
//! # One coin
//!
//! 1. What the store holds is not fetched again, only taken into the collection ([`plan`]).
//! 2. The prints of a file wait until its checksum is seen ([`intake`], [`spool`]).
//! 3. Five-minute candles are folded out of all of them; then they are stored, or first held against
//!    the conditions, and the collection takes what was kept ([`flow`]).
//!
//! After the last coin the candles of the 25 hours before the collection's stretches come by the
//! charts' own top-up ([`candles`]), and BTC's over the period.
//!
//! So whatever ends the work, the store has only prints that were proved whole, and the collection
//! only what is stored. Without conditions a job goes on from the last file that was proved whole. With
//! them the coin under way is read anew, for the cutter does not cut the same from the middle;
//! what it had found stays in the collection.
//!
//! # Units
//!
//! Prints are stored as the venue counts them (`TileSource::Venue`). Coins are what the conditions
//! and the candles go by; where contracts are counted and no core tells their size, a job without
//! volume conditions stores the prints and folds no candles, and one with them is refused.

mod candles;
mod desk;
mod flow;
mod intake;
mod plan;
mod run;
mod spool;

use std::collections::HashMap;
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use moon_market_record::fetch::bulk::{Bulk, BulkError, Cause, Event, Plan, Trouble};
use moon_market_record::fetch::venue_caps::{TickValue, tick_qty_is_contracts};
use moon_market_record::kline::cache::KlineCache;
use moon_market_record::venue::{Venue, venue_of_key};
use moon_tape_model::coverage::Coverage;
use serde::{Deserialize, Serialize};

use super::MarketDataSource;
use super::trade_replay::trade_cache;
use crate::config::ServerConfig;
use crate::db::backtest_downloads::{self, Job, Order, Progress, State};
use crate::session::CoreId;

pub use moon_market_record::fetch::bulk::{NoReach, Reach, reach};

/// How often the snapshot is made anew while something is downloaded.
const PACE: Duration = Duration::from_millis(250);

/// Of the jobs' file: how often it is read again while a job runs, for what others change in it
/// without a word, and how long after it could not be written.
const REREAD: Duration = Duration::from_secs(2);
const REST: Duration = Duration::from_secs(30);

/// What the prints of so many bytes of an archive take in the store: five coins of Binance futures
/// for a month, 1.34 GB of files, took 443 MB.
fn stored_bytes(file_bytes: u64) -> u64 {
    file_bytes / 3
}

/// Why a coin, or a part of its time, was not downloaded. Kept in the job's file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reason {
    /// The exchange had no trades of it in the whole period.
    NoTrades,
    /// It is too long ago for what the exchange still answers.
    TooOld,
    /// The exchange gives no past trades.
    NoSource,
    /// Its last days are not out yet.
    NotYet,
    /// The volume is asked about, and nobody says what a contract is worth: no core of the exchange
    /// is connected.
    NoContractSize,
    /// The volume is asked about, and the candles before the period did not come.
    NoCandles,
    /// The exchange refused, in its own words.
    Refused(String),
    /// What the archive gave is not what it should be.
    Damaged(String),
    /// A cleaning took tapes that were counted on.
    Cleaned,
    /// Of another build, as it wrote it.
    Other(String),
}

impl Reason {
    fn text(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    fn read(text: &str) -> Self {
        serde_json::from_str(text).unwrap_or_else(|_| Self::Other(text.to_owned()))
    }

    /// Whether downloading the coin again may bring what is missing.
    pub fn may_pass(&self) -> bool {
        !matches!(self, Self::NoTrades | Self::TooOld | Self::NoSource)
    }
}

/// Why a job was paused by the terminal itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// It does not fit without older tapes going, or without the disk running full. Bytes.
    NoRoom { needs: u64, room: u64 },
    /// The tape store does not answer or refuses.
    Store(String),
    /// The collections' file cannot be read or written.
    Sets(String),
    /// The temporary file cannot be written.
    Temp(String),
    /// The work broke down; the log says where.
    Broken,
}

/// Why the work on a coin ends.
#[derive(Debug, PartialEq, Eq)]
enum Halt {
    /// It is not wanted any more.
    Stopped,
    /// So does the work on the others.
    Job(Why),
    /// This one cannot be had.
    Coin(Reason),
}

/// How far a coin of a job has got.
#[derive(Clone, Debug, PartialEq)]
pub enum CoinState {
    Waiting,
    /// Under way: the share of its time that has been read.
    Reading(f32),
    Done,
    /// All of it or a part is missing.
    Failed(Reason),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Coin {
    pub market: Arc<str>,
    pub state: CoinState,
}

/// What a job is at.
#[derive(Clone, Debug, PartialEq)]
pub enum Stage {
    /// Others are before it.
    Queued,
    /// What has to be fetched is being found out.
    Planning,
    Reading,
    /// No request goes through; it is tried again and again by itself.
    Offline(String),
    /// The coins are done, the candles before their stretches and BTC's are on their way.
    Candles,
    /// With the reason where the terminal did it.
    Paused(Option<Why>),
    Stopped,
    Done,
}

/// How fast the job under way goes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Flowing {
    /// Bytes of its files in this go: come, and in all. Of an exchange without files, zeros.
    pub bytes: (u64, u64),
    pub files: (usize, usize),
    /// Bytes a second over the last while.
    pub speed: u64,
    pub left: Option<Duration>,
}

/// One job as it is to be shown.
#[derive(Clone, Debug, PartialEq)]
pub struct JobView {
    pub id: i64,
    /// The collection it fills.
    pub set: i64,
    pub order: Order,
    pub stage: Stage,
    /// Of the whole job, 0 to 1.
    pub done: f32,
    /// `None` but for the job under way.
    pub flowing: Option<Flowing>,
    /// By their names.
    pub coins: Vec<Coin>,
}

impl JobView {
    /// Whether it is the one worked on now.
    pub fn is_under_way(&self) -> bool {
        self.flowing.is_some()
    }

    /// The coins that lack something downloading again may bring.
    pub fn failed(&self) -> impl Iterator<Item = (&str, &Reason)> {
        self.coins.iter().filter_map(|coin| match &coin.state {
            CoinState::Failed(reason) if reason.may_pass() => Some((&*coin.market, reason)),
            _ => None,
        })
    }
}

/// Every job there is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// In the order they were set going.
    pub jobs: Vec<Arc<JobView>>,
    /// Why they cannot be read; what stands beside it is then older.
    pub unread: Option<Arc<str>>,
}

impl Snapshot {
    /// The job worked on now.
    pub fn under_way(&self) -> Option<&Arc<JobView>> {
        self.jobs.iter().find(|job| job.is_under_way())
    }
}

/// The connected core that speaks for an exchange.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Speaker {
    pub core: CoreId,
    /// BTC's market there.
    pub btc: Option<String>,
}

/// Who speaks for the exchanges, by their keys: the owner keeps it, a job reads it when it needs it.
pub type Speakers = Arc<RwLock<HashMap<String, Speaker>>>;

/// The connected cores as speakers: the first of each exchange.
fn speakers_among(source: &MarketDataSource, servers: &[ServerConfig]) -> HashMap<String, Speaker> {
    let mut speakers = HashMap::new();
    for server in servers {
        let Ok(address) = source.replay_address(server.id) else {
            continue;
        };
        speakers
            .entry(address.exchange_key)
            .or_insert_with(|| Speaker {
                core: server.id,
                btc: source.resolve_market(server.id, &server.market, "BTC"),
            });
    }
    speakers
}

/// Which five-minute candles runs over tapes would go without: `moon_backtest`'s `lacking_candles`,
/// which is above this crate.
pub type Lacking = fn(&KlineCache, &str, &str, &[(i64, i64)], bool) -> Vec<Option<Vec<(i64, i64)>>>;

/// What the downloads need of the terminal.
#[derive(Clone)]
pub struct Host {
    pub source: MarketDataSource,
    pub speakers: Speakers,
    pub lacking: Lacking,
}

impl Host {
    /// Take the cores as they are now.
    pub fn follow(&self, servers: &[ServerConfig]) {
        let now = speakers_among(&self.source, servers);
        *self
            .speakers
            .write()
            .unwrap_or_else(PoisonError::into_inner) = now;
    }

    /// The exchanges somebody speaks for, by their keys.
    pub fn exchanges(&self) -> Vec<String> {
        let speakers = self.speakers.read().unwrap_or_else(PoisonError::into_inner);
        speakers.keys().cloned().collect()
    }

    fn speaker(&self, exchange: &str) -> Option<Speaker> {
        let speakers = self.speakers.read().unwrap_or_else(PoisonError::into_inner);
        speakers.get(exchange).cloned()
    }

    /// What the venue's quantities of a market count; `None` where the tapes had to be asked and did
    /// not answer. Blocks.
    pub fn worth_of(&self, exchange: &str, market: &str) -> Option<TickValue> {
        let told = self.speaker(exchange).map_or(TickValue::Unknown, |of| {
            self.source.replay_tick_value(of.core, market)
        });
        crate::db::tuner::ticks::tapes::worth_of(exchange, market, told).ok()
    }

    /// The same for a job, which stands without an answer.
    fn worth(&self, exchange: &str, market: &str) -> Result<TickValue, Halt> {
        (self.worth_of(exchange, market)).ok_or_else(|| Halt::Job(Why::Store("no answer".into())))
    }
}

/// Where trades come from; the tests put one of their own in its place.
trait Exchange: Sync {
    fn plan(
        &self,
        venue: Venue,
        market: &str,
        span: (i64, i64),
        now_ms: i64,
        stop: &AtomicBool,
    ) -> Result<Plan, BulkError>;
    fn read(
        &self,
        plan: &Plan,
        temp: &Path,
        received: &Arc<AtomicU64>,
        stop: &AtomicBool,
        sink: &mut dyn FnMut(Event<'_>) -> ControlFlow<()>,
    ) -> Result<(), BulkError>;
    fn trouble(&self) -> Vec<Trouble>;
}

impl Exchange for Bulk {
    fn plan(
        &self,
        venue: Venue,
        market: &str,
        (from_ms, to_ms): (i64, i64),
        now_ms: i64,
        stop: &AtomicBool,
    ) -> Result<Plan, BulkError> {
        Bulk::plan(self, venue, market, from_ms, to_ms, now_ms, stop)
    }

    fn read(
        &self,
        plan: &Plan,
        temp: &Path,
        received: &Arc<AtomicU64>,
        stop: &AtomicBool,
        sink: &mut dyn FnMut(Event<'_>) -> ControlFlow<()>,
    ) -> Result<(), BulkError> {
        Bulk::read(self, plan, temp, received, stop, sink)
    }

    fn trouble(&self) -> Vec<Trouble> {
        Bulk::trouble(self)
    }
}

/// What an order would take, found out before it is given.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Estimate {
    /// Bytes to download, and whether every file's size is known.
    pub download: u64,
    pub is_exact: bool,
    /// Time that is asked for page by page, summed over the coins, ms: slow, and its bytes nobody
    /// can tell.
    pub pages_ms: i64,
    /// Bytes the tapes will take in the base; with conditions they are the most it can be.
    pub stored: u64,
    /// Bytes there is room for before older tapes would have to go or the disk ran full.
    pub room: u64,
    /// Coins that need no download: the base has all of it.
    pub held: usize,
    /// Coins that cannot be had at all, and why.
    pub missing: Vec<(String, Reason)>,
}

impl Estimate {
    /// Whether it does not fit, or nothing would: what is asked for page by page weighs nobody knows
    /// how much, and where there is no room at all the job would stand from the start.
    pub fn lacks_room(&self) -> bool {
        self.stored > self.room || (self.room == 0 && self.pages_ms > 0)
    }
}

/// Why there is no estimate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoEstimate {
    Cancelled,
    /// The exchange's name is not known to this build.
    NoExchange,
    Offline(String),
    /// The tape store does not answer.
    Store,
}

/// Find out what an order would take. Asks the archives about every coin, so it takes from a second
/// to a minute, and blocks: off the UI thread only.
///
/// Args:
///     host: As for the download itself: an order the conditions refuse says so here already.
///     cancel: Give up as soon as this is set. It is set here too when there is no connection.
///     asked: Grows to the number of the markets as they are asked about.
pub fn estimate(
    host: &Host,
    order: &Order,
    markets: &[String],
    cancel: &AtomicBool,
    asked: &AtomicUsize,
) -> Result<Estimate, NoEstimate> {
    let trades = trade_cache::handle().ok_or(NoEstimate::Store)?;
    let venue = venue_of_key(&order.exchange).ok_or(NoEstimate::NoExchange)?;
    let bulk = Bulk::new();
    let period = Coverage::one((order.from_ms, order.to_ms));
    let now_ms = crate::util::time::now_unix_ms_i64();
    let needs_size = order.conditions.looks_back_ms() > 0;
    let of_one = |market: &String| -> Result<Estimate, NoEstimate> {
        let one = || {
            if needs_size && !is_sized(host, venue, &order.exchange, market) {
                return Ok(Estimate {
                    missing: vec![(market.clone(), Reason::NoContractSize)],
                    is_exact: true,
                    ..Estimate::default()
                });
            }
            let held = trades.held(&order.exchange, market, order.from_ms, order.to_ms);
            let held = held.ok_or(NoEstimate::Store)?.clip(&period);
            let task = plan::task(&bulk, (venue, market), &period, &held, now_ms, cancel);
            let task = task.map_err(|error| match error {
                BulkError::Stopped => NoEstimate::Cancelled,
                BulkError::Offline(why) | BulkError::Disk(why) => NoEstimate::Offline(why),
            })?;
            Ok(estimate_of(&task, &held, &period))
        };
        if cancel.load(Ordering::Relaxed) {
            return Err(NoEstimate::Cancelled);
        }
        let answer = one();
        asked.fetch_add(1, Ordering::Relaxed);
        answer
    };
    let mut all = Estimate {
        is_exact: true,
        room: room(&trades).ok_or(NoEstimate::Store)?,
        ..Estimate::default()
    };
    let is_over = AtomicBool::new(false);
    let (answers, offline) = std::thread::scope(|scope| {
        let line = scope.spawn(|| watch_line(&bulk, asked, cancel, &is_over));
        let answers = plan::each(markets, of_one);
        is_over.store(true, Ordering::Relaxed);
        (answers, line.join().ok().flatten())
    });
    if let Some(why) = offline {
        return Err(NoEstimate::Offline(why));
    }
    for one in answers {
        let one = one?;
        all.download += one.download;
        all.is_exact &= one.is_exact;
        all.pages_ms += one.pages_ms;
        all.stored += one.stored;
        all.held += one.held;
        all.missing.extend(one.missing);
    }
    Ok(all)
}

/// How long nothing may come through before an estimate is given up: somebody waits for it, where
/// the download itself goes on trying.
const PATIENCE: Duration = Duration::from_secs(10);

/// Look at the connection while markets are asked about, and call it off where nothing gets through.
///
/// Returns:
///     What the exchange's side said then.
fn watch_line(
    exchange: &dyn Exchange,
    asked: &AtomicUsize,
    cancel: &AtomicBool,
    is_over: &AtomicBool,
) -> Option<String> {
    let (mut answered, mut since) = (asked.load(Ordering::Relaxed), Instant::now());
    while !is_over.load(Ordering::Relaxed) {
        // A host that has put a request off is there, and will answer.
        let mut trouble = exchange.trouble();
        trouble.retain(|of| !of.is_put_off);
        let now = asked.load(Ordering::Relaxed);
        if trouble.is_empty() || now != answered {
            (answered, since) = (now, Instant::now());
        } else if since.elapsed() >= PATIENCE {
            cancel.store(true, Ordering::Relaxed);
            let Trouble { host, why, .. } = &trouble[0];
            return Some(format!("{host}: {why}"));
        }
        std::thread::sleep(PACE);
    }
    None
}

/// Whether the quantities of a market can be read as coins.
fn is_sized(host: &Host, venue: Venue, exchange: &str, market: &str) -> bool {
    !tick_qty_is_contracts(venue)
        || !matches!(
            host.worth(exchange, market),
            Err(_) | Ok(TickValue::Unknown)
        )
}

/// What one market's task takes.
fn estimate_of(task: &plan::Task, held: &Coverage, period: &Coverage) -> Estimate {
    let mut of = Estimate {
        is_exact: true,
        ..Estimate::default()
    };
    let (mut lost, mut why) = (Coverage::none(), None);
    for plan in task.plans() {
        let weight = plan.weight();
        of.download += weight.bytes;
        of.is_exact &= weight.exact;
        of.pages_ms += weight.pages_ms;
        // Of a file fetched for a part of its time only that part is stored.
        let hull =
            Coverage::from_spans(plan.pieces.iter().map(|piece| (piece.from_ms, piece.to_ms)));
        let fetched = file_time(plan);
        let new = hull.minus(held).width_ms().min(fetched);
        let share = new as f64 / fetched.max(1) as f64;
        of.stored += (stored_bytes(weight.bytes) as f64 * share) as u64;
        for gap in plan.gaps() {
            lost.add((gap.from_ms, gap.to_ms));
            why = why.or(Some(match gap.cause {
                Cause::NotPublished => Reason::NotYet,
                Cause::OutOfRetention => Reason::TooOld,
                Cause::NoSource => Reason::NoSource,
                Cause::Refused(text) => Reason::Refused(text),
                Cause::Damaged(text) => Reason::Damaged(text),
                Cause::NoFile | Cause::Missing { .. } => Reason::NoTrades,
            }));
        }
    }
    if period.minus(held).minus(&lost).is_empty() {
        match why {
            Some(why) if held.is_empty() => of.missing.push((task.market.clone(), why)),
            _ => of.held = 1,
        }
    }
    of
}

/// The time the files of a plan are of, whatever part of it is wanted, ms.
fn file_time(plan: &Plan) -> i64 {
    let files = plan.pieces.iter().filter_map(|piece| match &piece.source {
        moon_market_record::fetch::bulk::Source::File(file) => Some(file.to_ms - file.from_ms + 1),
        _ => None,
    });
    files.sum()
}

/// Bytes there is room for, by the store's own ceiling and by the disk as it is now.
fn room(trades: &trade_cache::TradeCache) -> Option<u64> {
    let path = crate::config::paths::trades_db_path_no_create();
    let room = trades.room()?.max(0) as u64;
    Some(room.min(path.parent().map_or(u64::MAX, desk::free_on)))
}

/// Shared by the handles and the thread.
struct Shared {
    /// Moves when the jobs' file was changed.
    changed: Mutex<u64>,
    bell: Condvar,
    snapshot: Mutex<Arc<Snapshot>>,
    revision: AtomicU64,
}

impl Shared {
    /// The jobs were changed since a count of changes, or the time is up.
    fn wait(&self, since: u64, at_most: Option<Duration>) -> u64 {
        let changed = self.changed.lock().unwrap_or_else(PoisonError::into_inner);
        if *changed != since {
            return *changed;
        }
        match at_most {
            None => *(self.bell.wait(changed)).unwrap_or_else(PoisonError::into_inner),
            Some(time) => {
                let waited = self.bell.wait_timeout(changed, time);
                *waited.unwrap_or_else(PoisonError::into_inner).0
            }
        }
    }

    fn show(&self, snapshot: Snapshot) {
        let mut shown = self.snapshot.lock().unwrap_or_else(PoisonError::into_inner);
        if **shown != snapshot {
            *shown = Arc::new(snapshot);
            self.revision.fetch_add(1, Ordering::Release);
        }
    }
}

/// The downloads of this terminal. Its calls do not block.
#[derive(Clone)]
pub struct TapeDownload {
    shared: Arc<Shared>,
}

impl TapeDownload {
    /// Start the thread. It reads the jobs there are, and goes on with none of an earlier process.
    pub fn start(host: Host) -> Self {
        let shared = Arc::new(Shared {
            changed: Mutex::new(0),
            bell: Condvar::new(),
            snapshot: Mutex::default(),
            revision: AtomicU64::new(0),
        });
        let of_thread = Arc::clone(&shared);
        let thread = std::thread::Builder::new().name("tape-download".into());
        if let Err(error) = thread.spawn(move || serve(&host, &of_thread)) {
            log::error!("tape download: its thread did not start: {error}");
        }
        Self { shared }
    }

    /// The jobs' file was changed: read it again, and go by it.
    pub fn refresh(&self) {
        *(self.shared.changed.lock()).unwrap_or_else(PoisonError::into_inner) += 1;
        self.shared.bell.notify_all();
    }

    pub fn snapshot(&self) -> Arc<Snapshot> {
        let shown = (self.shared.snapshot.lock()).unwrap_or_else(PoisonError::into_inner);
        Arc::clone(&shown)
    }

    /// Moves with every new snapshot, four times a second at most.
    pub fn revision(&self) -> u64 {
        self.shared.revision.load(Ordering::Acquire)
    }
}

/// The thread: works on the first running job for as long as there is one.
fn serve(host: &Host, shared: &Shared) {
    let mut whys: HashMap<i64, Why> = HashMap::new();
    // Kept from job to job: with it go the open connections.
    let mut bulk = None;
    let mut seen = 0;
    loop {
        seen = shared.wait(seen, Some(Duration::ZERO));
        let jobs = match backtest_downloads::jobs() {
            Ok(jobs) => jobs,
            Err(error) => {
                let text = format!("{error:#}");
                log::warn!("tape download: the jobs cannot be read: {text}");
                let old = shared
                    .snapshot
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let jobs = old.jobs.clone();
                drop(old);
                shared.show(Snapshot {
                    jobs,
                    unread: Some(text.into()),
                });
                seen = shared.wait(seen, Some(REST));
                continue;
            }
        };
        // Whoever sets a job going again has seen why it stood.
        whys.retain(|id, _| (jobs.iter()).any(|job| job.id == *id && job.state == State::Paused));
        shared.show(Snapshot {
            jobs: views(&jobs, &whys, None),
            unread: None,
        });
        let Some(job) = jobs.iter().find(|job| job.state == State::Running) else {
            // While the terminal has a job on hold, somebody may delete its collection without a
            // word; else there is nothing to look for.
            seen = shared.wait(seen, (!whys.is_empty()).then_some(REST));
            continue;
        };
        let bulk = bulk.get_or_insert_with(Bulk::new);
        let (end, changed) = run::run(host, &*bulk, shared, seen, job, &whys);
        seen = changed;
        let state = match end {
            run::End::Dropped => continue,
            run::End::Done => State::Done,
            run::End::Halted(why) => {
                log::warn!("tape download: job {} is paused: {why:?}", job.id);
                whys.insert(job.id, why);
                State::Paused
            }
        };
        if let Err(error) = backtest_downloads::set_state(job.id, state) {
            log::warn!(
                "tape download: job {} was not marked {state:?}: {error:#}",
                job.id
            );
            seen = shared.wait(seen, Some(REST));
        }
    }
}

/// The jobs as they are to be shown, but for the one under way.
fn views(
    jobs: &[Job],
    whys: &HashMap<i64, Why>,
    under_way: Option<&Arc<JobView>>,
) -> Vec<Arc<JobView>> {
    let view = |job: &Job| {
        if let Some(live) = under_way.filter(|live| live.id == job.id) {
            return Arc::clone(live);
        }
        let of = (job.order.from_ms, job.order.to_ms);
        let read: i64 = job.markets.iter().map(|of| of.read.width_ms()).sum();
        let all = (of.1 - of.0 + 1).saturating_mul(job.markets.len().max(1) as i64);
        Arc::new(JobView {
            id: job.id,
            set: job.set,
            order: job.order.clone(),
            stage: match job.state {
                State::Running => Stage::Queued,
                State::Paused => Stage::Paused(whys.get(&job.id).cloned()),
                State::Stopped => Stage::Stopped,
                State::Done => Stage::Done,
            },
            done: (read as f64 / all as f64) as f32,
            flowing: None,
            coins: (job.markets.iter())
                .map(|of| Coin {
                    market: of.market.as_str().into(),
                    state: state_of(job, of),
                })
                .collect(),
        })
    };
    jobs.iter().map(view).collect()
}

/// A market as the jobs' file has it.
fn state_of(job: &Job, of: &Progress) -> CoinState {
    match &of.failed {
        Some(text) => CoinState::Failed(Reason::read(text)),
        None if job.is_read(of) => CoinState::Done,
        None => CoinState::Waiting,
    }
}

#[cfg(test)]
mod tests;
