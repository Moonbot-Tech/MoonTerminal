//! One job at work: what its coins need is found out, several of them are read at a time, and one
//! that fails holds up nobody.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use moon_market_record::fetch::bulk::{BulkError, Plan, STREAMS};
use moon_market_record::fetch::venue_caps::TickValue;
use moon_market_record::kline::cache::KlineCache;
use moon_market_record::store::trade::TradeCache;
use moon_market_record::venue::{Venue, venue_of_key};
use moon_tape_model::coverage::Coverage;

use super::desk::{Desk, Sets, Slot, free_on};
use super::flow::{Flow, Found};
use super::intake::Intake;
use super::plan::{self, Segment, Task};
use super::{
    Coin, CoinState, Exchange, Flowing, Halt, Host, JobView, PACE, REREAD, Reason, Shared,
    Snapshot, Stage, Why, candles, state_of, views,
};
use crate::db::backtest_downloads::{self, Job, State};
use crate::db::backtest_sets;
use crate::market::trade_replay::trade_cache;
use crate::util::time::now_unix_ms_i64;

/// The rests between readings that broke off for want of a connection. Each of them has tried for
/// about five minutes by itself.
const RESTS: &[Duration] = &[
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(120),
    Duration::from_secs(300),
];

/// The tries of one coin that have come to nothing one after another, about five minutes each.
pub(super) struct Tries {
    rests: usize,
    /// How much speaks for the trouble being the coin's and not the line's: two for a try during
    /// which something else got through, one for a try the host has answered with an error.
    own: usize,
    /// The count of all that got through when it was last looked at.
    others: u64,
}

/// So much of it, and the coin is given up.
const OWN: usize = 4;

impl Tries {
    fn since(got_through: &AtomicU64) -> Self {
        Self {
            rests: 0,
            own: 0,
            others: got_through.load(Ordering::Relaxed),
        }
    }

    /// Count one more; whether it is the coin that is wrong.
    fn failed(&mut self, why: &str, got_through: &AtomicU64) -> bool {
        let now = got_through.load(Ordering::Relaxed);
        let others = std::mem::replace(&mut self.others, now);
        self.own += match now != others {
            true => 2,
            // As the reader words an answer that was none.
            false => usize::from(why.starts_with("HTTP ")),
        };
        self.own >= OWN
    }
}

/// How far back the speed is told by.
const WHILE: Duration = Duration::from_secs(20);

/// How the work on a job ended.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum End {
    /// It is not running any more, by the jobs' file.
    Dropped,
    Done,
    /// It cannot go on.
    Halted(Why),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Planning,
    Reading,
    Candles,
}

/// What a coin costs to read, in bytes or what stands for them.
#[derive(Clone, Copy, Default)]
struct Cost {
    files: f64,
    /// What is asked for page by page, as heavy for its time as the files are for theirs.
    pages: f64,
}

/// How far the job has got, written by the work and read for the snapshot.
struct Board {
    /// One for each market of the job, in its order.
    slots: Vec<Slot>,
    /// The share of each market read before this go.
    before: Vec<f64>,
    /// By market; there when everything is planned.
    costs: OnceLock<Vec<Cost>>,
    phase: Mutex<Phase>,
    /// Markets that are being asked about or read at this moment, and those of them that rest
    /// because nothing came through, by what the exchange's side said.
    busy: AtomicUsize,
    resting: Mutex<Vec<String>>,
    /// Moves with every plan made and every portion proved, whichever coin's.
    got_through: AtomicU64,
    halt: Mutex<Option<Why>>,
}

/// A count that goes back when its holder is done, however that comes.
struct Busy<'a>(&'a AtomicUsize);

impl<'a> Busy<'a> {
    fn on(count: &'a AtomicUsize) -> Self {
        count.fetch_add(1, Ordering::Relaxed);
        Self(count)
    }
}

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

