//! What the "Backtest" page holds beside the parameters: the tapes of the period, which of them
//! are played, and what the strategy did on them.
//!
//! An answer belongs to one tape, one strategy and one set of settings, and is kept under all
//! three ([`Cell`]): a press of "Count" runs only what has no answer for the settings on screen, and
//! an answer for other settings stays on screen, pale, until then.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};

use moon_backtest::tuner::tapes::{TapeAnswer, TapeKey, Terms, Tested};
use moon_backtest::tuner::{Missing, Refused, TapeTask, Trust};
use moon_core::db::tuner::VarStats;
use moon_core::db::tuner::ticks::tapes::{Badge, Tape, TapeList, touched_since};
use moon_core::market::trade_replay::trade_cache::cleanings;

use super::count::Count;
use super::sets::{Chosen, SetsState};
use super::tree::{Shown, TreeState};
use crate::load_state::LoadState;

/// The key of a tape for the library and for everything kept by tape.
pub(super) fn key_of(tape: &Tape) -> TapeKey {
    TapeKey {
        exchange_key: Arc::clone(&tape.exchange_key),
        market: Arc::clone(&tape.market),
        from_ms: tape.from_ms,
        to_ms: tape.to_ms,
    }
}

/// What stands for the settings of an answer whose tape got other candles since: of no settings on
/// screen, so it is pale and owed like one of other settings.
pub(super) const OUTDATED: u64 = 0;

/// The parts of the tapes a collection names, and what became of them.
#[derive(Clone, Debug, Default)]
pub(super) struct Cut {
    /// Of each tape of the list, the part that is the collection's.
    pub(super) parts: Vec<(i64, i64)>,
    /// Those whose prints the store no longer holds from end to end.
    pub(super) gone: Vec<bool>,
}

/// The tapes as the page reads them. A row is a STRETCH: a whole tape, or the part of one that a
/// collection names, and then a tape stands here once for every part of it.
#[derive(Clone, Debug, Default)]
pub(super) struct Listed {
    pub(super) list: TapeList,
    /// The stretch of each tape, in the list's order.
    pub(super) keys: Vec<TapeKey>,
    pub(super) badges: Vec<Vec<Badge>>,
    /// The stretches that cannot be played, their prints gone; empty where every one is held.
    gone: Vec<bool>,
    /// The period, its first moment and the first after it, as far as it is over: what the shares of
    /// a coin's tapes are of.
    pub(super) period: (i64, i64),
    /// What the trades on them cost, as one number: a run's fee and margin are read off them.
    pub(super) costs: u64,
}

impl Listed {
    pub(super) fn new(list: TapeList) -> Self {
        let mut costs = DefaultHasher::new();
        for deal in &list.deals.deals {
            let sizing = (deal.sizing).map(|of| (of.cost.to_bits(), of.notional.to_bits()));
            (deal.key(), deal.spent.to_bits(), sizing).hash(&mut costs);
        }
        Self {
            costs: costs.finish(),
            keys: list.tapes.iter().map(key_of).collect(),
            badges: list.tapes.iter().map(|tape| list.badges(tape)).collect(),
            gone: Vec::new(),
            period: (0, 0),
            list,
        }
    }

    /// The same list over a period. One without a beginning begins with the first tape there is.
    ///
    /// Args:
    ///     from_ms: Its first moment, Unix ms; `None` is the whole history.
    ///     to_ms: The first moment after it.
    pub(super) fn over(mut self, (from_ms, to_ms): (Option<i64>, i64)) -> Self {
        let first = || self.list.tapes.iter().map(|tape| tape.from_ms).min();
        self.period = (from_ms.or_else(first).unwrap_or(to_ms), to_ms);
        self
    }

    /// The rows of a collection over the same trades and the same period.
    ///
    /// Args:
    ///     tapes: The tape of each of its stretches.
    ///     cut: The stretches themselves.
    pub(super) fn part(&self, tapes: Vec<Tape>, cut: Cut) -> Self {
        let mut list = self.list.clone();
        list.tapes = tapes;
        let mut listed = Self::new(list).cut(cut);
        listed.period = self.period;
        listed
    }

