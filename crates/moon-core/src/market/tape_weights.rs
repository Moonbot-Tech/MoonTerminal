//! What the recorded tapes weigh and who needs them: the whole file, each saved collection, what
//! deleting a collection would free, the report's own trades, and what is nobody's. And the one
//! call that deletes the last of these and gives the space back to the disk.
//!
//! A tape stays while a trade of the report or a collection needs it. What the trades need is told
//! by the caller, by the rule the start's cleaning goes by; what the collections hold is read here.
//! The rows' weights come off the store's own index, so a count reads no print but of the rows that
//! somebody needs in part (`store::trade::weigh`), and it goes past the store's thread, which serves
//! the charts meanwhile, several markets at a time. Each market's sum is remembered with what claimed
//! it, and a later count weighs only the markets where the tape or a claim moved.
//!
//! Bytes are packed bytes of rows, and of a row needed in part the share of its prints: what is told
//! before a cleaning is within a per cent or so of what it frees, and [`Cleaned`] has that to the
//! byte. The file is a few percent longer: a page holds one row, and the indexes are beside.
//!
//! Counting and cleaning block: off the UI thread only. [`TapeWeights::snapshot`] and the rest do not.

use std::cmp::Reverse;
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};

use anyhow::Context as _;

use crate::db::tuner::threshold_search::search_threads;
use crate::market::keep;
use crate::market::trade_replay::trade_cache::{
    self, Compact, CompactFail, Inventory, KeepMap, RowWeight, TapeFile, TradeCache, TrimProgress,
    part_of,
};
use crate::market::trade_replay::{Coverage, worker};

pub use moon_market_record::store::trade::is_rewriting;

/// An exchange's key and a market of it, as the store spells them.
type Market = (String, String);

/// Reads what the trades of the report keep of a file that holds these markets. Asked anew by every
/// count and every cleaning; an error stops either.
pub type ReadTrades<'a> = &'a dyn Fn(&Inventory) -> anyhow::Result<KeepMap>;

/// The stretches of every saved collection by its id, as the cleaning spares them.
pub type Collections = BTreeMap<i64, KeepMap>;

/// What a collection holds, and what would become of it if it were deleted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Weight {
    /// All it holds, the run-up before each stretch included.
    pub bytes: i64,
    /// What only it needs: what a cleaning would free more, once it is deleted.
    pub freed: i64,
    /// Of what it holds, what trades of the report need too.
    pub trades: i64,
    /// Of what it holds, what each other collection does, by its id. One byte may be held by
    /// several.
    pub shared: BTreeMap<i64, i64>,
}

/// The weights of a moment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Figures {
    /// The file on the disk, its log included.
    pub file_bytes: u64,
    /// Whether the file gets shorter by what is deleted. One of an older build does only after the
    /// daily compaction has rewritten it once, for which the disk must have room twice its size.
    pub gives_back: bool,
    /// Every tape.
    pub bytes: i64,
    /// What the report's trades need, and what the collections hold; the same tape may be both.
    pub trades: i64,
    pub collected: i64,
    /// What nobody needs: what a cleaning frees now.
    pub nobodys: i64,
    /// Every collection by its id, an empty one too.
    pub collections: BTreeMap<i64, Weight>,
}

/// What is under way.
#[derive(Clone, Debug, Default)]
pub enum Work {
    #[default]
    None,
    /// With how far it is, by what the markets cost to weigh; of nothing until that is known.
    Counting(Arc<TrimProgress>),
    /// With how far it is: rows judged of how many, and packed bytes gone.
    Cleaning(Arc<TrimProgress>),
}

/// What there is to show.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// The last figures, which stay while newer ones are counted; `None` before the first.
    pub figures: Option<Arc<Figures>>,
    pub work: Work,
    /// Why the last count did not come out; the figures beside it are then older ones.
    pub failed: Option<Arc<str>>,
}

/// What a cleaning did.
#[derive(Clone, Debug)]
pub struct Cleaned {
    /// Packed bytes deleted.
    pub freed: i64,
    /// Whether the file got shorter by them, or why not. [`CompactFail::NoRoom`]: it cannot yet, and
    /// what comes next is written into the place that is free inside it.
    pub shortened: Result<(), CompactFail>,
    /// The file on the disk before and after, its log included.
    pub file_bytes: (u64, u64),
}