fn lock<T>(of: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Board {
    fn new(job: &Job) -> Self {
        let period = (job.order.to_ms - job.order.from_ms + 1).max(1) as f64;
        let markets = job.markets.iter();
        Self {
            slots: (markets.clone())
                .map(|of| Slot::new(&of.market, state_of(job, of)))
                .collect(),
            before: markets
                .map(|of| of.read.width_ms() as f64 / period)
                .collect(),
            costs: OnceLock::new(),
            phase: Mutex::new(Phase::Planning),
            busy: AtomicUsize::new(0),
            resting: Mutex::default(),
            got_through: AtomicU64::new(0),
            halt: Mutex::default(),
        }
    }

    /// Why nothing goes through, where nothing does.
    fn offline(&self, exchange: &dyn Exchange) -> Option<String> {
        let mut trouble: Vec<String> = (exchange.trouble().into_iter())
            .map(|of| format!("{}: {}", of.host, of.why))
            .collect();
        trouble.extend(lock(&self.resting).iter().cloned());
        let busy = self.busy.load(Ordering::Relaxed);
        (busy > 0 && trouble.len() >= busy).then(|| trouble.swap_remove(0))
    }

    /// The share of the whole job that is done.
    fn done(&self) -> f32 {
        let Some(costs) = self.costs.get() else {
            let sum: f64 = self.before.iter().sum();
            return (sum / self.before.len().max(1) as f64) as f32;
        };
        let (mut done, mut all, mut counted) = (0.0, 0.0, 0);
        for ((slot, before), cost) in self.slots.iter().zip(&self.before).zip(costs) {
            if *before >= 1.0 {
                continue;
            }
            let now = cost.files + cost.pages;
            let own = match slot.state() {
                CoinState::Waiting => 0.0,
                CoinState::Reading(share) => {
                    let received = slot.received.load(Ordering::Relaxed) as f64;
                    received.min(cost.files) + cost.pages * f64::from(share)
                }
                CoinState::Done | CoinState::Failed(_) => now,
            };
            let whole = now / (1.0 - before);
            done += whole * before + own;
            all += whole;
            counted += 1;
        }
        // Those read before weigh as much as the others do on the average.
        let old = (self.slots.len() - counted) as f64;
        let average = if counted > 0 {
            all / counted as f64
        } else {
            1.0
        };
        ((done + old * average) / (all + old * average).max(f64::MIN_POSITIVE)) as f32
    }

    fn view(&self, job: &Job, exchange: &dyn Exchange, pace: &mut Pace) -> JobView {
        let relaxed = Ordering::Relaxed;
        let (mut bytes, mut files) = ((0, 0), (0, 0));
        let mut raw = 0;
        for slot in &self.slots {
            let (weight, received) = (slot.weight.load(relaxed), slot.received.load(relaxed));
            raw += received;
            bytes.0 += match slot.state() {
                CoinState::Reading(_) | CoinState::Waiting => received.min(weight),
                CoinState::Done | CoinState::Failed(_) => weight,
            };
            bytes.1 += weight;
            files.0 += slot.files_done.load(relaxed);
            files.1 += slot.files.load(relaxed);
        }
        let offline = self.offline(exchange);
        // A file read twice after a broken line is one file.
        files.0 = files.0.min(files.1);
        let speed = match &offline {
            None => pace.speed(raw),
            Some(_) => {
                // What came before the line broke says nothing of what comes after.
                *pace = Pace::default();
                0
            }
        };
        let left = (speed > 0 && bytes.1 > 0).then(|| (bytes.1 - bytes.0) / speed);
        let phase = *lock(&self.phase);
        JobView {
            id: job.id,
            set: job.set,
            order: job.order.clone(),
            stage: match (offline, phase) {
                (Some(why), _) => Stage::Offline(why),
                (None, Phase::Planning) => Stage::Planning,
                (None, Phase::Reading) => Stage::Reading,
                (None, Phase::Candles) => Stage::Candles,
            },
            done: self.done().clamp(0.0, 1.0),
            flowing: Some(Flowing {
                bytes,
                files,
                speed,
                left: left.map(Duration::from_secs),
            }),
            coins: (self.slots.iter())
                .map(|slot| Coin {
                    market: Arc::clone(&slot.market),
                    state: slot.state(),
                })
                .collect(),
        }
    }
}

/// The bytes of the last [`WHILE`].
#[derive(Default)]
struct Pace(VecDeque<(Instant, u64)>);

impl Pace {
    /// Bytes a second, given how many have come in all.
    fn speed(&mut self, received: u64) -> u64 {
        let now = Instant::now();
        self.0.push_back((now, received));
        while self.0.len() > 2 && now - self.0[0].0 > WHILE {
            self.0.pop_front();
        }
        let (since, before) = self.0[0];
        let seconds = (now - since).as_secs_f64();
        match seconds >= 1.0 {
            true => (received.saturating_sub(before) as f64 / seconds) as u64,
            false => 0,
        }
    }
}

/// Work on a job until it is done, cannot go on, or is not running any more, and show how far it is.
///
/// Args:
///     seen: The count of the file's changes the job was read at.
///     whys: Why other jobs stand.
///
/// Returns:
///     How it ended, and the count of changes that has been gone by.
pub(super) fn run(
    host: &Host,
    exchange: &dyn Exchange,
    shared: &Shared,
    mut seen: u64,
    job: &Job,
    whys: &HashMap<i64, Why>,
) -> (End, u64) {
    let (stop, board) = (AtomicBool::new(false), Board::new(job));
    let end = std::thread::scope(|scope| {
        let work = scope.spawn(|| {
            let end = work(host, exchange, job, &stop, &board);
            shared.bell.notify_all();
            end
        });
        let (mut jobs, mut read_at, mut pace) = (None, Instant::now(), Pace::default());
        while !work.is_finished() {
            let changed = shared.wait(seen, Some(PACE));
            if changed != seen || read_at.elapsed() >= REREAD || jobs.is_none() {
                (seen, read_at) = (changed, Instant::now());
                match backtest_downloads::jobs() {
                    Ok(now) => {
                        let is_wanted = |of: &Job| of.id == job.id && of.state == State::Running;
                        if !now.iter().any(is_wanted) {
                            stop.store(true, Ordering::Relaxed);
                        }
                        jobs = Some(now);
                    }
                    Err(error) => log::warn!("tape download: the jobs are not read: {error:#}"),
                }
            }
            let view = Arc::new(board.view(job, exchange, &mut pace));
            let jobs = jobs.as_deref().unwrap_or(std::slice::from_ref(job));
            shared.show(Snapshot {
                jobs: views(jobs, whys, Some(&view)),
                unread: None,
            });
        }
        // Whatever broke is in the log already, by the hook of the panics.
        work.join().unwrap_or(End::Halted(Why::Broken))
    });
    (end, seen)
}

/// A coin that is planned.
struct Ready {
    task: Task,
    /// What its quantities count.
    value: TickValue,
}

/// What the threads of a job share.
struct Work<'a> {
    host: &'a Host,
    exchange: &'a dyn Exchange,
    job: &'a Job,
    venue: Venue,
    trades: TradeCache,
    klines: Option<KlineCache>,
    /// Where the prints of a large file wait: beside the store, whose room is looked at.
    dir: &'a Path,
    stop: &'a AtomicBool,
    board: &'a Board,
}