    /// The same list cut to the parts a collection holds: a trade off the part is none of it.
    fn cut(mut self, cut: Cut) -> Self {
        for (at, &(from_ms, to_ms)) in cut.parts.iter().enumerate() {
            let key = &mut self.keys[at];
            (key.from_ms, key.to_ms) = (from_ms, to_ms);
            let on = |ms: i64| (from_ms..=to_ms).contains(&ms);
            let deals = &self.list.deals.deals;
            (self.list.tapes[at].marks)
                .retain(|&mark| on(deals[mark].buy_ms) || on(deals[mark].close_ms));
            self.badges[at] = self.list.badges(&self.list.tapes[at]);
        }
        self.gone = cut.gone;
        self
    }

    /// Whether a stretch cannot be played because its prints are gone.
    pub(super) fn is_gone(&self, at: usize) -> bool {
        self.gone.get(at).copied().unwrap_or(false)
    }

    /// How much of the period a stretch covers, milliseconds.
    pub(super) fn covered_ms(&self, at: usize) -> i64 {
        let (key, (from, to)) = (&self.keys[at], self.period);
        ((key.to_ms + 1).min(to) - key.from_ms.max(from)).max(0)
    }
}

/// One selected strategy, ready to be run.
#[derive(Clone, Debug)]
pub(super) struct Play {
    pub(super) strategy_id: i64,
    pub(super) core_uid: u64,
    /// The kind's ordinal, by which its badge is known.
    pub(super) kind: u8,
    /// Its core's exchange; `None` while the core is not connected.
    pub(super) exchange: Option<Arc<str>>,
    pub(super) tested: Arc<Tested>,
    /// Its settings as one number.
    pub(super) sig: u64,
}

impl Play {
    /// Its settings with a variant's changes over them as one number.
    pub(super) fn sig_of(&self, changes: &[(String, String)]) -> u64 {
        let mut hasher = DefaultHasher::new();
        (self.sig, changes).hash(&mut hasher);
        hasher.finish()
    }
}

/// A strategy's settings as one number, whatever order they were read in.
pub(super) fn settings_sig(tested: &Tested) -> u64 {
    let own: BTreeMap<&String, &String> = tested.own.iter().collect();
    let mut hasher = DefaultHasher::new();
    (&tested.kind, own).hash(&mut hasher);
    hasher.finish()
}

/// What a strategy did on a tape, or why nobody knows.
pub(super) type Answer = Arc<Result<TapeAnswer, Refused>>;

/// An answer with what it was made under.
#[derive(Clone, Debug)]
pub(super) struct Cell {
    /// [`Play::sig_of`] of the settings.
    pub(super) sig: u64,
    pub(super) terms: Terms,
    pub(super) answer: Answer,
}

impl Cell {
    /// Whether the answer is for good. A store that could not be read may answer the next press, and
    /// a core of the exchange that has connected since tells what its contracts are worth.
    pub(super) fn stands(&self) -> bool {
        !matches!(
            *self.answer,
            Err(Refused::Missing(Missing::Candles | Missing::ContractSize))
        )
    }
}

/// The strategy as it stands, and V1.
pub(super) type Pair = [Option<Cell>; 2];

/// Closed trades by when they closed, Unix ms, each with what it made.
pub(super) type Closes = Arc<[(i64, f64)]>;

/// One column of the figures.
#[derive(Clone, Debug, Default)]
pub(super) struct Column {
    pub(super) stats: VarStats,
    /// The trades whose sum its profit is.
    pub(super) closes: Closes,
    /// The worst closed trade.
    pub(super) worst: Option<f64>,
    /// The sum without the coin that made the most; `None` where fewer than two traded.
    pub(super) without_best: Option<f64>,
    /// The trades still open at the end of their tapes, and what they would make there.
    pub(super) open: usize,
    pub(super) open_profit: f64,
    /// Why the first of the runs that could not be made could not.
    pub(super) why: Option<Refused>,
}

/// What became of the tapes of a count.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Seen {
    /// How many are in the figures of how many asked for: fewer when it was stopped.
    pub(super) done: usize,
    pub(super) of: usize,
    /// Those a strategy entered on.
    pub(super) entered: usize,
    /// Those whose coin the lists keep every strategy off.
    pub(super) unlisted: usize,
    /// Those a strategy could not be run on.
    pub(super) refused: usize,
}