/// One market's share of the figures.
#[derive(Clone, Default)]
struct MarketSum {
    /// What claimed it, by [`fingerprint`].
    claims: u64,
    /// Some row is in the layout of older builds, which is moved to the other without a word.
    legacy: bool,
    bytes: i64,
    trades: i64,
    collected: i64,
    nobodys: i64,
    collections: Vec<(i64, CollectionSum)>,
}

/// One collection's share of a market.
#[derive(Clone, Default)]
struct CollectionSum {
    bytes: i64,
    alone: i64,
    trades: i64,
    shared: BTreeMap<i64, i64>,
}

/// A market whose turn it is to be weighed.
struct Turn<'a> {
    market: &'a Market,
    claims: Claims<'a>,
    /// Its claims by [`fingerprint`].
    print: u64,
    /// About how many rows somebody needs in part, for those are read; and one for the listing.
    cost: u64,
}

/// Who claims a market.
struct Claims<'a> {
    trades: Option<&'a Coverage>,
    collections: Vec<(i64, &'a Coverage)>,
}

/// The store's revisions: what was filed, and what was let go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Moment {
    filed: u64,
    let_go: u64,
}

impl Moment {
    fn now() -> Self {
        Self {
            filed: trade_cache::filed_since(u64::MAX).0,
            let_go: trade_cache::cleanings(),
        }
    }
}

/// What is known of the store.
#[derive(Default)]
struct State {
    /// The last count that came out: the one the figures shown are of.
    counted: Option<Counted>,
    /// As of when the last one was tried.
    tried: Option<Moment>,
}

/// What a count went over.
struct Counted {
    /// As of before the store was read.
    at: Moment,
    /// The moment it began, Unix ms. What was filed later is no part of the figures, and a cleaning
    /// does not judge it either: it may be of a trade the report has not taken in yet.
    at_ms: i64,
    markets: HashMap<Market, MarketSum>,
}

/// Where the tapes are and who claims them.
struct Store<'a> {
    cache: TradeCache,
    path: PathBuf,
    trades: ReadTrades<'a>,
    collections: fn() -> anyhow::Result<Collections>,
    /// Lets go of what is remembered of the store's prints in memory.
    forget: fn(),
}

/// The weights of one store. Counts and cleanings of it run one at a time.
#[derive(Default)]
pub struct TapeWeights {
    state: Mutex<State>,
    shown: Mutex<Snapshot>,
    revision: AtomicU64,
}

/// The weights of this terminal's tapes.
pub static TAPE_WEIGHTS: TapeWeights = TapeWeights {
    state: Mutex::new(State {
        counted: None,
        tried: None,
    }),
    shown: Mutex::new(Snapshot {
        figures: None,
        work: Work::None,
        failed: None,
    }),
    revision: AtomicU64::new(0),
};

/// A panic under one of these locks leaves values that are each still whole.
fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<'a> Store<'a> {
    fn of_terminal(trades: ReadTrades<'a>) -> anyhow::Result<Self> {
        Ok(Self {
            cache: trade_cache::handle().context("the tape store is not running")?,
            path: crate::config::paths::trades_db_path(),
            trades,
            collections: keep::saved_collections,
            forget: worker::forget_tiles,
        })
    }

    fn inventory(&self) -> anyhow::Result<Inventory> {
        let inventory = self.cache.inventory();
        Ok(inventory.context("the tape store did not answer")??)
    }
}

impl TapeWeights {
    /// What there is to show now. Waits for nothing.
    pub fn snapshot(&self) -> Snapshot {
        lock(&self.shown).clone()
    }

    /// Moves whenever [`Self::snapshot`] would answer something else.
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    /// Whether tapes were filed or let go since the last count, one that failed included. A trade
    /// that closed files its tape; a collection that was changed or deleted is known to whoever did
    /// it, and is not seen here.
    pub fn is_behind(&self) -> bool {
        let state = match self.state.try_lock() {
            Ok(state) => state,
            Err(TryLockError::Poisoned(state)) => state.into_inner(),
            // A count under way holds it, and is the answer to the question.
            Err(TryLockError::WouldBlock) => return false,
        };
        state.tried != Some(Moment::now())
    }

    /// Count what moved since the last time, the whole file the first time.
    pub fn count(&self, trades: ReadTrades<'_>) -> anyhow::Result<Arc<Figures>> {
        self.count_in(&self.store(trades)?)
    }