fn work(host: &Host, exchange: &dyn Exchange, job: &Job, stop: &AtomicBool, board: &Board) -> End {
    let path = crate::config::paths::trades_db_path();
    let Some(trades) = trade_cache::handle() else {
        return End::Halted(Why::Store("it did not open".into()));
    };
    let work = Work {
        host,
        exchange,
        job,
        // An exchange this build does not know has no trades to give either.
        venue: match venue_of_key(&job.order.exchange) {
            Some(venue) => venue,
            None => return End::Halted(Why::Sets(format!("exchange {}", job.order.exchange))),
        },
        trades,
        klines: host.source.kline_cache(),
        dir: path.parent().unwrap_or(Path::new(".")),
        stop,
        board,
    };
    work.all();
    if let Some(why) = lock(&board.halt).take() {
        return End::Halted(why);
    }
    match stop.load(Ordering::Relaxed) {
        true => End::Dropped,
        false => End::Done,
    }
}

impl Work<'_> {
    fn all(&self) {
        let (job, board) = (self.job, self.board);
        let unread: Vec<usize> = (0..job.markets.len())
            .filter(|&at| !job.is_read(&job.markets[at]))
            .collect();
        for &at in &unread {
            board.slots[at].set(CoinState::Waiting);
        }
        log::info!(
            "tape download: job {}: {} of {} coin(s) of {} to read",
            job.id,
            unread.len(),
            job.markets.len(),
            job.order.exchange
        );
        let planned = plan::each(&unread, |&at| {
            let _busy = Busy::on(&board.busy);
            let task = self.prepare(at);
            self.ended(at, task)
        });
        let tasks: Vec<(usize, Ready)> = (unread.iter().copied().zip(planned))
            .filter_map(|(at, task)| Some((at, task?)))
            .collect();
        if self.stop.load(Ordering::Relaxed) {
            return;
        }
        let _ = board.costs.set(self.costs(&tasks));
        *lock(&board.phase) = Phase::Reading;
        let next = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..STREAMS.min(tasks.len()) {
                scope.spawn(|| {
                    while let Some((at, ready)) = tasks.get(next.fetch_add(1, Ordering::Relaxed)) {
                        if self.stop.load(Ordering::Relaxed) {
                            return;
                        }
                        let _busy = Busy::on(&board.busy);
                        let began = Instant::now();
                        let coin = self.coin(*at, ready);
                        self.coin_ended(*at, coin, began);
                    }
                });
            }
        });
        if !self.stop.load(Ordering::Relaxed) {
            *lock(&board.phase) = Phase::Candles;
            self.candles();
        }
    }

    /// What the end of a part of a coin's work means to the others; `None` when it was no good one.
    fn ended<T>(&self, at: usize, end: Result<T, Halt>) -> Option<T> {
        let halt = match end {
            Ok(done) => return Some(done),
            Err(halt) => halt,
        };
        let slot = &self.board.slots[at];
        slot.set(CoinState::Waiting);
        match halt {
            Halt::Stopped => self.stop.store(true, Ordering::Relaxed),
            Halt::Job(why) => self.halt(why),
            Halt::Coin(reason) => self.failed(at, reason),
        }
        None
    }

    fn halt(&self, why: Why) {
        lock(&self.board.halt).get_or_insert(why);
        self.stop.store(true, Ordering::Relaxed);
    }

    fn failed(&self, at: usize, reason: Reason) {
        let slot = &self.board.slots[at];
        log::warn!("tape download: {}: {reason:?}", slot.market);
        let noted = backtest_downloads::failed(self.job.id, &slot.market, &reason.text());
        if let Err(error) = noted {
            self.halt(Why::Sets(format!("{error:#}")));
        }
        slot.set(CoinState::Failed(reason));
    }

    fn coin_ended(&self, at: usize, end: Result<Found, Halt>, began: Instant) {
        let Some(found) = self.ended(at, end) else {
            return;
        };
        let slot = &self.board.slots[at];
        log::info!(
            "tape download: {}: {} stretch(es), {} min, in {:.1} s",
            slot.market,
            found.kept.spans().len(),
            found.kept.width_ms() / 60_000,
            began.elapsed().as_secs_f32()
        );
        match worst(found) {
            Some(reason) => self.failed(at, reason),
            None => slot.set(CoinState::Done),
        }
    }

    /// Rest, for nothing came through, and count as such.
    fn rest(&self, why: String, rests: &mut usize) -> Result<(), Halt> {
        let time = RESTS[(*rests).min(RESTS.len() - 1)];
        *rests += 1;
        log::warn!("tape download: no connection ({why}), again in {time:?}");
        lock(&self.board.resting).push(why.clone());
        let until = Instant::now() + time;
        while Instant::now() < until && !self.stop.load(Ordering::Relaxed) {
            std::thread::sleep(PACE);
        }
        let mut resting = lock(&self.board.resting);
        if let Some(at) = resting.iter().position(|of| *of == why) {
            resting.swap_remove(at);
        }
        match self.stop.load(Ordering::Relaxed) {
            true => Err(Halt::Stopped),
            false => Ok(()),
        }
    }

    fn worth(&self, market: &str) -> Result<TickValue, Halt> {
        let worth = self.host.worth(&self.job.order.exchange, market)?;
        let asks_volume = self.job.order.conditions.looks_back_ms() > 0;
        match worth == TickValue::Unknown && asks_volume {
            true => Err(Halt::Coin(Reason::NoContractSize)),
            false => Ok(worth),
        }
    }

    /// Find out what a coin needs, however long there is no connection.
    fn prepare(&self, at: usize) -> Result<Ready, Halt> {
        let (order, of) = (&self.job.order, &self.job.markets[at]);
        let value = self.worth(&of.market)?;
        let period = (order.from_ms, order.to_ms);
        let wanted = plan::wanted(period, &of.read, &order.conditions);
        let mut tries = Tries::since(&self.board.got_through);
        loop {
            let held = (self.trades).held(&order.exchange, &of.market, period.0, period.1);
            let held = held.ok_or_else(|| Halt::Job(Why::Store("no answer".into())))?;
            let market = (self.venue, &*of.market);
            let now_ms = now_unix_ms_i64();
            match plan::task(self.exchange, market, &wanted, &held, now_ms, self.stop) {
                Ok(task) => {
                    self.board.got_through.fetch_add(1, Ordering::Relaxed);
                    let slot = &self.board.slots[at];
                    let hull = wanted.hull().unwrap_or(period);
                    slot.from_ms.store(hull.0, Ordering::Relaxed);
                    slot.wanted_ms.store(hull.1 - hull.0 + 1, Ordering::Relaxed);
                    let weight = task.plans().map(|plan| plan.weight().bytes).sum();
                    slot.weight.store(weight, Ordering::Relaxed);
                    slot.files.store(task.files(), Ordering::Relaxed);
                    return Ok(Ready { task, value });
                }
                Err(error) => self.broke_off(error, &mut tries)?,
            }
        }
    }

    /// A try has come to nothing: rest and let it go on, or end the work on the coin. While others
    /// get through it is not the connection that is wrong, and the coin is not waited for longer.
    fn broke_off(&self, error: BulkError, tries: &mut Tries) -> Result<(), Halt> {
        let why = match error {
            BulkError::Stopped => return Err(Halt::Stopped),
            BulkError::Disk(why) => return Err(Halt::Job(Why::Temp(why))),
            BulkError::Offline(why) => why,
        };
        if tries.failed(&why, &self.board.got_through) {
            return Err(Halt::Coin(Reason::Refused(why)));
        }
        self.rest(why, &mut tries.rests)
    }

    fn costs(&self, tasks: &[(usize, Ready)]) -> Vec<Cost> {
        let weights = tasks.iter().map(|(at, Ready { task, .. })| {
            let weights = task.plans().map(Plan::weight);
            let pages: i64 = weights.map(|weight| weight.pages_ms).sum();
            let time: i64 = task.plans().map(super::file_time).sum();
            let bytes = self.board.slots[*at].weight.load(Ordering::Relaxed);
            (*at, bytes, pages, time)
        });
        let weights: Vec<_> = weights.collect();
        let bytes: u64 = weights.iter().map(|of| of.1).sum();
        let time: i64 = weights.iter().map(|of| of.3).sum();
        let rate = if bytes > 0 {
            bytes as f64 / time.max(1) as f64
        } else {
            1.0
        };
        let mut costs = vec![Cost::default(); self.board.slots.len()];
        for (at, bytes, pages, _) in weights {
            costs[at] = Cost {
                // A coin that needs nothing is something to do all the same.
                files: bytes as f64 + 1.0,
                pages: pages as f64 * rate,
            };
        }
        costs
    }

    /// Read one coin from the beginning of what is wanted to its end.
    fn coin(&self, at: usize, Ready { task, value }: &Ready) -> Result<Found, Halt> {
        let (order, slot) = (&self.job.order, &self.board.slots[at]);
        slot.set(CoinState::Reading(0.0));
        let book = Sets {
            job: self.job.id,
            set: self.job.set,
            exchange: &order.exchange,
            market: &task.market,
        };
        let desk = Desk {
            trades: &self.trades,
            free: &|| free_on(self.dir),
            rest: &|why, rests| self.rest(why.to_owned(), rests),
            klines: self.klines.as_ref(),
            book: &book,
            slot,
            exchange: &order.exchange,
            market: &task.market,
            venue: self.venue,
            stop: self.stop,
        };
        let held = desk.held((order.from_ms, order.to_ms))?;
        let has_tapes = !held.is_empty();
        let mut flow = Flow::new(&desk, &order.conditions, held, *value);
        let read = read(
            self.exchange,
            &mut flow,
            task,
            self.dir,
            &|error, tries| self.broke_off(error, tries),
            &self.board.got_through,
        );
        if let Err(halt) = read {
            flow.rescue();
            return Err(halt);
        }
        let mut found = flow.finish()?;
        // What an earlier go has brought is there too.
        found.any |= has_tapes;
        Ok(found)
    }

    /// Bring the candles runs over the collection's stretches look back on, whichever go has brought
    /// the stretches, and BTC's along the period, where a core names its market.
    fn candles(&self) {
        let (order, set) = (&self.job.order, self.job.set);
        let period = (order.from_ms, order.to_ms.saturating_add(1));
        let stretches = match backtest_sets::stretches_of(set, period) {
            Ok(stretches) => stretches,
            Err(error) => return self.halt(Why::Sets(format!("{error:#}"))),
        };
        let mut tapes: BTreeMap<String, Vec<(i64, i64)>> = BTreeMap::new();
        for of in stretches {
            if of.at.exchange == order.exchange {
                let spans = tapes.entry(of.at.market).or_default();
                spans.push((of.from_ms, of.to_ms));
            }
        }
        let btc = self.host.speaker(&order.exchange).and_then(|of| of.btc);
        let btc = btc.map(|btc| (btc, vec![(order.from_ms, order.to_ms)], true));
        let own = tapes
            .into_iter()
            .map(|(market, tapes)| (market, tapes, false));
        let (_busy, mut rests) = (Busy::on(&self.board.busy), 0);
        for (market, tapes, along) in btc.into_iter().chain(own) {
            if self.bring(&market, &tapes, along, &mut rests).is_err() {
                // Nothing but a stop comes from there.
                return self.stop.store(true, Ordering::Relaxed);
            }
        }
    }

    /// Bring the candles tapes lack. An exchange that does not answer is waited for, but not without
    /// end, and what does not come is no reason to fail: the page shows which tapes lack them, and
    /// has a button of its own.
    ///
    /// Args:
    ///     rests: How many times it was rested for all the markets together.
    fn bring(
        &self,
        market: &str,
        tapes: &[(i64, i64)],
        along: bool,
        rests: &mut usize,
    ) -> Result<(), Halt> {
        let Some(klines) = &self.klines else {
            return Ok(());
        };
        let exchange = &*self.job.order.exchange;
        let holes = (self.host.lacking)(klines, exchange, market, tapes, along);
        let holes = Coverage::from_spans(
            (holes.into_iter().flatten().flatten()).map(|(from, to)| (from, to - 1)),
        );
        let holes: Vec<_> = holes
            .spans()
            .iter()
            .map(|&(from, to)| (from, to + 1))
            .collect();
        loop {
            match candles::top_up(klines, (exchange, self.venue, market), &holes, self.stop) {
                Ok(()) => return Ok(()),
                Err(candles::Lack::Stopped) => return Err(Halt::Stopped),
                Err(candles::Lack::Closed) if *rests < RESTS.len() => {
                    self.rest("no candles come".into(), rests)?;
                }
                Err(candles::Lack::Silent | candles::Lack::Closed) => {
                    log::warn!("tape download: candles of {market} did not come");
                    return Ok(());
                }
            }
        }
    }
}