/// The figures of a count: both columns over the same tapes.
#[derive(Clone, Debug)]
pub(super) struct Counted {
    /// The settings they were counted for ([`TapesState::settings`]).
    pub(super) settings: u64,
    /// The tapes that were asked for ([`Shown::sig`]), and the period they were listed over.
    pub(super) asked: u64,
    pub(super) period: (i64, i64),
    pub(super) seen: Seen,
    pub(super) now: Column,
    /// `None` where V1 had nothing in it.
    pub(super) v1: Option<Column>,
    /// The remarks true of every tape, so that a row need not repeat them.
    pub(super) remarks: Vec<moon_backtest::tuner::Remark>,
}

/// How far the check against the strategy's own trades is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum TrustState {
    #[default]
    None,
    /// Being run.
    Running,
    /// Over the own trades known by this number.
    Known(u64, Trust),
}

/// The tapes half of the page's state.
#[derive(Default)]
pub(in crate::analytics::tuner) struct TapesState {
    /// The tapes of the period, whatever set is chosen, and whether their trades are on them.
    pub(super) base: Option<(Arc<Listed>, bool)>,
    /// Whether that list is of the scope before: the new one is being read.
    pub(super) base_behind: bool,
    /// The rows: that list, or the stretches of the chosen collection ([`super::sets`]).
    pub(super) listed: LoadState<Listed>,
    /// Whether the trades are laid on the tapes yet: the rows come before their badges.
    pub(super) marked: bool,
    /// Why the trades could not be laid on them.
    pub(super) unmarked: Option<moon_core::db::ReadFail>,
    /// The report scope the list was read under, as one number.
    pub(super) read_under: Option<u64>,
    /// The store's count of goings when it was read, or when nothing of it was last found gone
    /// ([`cleanings`]).
    pub(super) read_after: u64,
    /// When the page last read the list again because tapes of it went.
    pub(super) caught_up: Option<Instant>,
    /// Whether results are told in per cent.
    pub(super) percent: bool,
    pub(super) list_seq: u64,
    /// Whether the candles before the tapes are being looked at, and the reading of the list
    /// ([`Self::list_seq`]) they were last looked at for.
    pub(super) fives_reading: bool,
    pub(super) fives_of: Option<u64>,
    /// What they lack, and the download of it ([`super::fives`]).
    pub(super) fives: super::fives::FivesState,
    /// The selected strategies ([`super::load`]).
    pub(super) plays: Arc<[Play]>,
    /// What the strategies' store had written when they were read.
    pub(super) strategies_gen: u64,
    /// Every field name the stored versions of the selected strategies hold.
    pub(super) fields: Arc<[String]>,
    /// The exchanges of the cores the window is filtered to, as far as the cores have named them
    /// ([`super::load`]); empty where it is of every core.
    pub(super) scope: BTreeSet<Arc<str>>,
    /// Those of the cores that have not named theirs yet.
    pub(super) unnamed: Vec<u64>,
    /// What is listed, played, open and hidden of them ([`super::tree`]).
    pub(super) tree: TreeState,
    /// Moves with everything [`Shown`] depends on.
    pub(super) rev: u64,
    pub(super) shown: RefCell<Option<(u64, Arc<Shown>)>>,
    /// The saved sets ([`super::sets`]).
    pub(in crate::analytics::tuner) sets: SetsState,
    /// Tapes going into files and coming out of them ([`super::files`]).
    pub(in crate::analytics::tuner) files: super::files::FilesState,
    /// By tape, one pair per strategy of [`Self::plays`].
    answers: HashMap<TapeKey, Vec<Pair>>,
    /// [`Self::lacking`], by the rows and the settings it was worked out for.
    lacking: RefCell<Option<(u64, u64, Arc<[[usize; 2]]>)>>,
    pub(super) counted: Option<Counted>,
    pub(super) count: Option<Count>,
    /// The set and V1 of the count that waits for the list or the strategies to be read again
    /// ([`super::count`]).
    pub(super) count_owed: Option<(Chosen, Vec<(String, String)>)>,
    /// Whether a search has answered since V1 was last emptied in this scope. A value typed into V1
    /// does not move it, so what stands on it above the fields stays where it is.
    pub(in crate::analytics::tuner::ticks) searched: bool,
    /// Moves with every count, so that a stopped one's last word is not taken for the next one's.
    pub(super) count_seq: u64,
    /// This machine against the library's estimate, by the last count.
    pub(super) pace: Option<f64>,
    /// The cores' ways to the exchange and back, once looked up.
    pub(super) round_trips: HashMap<u64, Option<f64>>,
    pub(super) trust: TrustState,
    /// The settings those trades were made with, beside the ones of today.
    pub(super) was: super::trust::Was,
    /// Whether what is to be known of the figures is unfolded ([`super::facts`]).
    pub(super) facts_open: bool,
    pub(super) pane: super::pane::PaneState,
    /// The view with the large chart ([`super::big`]).
    pub(super) big: super::big::BigChart,
    /// The view with the sets unfolded ([`super::manage`]).
    pub(super) manage: super::manage::ManageState,
    /// The strip of the period under the list ([`super::hours`]).
    pub(super) hours: super::hours::HoursState,
}