    /// Delete what is nobody's now, and give its space back to the disk.
    ///
    /// Who needs what is read anew. Nothing is deleted where that cannot be read, and nothing that
    /// was filed since the last count, which is made first where there was none.
    ///
    /// Errors:
    ///     Why nothing was deleted, or why the cleaning stopped on its way: an insertion of tapes
    ///     for a collection stops it. What went by then was nobody's.
    pub fn clean(&self, trades: ReadTrades<'_>) -> anyhow::Result<Cleaned> {
        self.clean_in(&self.store(trades)?)
    }

    /// The terminal's store; where there is none, that is what there is to show.
    fn store<'a>(&self, trades: ReadTrades<'a>) -> anyhow::Result<Store<'a>> {
        Store::of_terminal(trades).inspect_err(|error| {
            lock(&self.state).tried = Some(Moment::now());
            let error = format!("{error:#}");
            self.show(|shown| shown.failed = Some(error.into()));
        })
    }

    fn count_in(&self, store: &Store<'_>) -> anyhow::Result<Arc<Figures>> {
        let mut state = lock(&self.state);
        self.count_locked(&mut state, store)
    }

    fn clean_in(&self, store: &Store<'_>) -> anyhow::Result<Cleaned> {
        let mut state = lock(&self.state);
        if state.counted.is_none() {
            self.count_locked(&mut state, store)?;
        }
        let progress = Arc::new(TrimProgress::default());
        self.show(|shown| shown.work = Work::Cleaning(Arc::clone(&progress)));
        let cleaned = clean(&state, store, progress);
        // Also after a failure: a part may be gone.
        let _ = self.count_locked(&mut state, store);
        cleaned
    }

    fn show(&self, change: impl FnOnce(&mut Snapshot)) {
        change(&mut lock(&self.shown));
        self.revision.fetch_add(1, Ordering::Release);
    }

    /// Count and show what came of it.
    fn count_locked(&self, state: &mut State, store: &Store<'_>) -> anyhow::Result<Arc<Figures>> {
        let progress = Arc::new(TrimProgress::default());
        self.show(|shown| shown.work = Work::Counting(Arc::clone(&progress)));
        let figures = count(state, store, &progress).map(Arc::new);
        self.show(|shown| {
            shown.work = Work::None;
            match &figures {
                Ok(figures) => {
                    shown.figures = Some(Arc::clone(figures));
                    shown.failed = None;
                }
                Err(error) => shown.failed = Some(format!("{error:#}").into()),
            }
        });
        figures
    }
}

/// Delete what nobody needs, of what the last count went over.
fn clean(state: &State, store: &Store<'_>, progress: Arc<TrimProgress>) -> anyhow::Result<Cleaned> {
    let counted = state.counted.as_ref().context("nothing was counted")?;
    let keep = (store.trades)(&store.inventory()?)?;
    // The collections are spared by the store itself, which reads them as it deletes.
    let (keep, policy) = (Arc::new(keep), Compact::Full);
    let done = (store.cache).clean_start(keep, counted.at_ms, policy, Some(progress));
    // From here on the store answers as after the cleaning, and what it told before is forgotten;
    // again at the end, for an answer that was on its way.
    (store.forget)();
    let done = done.recv().context("the tape store stopped");
    (store.forget)();
    let done = done??;
    log::info!(
        "[x] tapes cleaned: {} span(s) dropped, {} cut, {} packed bytes gone, file {} -> {} bytes ({:?})",
        done.report.spans_dropped,
        done.report.spans_cut,
        done.report.bytes_dropped,
        done.bytes_before,
        done.bytes_after,
        done.compacted
    );
    Ok(Cleaned {
        freed: done.report.bytes_dropped,
        shortened: done.compacted,
        file_bytes: (done.bytes_before, done.bytes_after),
    })
}