/// What is to be said of a coin that was gone over: of one that is there what may still come, and of
/// one with nothing at all why. That its last hours are not out yet explains the least.
fn worst(found: Found) -> Option<Reason> {
    let mut reasons = found.reasons;
    if found.any {
        reasons.retain(Reason::may_pass);
    }
    let weight = |reason: &Reason| match reason {
        Reason::Refused(_) | Reason::Damaged(_) | Reason::Cleaned => 0,
        Reason::NotYet => 2,
        _ => 1,
    };
    reasons.sort_by_key(weight);
    reasons.into_iter().next()
}

/// Read what a task wants into a flow.
///
/// Args:
///     temp: For the prints of a file whose end has not come.
///     broke_off: What to do when a reading broke off: an error ends the work, else it is taken up
///         again where nothing is known yet.
///     got_through: Moves with every portion that is proved.
pub(super) fn read(
    exchange: &dyn Exchange,
    flow: &mut Flow<'_>,
    task: &Task,
    temp: &Path,
    broke_off: &dyn Fn(BulkError, &mut Tries) -> Result<(), Halt>,
    got_through: &AtomicU64,
) -> Result<(), Halt> {
    for wanted in &task.wanted {
        for segment in wanted {
            match segment {
                Segment::Held(span) => {
                    flow.open();
                    flow.stored(*span)?;
                    flow.settle()?;
                }
                Segment::Fetch(plan) => {
                    fetch(exchange, flow, plan, temp, broke_off, got_through)?;
                }
            }
        }
        flow.end_run()?;
        flow.settle()?;
    }
    Ok(())
}