/// What the strategies made on the tapes of a row under one set of settings, as the row tells it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Made {
    /// The closed trades and their sum.
    pub(super) closed: usize,
    pub(super) sum: f64,
    /// The trades left open at the end, and what they would make there.
    pub(super) open: usize,
    pub(super) open_sum: f64,
    /// The runs kept off the coin by the strategy's lists.
    pub(super) unlisted: usize,
    /// Those that did not enter.
    pub(super) idle: usize,
    pub(super) refused: Vec<Refused>,
}

impl Made {
    /// Whether anything was entered.
    pub(super) fn entered(&self) -> bool {
        self.closed + self.open > 0
    }

    /// Add up the answers of the strategies.
    pub(super) fn of<'a>(answers: impl Iterator<Item = &'a Cell>, percent: bool) -> Option<Self> {
        let mut out: Option<Self> = None;
        for cell in answers {
            let made = out.get_or_insert_default();
            let answer = match &*cell.answer {
                Ok(answer) => answer,
                Err(cause) => {
                    made.refused.push(cause.clone());
                    continue;
                }
            };
            if answer.unlisted {
                made.unlisted += 1;
            } else if answer.trades.is_empty() {
                made.idle += 1;
            }
            for trade in &answer.trades {
                let value = if percent { trade.percent } else { trade.money };
                let (n, sum) = if trade.is_open() {
                    (&mut made.open, &mut made.open_sum)
                } else {
                    (&mut made.closed, &mut made.sum)
                };
                *n += 1;
                *sum += value;
            }
        }
        out
    }
}

impl TapesState {
    /// Something the rows depend on changed.
    pub(super) fn touch(&mut self) {
        self.rev = self.rev.wrapping_add(1);
    }

    /// Whether the store let tapes of the list go since it was read. A store at its limit lets some
    /// old tape go with every new one, and one that is not on the list is nothing to the page.
    pub(super) fn is_behind_store(&mut self) -> bool {
        let Some((base, _)) = self.base.as_ref().filter(|_| !self.base_behind) else {
            return false;
        };
        let now = cleanings();
        if self.read_after == now {
            return false;
        }
        let touched = touched_since(base.list.tapes.iter(), self.read_after);
        if touched.is_some_and(|touched| touched.is_empty()) {
            self.read_after = now;
            return false;
        }
        true
    }

    pub(super) fn data(&self) -> Option<&Arc<Listed>> {
        self.listed.data()
    }

    /// The played tapes with the strategies that play on each, by their places.
    pub(super) fn played_at(&self, shown: &Shown) -> Vec<(usize, usize)> {
        let Some(listed) = self.data() else {
            return Vec::new();
        };
        let home = self.home();
        (shown.played.iter())
            .flat_map(|&at| {
                let exchange = &*listed.keys[at].exchange_key;
                self.plays_on(exchange, &home).map(move |play| (at, play))
            })
            .collect()
    }

    /// Of each strategy, how many played tapes lack one column for the settings on screen, and how
    /// many lack both: what a press of "Count" would run.
    pub(super) fn lacking(&self, changes: &[(String, String)]) -> Arc<[[usize; 2]]> {
        let settings = self.settings(changes);
        if let Some((rev, known, lacking)) = &*self.lacking.borrow()
            && (*rev, *known) == (self.rev, settings)
        {
            return Arc::clone(lacking);
        }
        let mut lacking = vec![[0; 2]; self.plays.len()];
        let sigs = self.sigs(changes);
        let sides = 1 + usize::from(!changes.is_empty());
        if let Some(listed) = self.data() {
            for (at, play) in self.played_at(&self.shown()) {
                let pair = self
                    .pairs(&listed.keys[at])
                    .and_then(|pairs| pairs.get(play));
                let has = |side: usize| {
                    let cell = pair.and_then(|pair| pair[side].as_ref());
                    cell.is_some_and(|cell| cell.sig == sigs[play][side] && cell.stands())
                };
                let missing = (0..sides).filter(|&side| !has(side)).count();
                if missing > 0 {
                    lacking[play][missing - 1] += 1;
                }
            }
        }
        let lacking: Arc<[[usize; 2]]> = lacking.into();
        *self.lacking.borrow_mut() = Some((self.rev, settings, Arc::clone(&lacking)));
        lacking
    }