/// Weigh the markets that moved since the last count, and add all of them up.
fn count(state: &mut State, store: &Store<'_>, progress: &TrimProgress) -> anyhow::Result<Figures> {
    let started = std::time::Instant::now();
    let nothing = HashMap::new();
    let last = state.counted.as_ref();
    // Read before the store is, so that a write in between is seen by the next count.
    let (filed, mut moved) = trade_cache::filed_since(last.map_or(0, |last| last.at.filed));
    let let_go = trade_cache::let_go_since(last.map_or(0, |last| last.at.let_go));
    let at = Moment {
        filed,
        let_go: let_go.now,
    };
    state.tried = Some(at);
    let at_ms = moon_market_record::clock::now_unix_ms_i64();
    let known = match (last, let_go.rows) {
        (Some(last), Some(gone)) => {
            moved.extend(gone.into_iter().map(|gone| (gone.exchange, gone.market)));
            &last.markets
        }
        _ => &nothing,
    };

    let inventory = store.inventory()?;
    let trades = (store.trades)(&inventory)?;
    let collections = (store.collections)()?;
    let file = TapeFile::open(&store.path).context("the tapes cannot be read")?;
    let rows = file.row_counts()?;
    let mut markets = HashMap::with_capacity(inventory.keys.len());
    let mut turns = Vec::new();
    for market in &inventory.keys {
        let claims = Claims {
            trades: trades.get(market),
            collections: (collections.iter())
                .filter_map(|(id, held)| Some((*id, held.get(market)?)))
                .collect(),
        };
        let print = fingerprint(&claims);
        let same = known
            .get(market)
            .filter(|sum| sum.claims == print && !sum.legacy && !moved.contains(market));
        if let Some(sum) = same {
            markets.insert(market.clone(), sum.clone());
            continue;
        }
        let rows = rows.get(market).map_or(0, |&rows| rows.max(0) as usize);
        turns.push(Turn {
            market,
            cost: claims.stretches().min(rows) as u64 + 1,
            claims,
            print,
        });
    }
    let weighed = turns.len();
    markets.extend(weigh_all(&store.path, turns, progress)?);
    let gives_back = file.gives_pages_back()?;
    let figures = add_up(
        &markets,
        collections.keys(),
        disk_bytes(&store.path),
        gives_back,
    );
    log::debug!(
        "[x] tapes weighed: {weighed} of {} market(s) in {} ms",
        markets.len(),
        started.elapsed().as_millis()
    );
    state.counted = Some(Counted { at, at_ms, markets });
    Ok(figures)
}

fn disk_bytes(path: &Path) -> u64 {
    let (main, wal) = moon_market_record::disk::db_sizes(path);
    main + wal
}

impl Claims<'_> {
    /// How many stretches they name, one that several name counted for each.
    fn stretches(&self) -> usize {
        let collected = self.collections.iter().map(|(_, held)| *held);
        let all = collected.chain(self.trades);
        all.map(|held| held.spans().len()).sum()
    }
}

/// Tells one set of claims on a market from another.
fn fingerprint(claims: &Claims<'_>) -> u64 {
    let mut hash = DefaultHasher::new();
    claims.trades.map(Coverage::spans).hash(&mut hash);
    for (id, held) in &claims.collections {
        (id, held.spans()).hash(&mut hash);
    }
    hash.finish()
}

/// Everything these hold, as one.
fn union<'a>(of: impl Iterator<Item = &'a Coverage>) -> Coverage {
    let mut spans: Vec<(i64, i64)> = of.flat_map(|held| held.spans().iter().copied()).collect();
    // Ascending, each lands at the end of those before it.
    spans.sort_unstable();
    Coverage::from_spans(spans)
}

/// The most threads that pay in reading the tapes: to judge 2.2 GB took 58.5 s on one, 8.9 on eight,
/// 7.5 on twelve and 10.4 on seventeen (2026-12-26, 24 threads). A run of the backtest has the same
/// bound.
const MAX_THREADS: usize = 12;

/// How many markets are read at once: as many as the backtest runs tapes, which leaves the terminal
/// and its charts their cores.
pub fn reading_threads() -> usize {
    search_threads().min(MAX_THREADS)
}