fn fetch(
    exchange: &dyn Exchange,
    flow: &mut Flow<'_>,
    plan: &Plan,
    temp: &Path,
    broke_off: &dyn Fn(BulkError, &mut Tries) -> Result<(), Halt>,
    got_through: &AtomicU64,
) -> Result<(), Halt> {
    let Some(to_ms) = plan.pieces.last().map(|piece| piece.to_ms) else {
        return Ok(());
    };
    let (mut plan, mut tries) = (Cow::Borrowed(plan), Tries::since(got_through));
    let desk = flow.desk();
    let received = &desk.slot.received;
    loop {
        let mut intake = Intake::new(&plan, flow, temp)?;
        let (began, mut halt) = (intake.next_ms(), None);
        // The bytes that had come when the last portion was done with.
        let mut whole = (began, received.load(Ordering::Relaxed));
        let read = exchange.read(&plan, temp, received, desk.stop, &mut |event| {
            let took = intake.take(event);
            if intake.next_ms() != whole.0 {
                whole = (intake.next_ms(), received.load(Ordering::Relaxed));
                got_through.fetch_add(1, Ordering::Relaxed);
            }
            match took {
                Ok(()) => ControlFlow::Continue(()),
                Err(why) => {
                    halt = Some(why);
                    ControlFlow::Break(())
                }
            }
        });
        if let Some(halt) = halt {
            return Err(halt);
        }
        let Err(error) = read else {
            intake.finish()?;
            got_through.fetch_add(1, Ordering::Relaxed);
            return Ok(());
        };
        let from_ms = intake.next_ms();
        // The file it broke off in is read anew.
        received.store(whole.1, Ordering::Relaxed);
        if from_ms > began {
            tries = Tries::since(got_through);
        }
        let mut error = Some(error);
        plan = loop {
            if let Some(error) = error.take() {
                broke_off(error, &mut tries)?;
            }
            if from_ms > to_ms {
                return Ok(());
            }
            let (venue, market) = (desk.venue, desk.market);
            let now_ms = now_unix_ms_i64();
            match exchange.plan(venue, market, (from_ms, to_ms), now_ms, desk.stop) {
                Ok(plan) => break Cow::Owned(plan),
                Err(again) => error = Some(again),
            }
        };
    }
}

#[cfg(test)]
pub(super) mod tests;