    /// What the settings on screen come to as one number: the strategies as they stand with V1's
    /// changes.
    pub(super) fn settings(&self, changes: &[(String, String)]) -> u64 {
        let mut hasher = DefaultHasher::new();
        // The same runs told in per cent are other figures.
        self.percent.hash(&mut hasher);
        for play in self.plays.iter() {
            play.sig_of(changes).hash(&mut hasher);
        }
        hasher.finish()
    }

    /// What the strategies made on a tape, the first number for "now" and the second for V1, with
    /// the pairs it was read off.
    pub(super) fn made(&self, key: &TapeKey, side: usize) -> Option<(Made, &[Pair])> {
        let pairs = self.answers.get(key)?;
        let cells = pairs.iter().filter_map(|pair| pair[side].as_ref());
        Some((Made::of(cells, self.percent)?, pairs))
    }

    /// The settings on screen of each strategy as one number, as it stands and as V1.
    pub(super) fn sigs(&self, changes: &[(String, String)]) -> Vec<[u64; 2]> {
        (self.plays.iter())
            .map(|play| [play.sig_of(&[]), play.sig_of(changes)])
            .collect()
    }

    /// Whether a tape's figures are of the settings on screen.
    ///
    /// Args:
    ///     sigs: [`Self::sigs`] of them.
    pub(super) fn is_fresh(&self, pairs: &[Pair], side: usize, sigs: &[[u64; 2]]) -> bool {
        (sigs.iter().zip(pairs)).all(|(sigs, pair)| {
            pair[side]
                .as_ref()
                .is_none_or(|cell| cell.sig == sigs[side])
        })
    }

    pub(super) fn pairs(&self, key: &TapeKey) -> Option<&[Pair]> {
        self.answers.get(key).map(Vec::as_slice)
    }

    /// Take an answer.
    pub(super) fn answer(&mut self, key: TapeKey, play: usize, side: usize, cell: Cell) {
        let pairs = self.answers.entry(key).or_default();
        if pairs.len() <= play {
            pairs.resize_with(self.plays.len().max(play + 1), Default::default);
        }
        pairs[play][side] = Some(cell);
    }

    /// The candles of some tapes are others than they were: what was made on them, and the figures
    /// it is in, are of before.
    pub(super) fn outdate(&mut self, came: impl Fn(&TapeKey) -> bool) {
        let mut told = false;
        for (_, pairs) in self.answers.iter_mut().filter(|(key, _)| came(key)) {
            for cell in pairs.iter_mut().flatten().flatten() {
                cell.sig = OUTDATED;
                told = true;
            }
        }
        if told {
            // A check under way is over the candles of before: its word is not taken.
            self.trust = TrustState::None;
            self.count_seq = self.count_seq.wrapping_add(1);
            if let Some(counted) = &mut self.counted {
                counted.settings = OUTDATED;
            }
        }
    }

    /// Whether the figures are of the settings and the tapes on screen.
    pub(super) fn is_counted(&self, changes: &[(String, String)]) -> bool {
        (self.counted.as_ref()).is_some_and(|counted| {
            counted.settings == self.settings(changes) && counted.asked == self.shown().sig
        })
    }

    /// Whether the figures are of other settings or of other tapes than those on screen, or a count
    /// under way has not told its own yet.
    pub(super) fn is_pale(&self, changes: &[(String, String)]) -> bool {
        match (&self.count, &self.counted) {
            (_, None) => false,
            (Some(count), Some(counted)) => !count.is_of(counted),
            (None, Some(_)) => !self.is_counted(changes),
        }
    }

    /// Whether every played tape is counted for the settings on screen, so that another press would
    /// find nothing to run.
    pub(super) fn is_whole(&self, changes: &[(String, String)]) -> bool {
        self.is_counted(changes)
            && (self.counted.as_ref()).is_some_and(|counted| counted.seen.done == counted.seen.of)
            && self.lacking(changes).iter().all(|runs| *runs == [0, 0])
    }