/// Weigh these markets, several at a time, each thread with the file opened for itself.
fn weigh_all(
    path: &Path,
    mut turns: Vec<Turn<'_>>,
    progress: &TrimProgress,
) -> anyhow::Result<Vec<(Market, MarketSum)>> {
    // The dearest first: one of them begun last would be waited for alone.
    turns.sort_by_key(|turn| Reverse(turn.cost));
    let total = turns.iter().map(|turn| turn.cost).sum();
    progress.total.store(total, Ordering::Relaxed);
    let next = AtomicUsize::new(0);
    let worker = || -> anyhow::Result<Vec<(Market, MarketSum)>> {
        let mut file = TapeFile::open(path).context("the tapes cannot be read")?;
        let mut done = Vec::new();
        while let Some(turn) = turns.get(next.fetch_add(1, Ordering::Relaxed)) {
            let sum = weigh(&mut file, turn.market, &turn.claims, turn.print)
                .with_context(|| format!("the tapes of {}", turn.market.1))
                // The others have nothing to go on for.
                .inspect_err(|_| next.store(turns.len(), Ordering::Relaxed))?;
            progress.done.fetch_add(turn.cost, Ordering::Relaxed);
            done.push((turn.market.clone(), sum));
        }
        Ok(done)
    };
    std::thread::scope(|scope| {
        let workers = 0..reading_threads().min(turns.len());
        let workers: Vec<_> = workers.map(|_| scope.spawn(worker)).collect();
        let mut out = Vec::with_capacity(turns.len());
        for worker in workers {
            match worker.join() {
                Ok(done) => out.extend(done?),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        Ok(out)
    })
}

/// Weigh one market's rows for everybody who claims them.
fn weigh(
    file: &mut TapeFile,
    market: &Market,
    claims: &Claims<'_>,
    print: u64,
) -> anyhow::Result<MarketSum> {
    let of = &claims.collections;
    let trades = claims.trades.cloned().unwrap_or_default();
    let collected = union(of.iter().map(|(_, held)| *held));
    let all = union([&trades, &collected].into_iter());
    // What stays without each of them.
    let without: Vec<Coverage> = (0..of.len())
        .map(|at| {
            let others = of.iter().enumerate().filter(|(other, _)| *other != at);
            let others = others.map(|(_, (_, held))| *held);
            union(others.chain([&trades]))
        })
        .collect();
    let mut sum = MarketSum {
        claims: print,
        collections: (of.iter())
            .map(|(id, _)| (*id, CollectionSum::default()))
            .collect(),
        ..MarketSum::default()
    };
    let rows = file.market_rows(market)?;
    for row in &rows.rows {
        sum.legacy |= row.is_legacy();
        sum.bytes += row.bytes;
        let own: Vec<(usize, Coverage)> = (of.iter().enumerate())
            .map(|(at, (_, held))| (at, part_of(row, held)))
            .filter(|(_, part)| !part.is_empty())
            .collect();
        let parts = parts_of(row, [&all, &trades, &collected], &own, &without, &trades);
        let mut kept = rows.kept_bytes(row, &parts)?.into_iter();
        let mut next = || kept.next().unwrap_or(0);
        let stays = next();
        sum.nobodys += row.bytes - stays;
        sum.trades += next();
        sum.collected += next();
        for (place, (at, _)) in own.iter().enumerate() {
            let of_it = &mut sum.collections[*at].1;
            of_it.bytes += next();
            of_it.alone += stays - next();
            of_it.trades += next();
            for (other, (with, _)) in own.iter().enumerate() {
                if other != place {
                    *of_it.shared.entry(of[*with].0).or_default() += next();
                }
            }
        }
    }
    Ok(sum)
}

/// The parts of a row [`weigh`] asks the bytes of, in the order it takes them: the three everybody
/// is measured by, then for each collection its own, what stays without it, what it shares with the
/// trades, and what with each other one.
fn parts_of(
    row: &RowWeight,
    common: [&Coverage; 3],
    own: &[(usize, Coverage)],
    without: &[Coverage],
    trades: &Coverage,
) -> Vec<Coverage> {
    let mut parts: Vec<Coverage> = common.map(|held| part_of(row, held)).into();
    for (place, (at, part)) in own.iter().enumerate() {
        parts.push(part.clone());
        parts.push(part_of(row, &without[*at]));
        parts.push(part.clip(&part_of(row, trades)));
        let others = own.iter().enumerate().filter(|(other, _)| *other != place);
        parts.extend(others.map(|(_, (_, other))| part.clip(other)));
    }
    parts
}

/// The figures of all the markets together.
fn add_up<'a>(
    markets: &HashMap<Market, MarketSum>,
    collections: impl Iterator<Item = &'a i64>,
    file_bytes: u64,
    gives_back: bool,
) -> Figures {
    let mut out = Figures {
        file_bytes,
        gives_back,
        collections: collections.map(|id| (*id, Weight::default())).collect(),
        ..Figures::default()
    };
    for sum in markets.values() {
        out.bytes += sum.bytes;
        out.trades += sum.trades;
        out.collected += sum.collected;
        out.nobodys += sum.nobodys;
        for (id, of) in &sum.collections {
            let weight = out.collections.entry(*id).or_default();
            weight.bytes += of.bytes;
            weight.trades += of.trades;
            weight.freed += of.alone;
            for (with, bytes) in &of.shared {
                *weight.shared.entry(*with).or_default() += bytes;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests;