    /// Whether the list is as read as it will be: with the trades laid on it, or without them for
    /// a reason that is known.
    pub(in crate::analytics::tuner::ticks) fn settled(&self) -> bool {
        match self.listed {
            LoadState::Loading { .. } => false,
            LoadState::Ready(_) => self.marked,
            LoadState::NotReady | LoadState::Failed(_) => true,
        }
    }

    /// The selected strategies changed. The answers of others are no answers of theirs, not even
    /// pale ones.
    pub(super) fn take_plays(&mut self, plays: Arc<[Play]>, fields: Arc<[String]>) {
        let same = |a: &Play, b: &Play| (a.strategy_id, a.core_uid) == (b.strategy_id, b.core_uid);
        let kept = self.plays.len() == plays.len()
            && self.plays.iter().zip(plays.iter()).all(|(a, b)| same(a, b));
        if !kept {
            self.drop_answers();
        }
        self.plays = plays;
        self.fields = fields;
        self.touch();
    }

    /// Forget what was counted.
    pub(super) fn drop_answers(&mut self) {
        self.answers.clear();
        self.tree.idle.clear();
        self.counted = None;
        self.trust = TrustState::None;
        self.touch();
    }

    /// The scope changed: what runs over the previous one stops.
    pub(in crate::analytics::tuner::ticks) fn invalidate(&mut self) {
        self.stop_count();
        self.count = None;
        self.count_owed = None;
        self.searched = false;
        self.count_seq = self.count_seq.wrapping_add(1);
        if self.trust == TrustState::Running {
            self.trust = TrustState::None;
        }
    }

    /// How many runs a search is made over.
    pub(in crate::analytics::tuner::ticks) fn runs(&self) -> usize {
        self.shown().runs
    }

    /// How many tapes they are over: with several strategies a tape is run more than once, and is
    /// still one tape to learn from.
    pub(in crate::analytics::tuner::ticks) fn played(&self) -> usize {
        self.shown().played.len()
    }

    /// Whether the strategies are being counted.
    pub(in crate::analytics::tuner) fn is_counting(&self) -> bool {
        self.count.is_some()
    }

    /// The time left of the count under way, by what it has done.
    pub(super) fn left(&self) -> Option<Duration> {
        self.count.as_ref().and_then(Count::left)
    }
}

/// The figures of one column over the runs that are done.
pub(super) fn column_of(tasks: &[TapeTask], answers: &[Answer]) -> Column {
    use moon_backtest::tuner::tapes::TapeColumn;
    let owned = answers.iter().map(|answer| (**answer).clone()).collect();
    let column = TapeColumn::of(tasks, owned);
    let value = |percent: bool, trade: &moon_backtest::tuner::tapes::TapeTrade| {
        if percent { trade.percent } else { trade.money }
    };
    let closes: Closes = (tasks.iter().zip(&column.answers))
        .filter_map(|(task, answer)| Some((task.percent, answer.as_ref().ok()?)))
        .flat_map(|(percent, answer)| answer.trades.iter().map(move |trade| (percent, trade)))
        .filter(|(_, trade)| !trade.is_open())
        .map(|(percent, trade)| (trade.exit.t_ms, value(percent, trade)))
        .collect();
    let worst = closes.iter().map(|&(_, made)| made).min_by(f64::total_cmp);
    // The coins, each with what it made: one of them may be the whole result.
    let mut coins: HashMap<(&str, &str), f64> = HashMap::new();
    for (task, answer) in tasks.iter().zip(&column.answers) {
        let trades = answer.iter().flat_map(|answer| &answer.trades);
        for trade in trades.filter(|trade| !trade.is_open()) {
            let coin = (&*task.key.exchange_key, &*task.key.market);
            *coins.entry(coin).or_default() += value(task.percent, trade);
        }
    }
    let best = coins.values().copied().max_by(f64::total_cmp);
    let closed = &column.closed;
    Column {
        stats: moon_core::db::tuner::ticks::stats_of(closed.tally.clone(), closed.spent),
        closes,
        worst,
        without_best: best
            .filter(|_| coins.len() > 1)
            .map(|best| closed.tally.profit - best),
        open: closed.open,
        open_profit: closed.open_profit,
        why: column
            .answers
            .iter()
            .find_map(|answer| answer.as_ref().err().cloned()),
    }
}

#[cfg(test)]
pub(super) mod tests;
