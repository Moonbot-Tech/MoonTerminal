//! types items for tick searches.

use super::*;
use crate::ticks::DealKey;

/// Passes of coordinate descent one restart may take before it is called converged, when the
/// caller does not say ([`SearchParams::max_passes`]).
pub const DEFAULT_MAX_PASSES: usize = 16;

/// Restarts of a search nobody chose a count for: the page's own and an AI client's.
pub const DEFAULT_RESTARTS: usize = 20;

/// One deal with its tape, ready to be replayed as often as the search asks.
#[derive(Clone)]
pub struct PreparedDeal {
    pub deal: Deal,
    /// The window's prints, ascending; shared, never copied per evaluation.
    pub ticks: Arc<[Tick]>,
    /// The archived points of the entry line, when the archive holds it; shared like the
    /// tape.
    pub entry_line: Option<Arc<[(i64, f64)]>>,
    /// How far past the close the HELD COVERAGE of this deal's window reaches, in
    /// milliseconds — the caller's word from the tile store, not the last print's stamp: a
    /// quiet market prints nothing for seconds, and a tail measured by its last print would
    /// read as shorter than what is actually held. This deal's own exit horizon;
    /// a covered row holds at least the model's tail
    /// (`required_spans`), so it is never under `TAIL_MS` there.
    pub trail_ms: i64,
    /// The values the deal's own strategy holds now, in strategy spelling — the base every
    /// variant and every point of a search is laid over on THIS deal. Shared by the deals of
    /// one strategy; empty when the strategy could not be read, and then every field reads as
    /// default.
    pub own: Arc<HashMap<String, String>>,
}

/// One item of a search's sample: the points are priced on it, and it is what the sample is cut by.
/// A real trade ([`PreparedDeal`]) is one, and makes one trade under a point or none; a stretch of
/// tape is one for an outside engine, and may make several.
pub trait SampleItem: Clone + Send + Sync {
    /// What tells one item of a sample from another.
    type Key: Clone + Eq + std::hash::Hash + Send + Sync;

    fn key(&self) -> Self::Key;

    /// Every value of the strategy it is run under, as [`PreparedDeal::own`].
    fn own(&self) -> &Arc<HashMap<String, String>>;

    /// When it is over, Unix ms: a sample is in this order, and its latest items are held back.
    fn over_ms(&self) -> i64;

    /// The earliest moment a run of it trades or decides on.
    fn reads_from(&self) -> i64;

    /// The latest moment a run of it can read.
    fn reads_to(&self) -> i64;

    /// Its number, for the log.
    fn id(&self) -> i64;

    /// The corridor its entry was really made with and the deltas along its order, where it has
    /// one to keep ([`SearchParams::keep_corridor`]).
    fn own_corridor(&self) -> Option<(MshotParams, Vec<Deltas>)> {
        None
    }

    /// What the items made in life: what an answer's risk is held to, and what it is compared with
    /// where the strategies' own replay is no account of them. `None` for items nobody traded:
    /// the strategies as they stand under the same engine are all there is.
    fn fact(_items: &[Self]) -> Option<Tally> {
        None
    }

    /// The tally of the strategies as they stand, when `scored` is a whole account of `items` of
    /// them.
    fn account(scored: VariantScore, items: usize) -> Option<Tally>;

    /// The fewest trades an answer fitted on `items` items must make when the caller does not say
    /// ([`SearchParams::min_n`]).
    ///
    /// Args:
    ///     items: The items it is fitted on.
    ///     base: What the strategies as they stand make on them, when known.
    fn least_trades(items: usize, base: Option<&Tally>) -> i64;
}

impl SampleItem for PreparedDeal {
    type Key = DealKey;

    fn key(&self) -> DealKey {
        self.deal.key()
    }

    fn own(&self) -> &Arc<HashMap<String, String>> {
        &self.own
    }

    fn over_ms(&self) -> i64 {
        self.deal.close_ms
    }

    /// Its first print or the start of its delta evaluation. Earlier look-back history (SellLevel
    /// bars) is deliberately not counted: it was known at decision time.
    fn reads_from(&self) -> i64 {
        self.ticks
            .first()
            .map_or(i64::MAX, |tick| tick.time_ms.floor() as i64)
            .min(super::super::deltas::eval_span(&self.deal).0)
    }

    /// Quiet held coverage past its close included.
    fn reads_to(&self) -> i64 {
        self.deal.close_ms.saturating_add(self.trail_ms.max(0)).max(
            self.ticks
                .last()
                .map_or(i64::MIN, |tick| tick.time_ms.ceil() as i64),
        )
    }

    fn id(&self) -> i64 {
        self.deal.report_uid
    }

    fn own_corridor(&self) -> Option<(MshotParams, Vec<Deltas>)> {
        match &self.deal.own_entry {
            Some(EntryParams::MoonShot(own)) => Some((own.clone(), self.deal.entry_deltas())),
            _ => None,
        }
    }

    fn fact(items: &[Self]) -> Option<Tally> {
        Some(fact_tally(items))
    }

    fn account(scored: VariantScore, items: usize) -> Option<Tally> {
        scoring::whole_replay(scored, items)
    }

    fn least_trades(items: usize, _base: Option<&Tally>) -> i64 {
        default_min_n(items)
    }
}

impl PreparedDeal {
    /// Limit replay to this deal's held coverage, preserving a print exactly at its end.
    ///
    /// Other deals' shorter trails must not discard an exit this deal's tape can answer.
    /// A negative trail means no held tape past the close; quiet covered time needs no prints.
    pub fn clip_to_trail(&mut self) {
        let end_ms = self.deal.close_ms.saturating_add(self.trail_ms.max(0));
        let keep = self.ticks.partition_point(|t| t.time_ms <= end_ms as f64);
        if keep < self.ticks.len() {
            self.ticks = Arc::from(&self.ticks[..keep]);
        }
    }
}

/// What one search varies and how.
pub struct SearchParams<'a> {
    /// Values held over every deal's own base ([`PreparedDeal::own`]) before the point is laid
    /// on — the axis passes the variant's edits for every search, so the fields it leaves alone
    /// run at what the earlier searches found. The fields it varies are not held: their values
    /// here are set aside, and each starts from the strategies, or from its grid step where a
    /// strategy holds it off the grid (`pinned`; [`SearchResult::searched`]).
    /// Empty searches from the strategies as they stand.
    pub held: &'a HashMap<String, String>,
    /// Schema defaults for the keys a deal's base leaves out.
    pub defaults: &'a HashMap<String, f64>,
    /// The strategy kind of the sample, for the fields the grid offers.
    pub kind: &'a str,
    /// Whether the Entry group is searched (only when the kind has an entry model).
    pub vary_entry: bool,
    /// Whether the Exit group is searched.
    pub vary_exit: bool,
    /// Field keys held at each deal's base value.
    pub locked: &'a HashSet<String>,
    /// Each number field's candidate values (`params::range::resolve`); a number field without
    /// one has nothing to try and is not varied.
    pub grids: &'a Grids,
    /// Restart count, at least 1.
    pub restarts: usize,
    /// Minimum trades a point must keep; `None` for what the sample's items ask
    /// ([`SampleItem::least_trades`]): half the train deals of real trades.
    pub min_n: Option<i64>,
    /// Base seed of the restarts; `None` draws one from the clock.
    pub seed: Option<u64>,
    /// Share of the period, oldest first, the search may fit on.
    pub train_frac: f64,
    /// Passes of coordinate descent per restart, at least 1.
    pub max_passes: usize,
    /// The model's own settings, the entry method among them.
    pub model: ModelSettings,
    /// Whether a point whose entry corridor comes nearer the price than a trade's own, at any
    /// moment of that trade's entry order, is out of the search
    /// ([`MshotParams::never_closer_than`]). The point rule is read only while an Entry field is
    /// searched or held: a search of the exit alone moves no corridor, and neither does a
    /// searchable Entry group whose every field is locked. In every search it also takes out of
    /// the sample the deals the strategies as stored already come nearer than
    /// (`tally::nearer_at_base`): their replayed entry is one the fills-only sample cannot vouch
    /// for.
    pub keep_corridor: bool,
    /// How much riskier than the fact an answer may be, on the deals it is fitted on: a point
    /// past a limit is refused ([`risk`]).
    pub risk: RiskLimits,
    /// Whether a search of both groups screens the entry moves of each step under the exit found
    /// so far and runs a whole exit descent under the best few only ([`screen`]). Read only when
    /// both groups are searched.
    pub screen_entry: bool,
}

/// Why a search came back with nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchMiss {
    /// Nothing to search — no deals, no field to vary — or the run was stopped before its
    /// first point was scored.
    Nothing,
    /// No point the search visited kept `min_n` trades.
    Floor,
    /// No point the search visited kept a corridor it may propose: `MShotPriceMin` below
    /// `MShotPrice` where the strategy had them so ([`MshotParams::is_ordered`]), and, under
    /// [`SearchParams::keep_corridor`], every trade's corridor at least as far from the price as
    /// the trade's own.
    Corridor,
    /// No point the search visited could place the take of every deal it is fitted on: some
    /// deal lacks the record the kind's take rule reads (a hook's stated take, a strike's
    /// detect, a Spread's recorded take — `ExitModel::take_known`). The deals are fit ones —
    /// fitness is judged at the settings each ran with — so this is usually a strategy whose
    /// take settings now differ from theirs; the point is refused whole rather than the deal
    /// dropped, so every point is scored on the same deals. Told apart from [`Self::Corridor`]
    /// because the cure differs.
    UnknownTake,
    /// No point the search visited kept its max drawdown and win rate within the risk limits
    /// of the fact ([`SearchParams::risk`]).
    Risk,
    /// No point the search visited closed every deal it bought inside the tape with something
    /// standing to close each trade — a stop, or a trailing without a take profit ([`closing`]).
    Unclosed,
    /// The scored set holds fewer than [`MIN_SEARCH_DEALS`] deals: whatever a search fits on it
    /// is noise, so none is run ([`sample_floor`]).
    TooFew {
        /// Deals the set holds.
        n: usize,
    },
}

/// How a search went — what shows whether its restarts and passes changed anything.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchStats {
    /// Restarts requested, with a minimum of one.
    pub requested: usize,
    /// Whether any restart was abandoned by user Stop or hard cancel; the UI tells them apart.
    pub stopped: bool,
    /// Restarts that ran to the end (a stop leaves the rest out).
    pub restarts: usize,
    /// The restart the answer came from: 0 starts from the strategy itself, but for the fields
    /// pinned on their grids ([`pinned`]).
    /// An unfinished winning restart retains its own index.
    pub best_restart: usize,
    /// Passes of coordinate descent the winning restart took; zero if it never finished.
    pub passes: usize,
    /// Whether the winning restart stopped because a pass changed nothing — `false` means it
    /// was still improving when the pass limit cut it, or the restart never finished.
    pub converged: bool,
    /// Distinct end points among the restarts: 1 means every restart ended at the same point.
    pub distinct: usize,
    /// Point-score requests over the whole run, including folded replays read from the memo.
    pub evaluations: usize,
    /// Restarts that ended on a point the search may not answer — one the corridor rules, the
    /// risk limits or the closing rule (`closing`) refuse. A search of the Entry group steers by
    /// points that leave deals open ([`candidate`]), so its restarts can end on one.
    pub refused: usize,
    /// Deals the strategies as they stand leave open inside the tape, taken out of the sample
    /// before the search (`closing::closable_at_base`).
    pub left_open: usize,
    /// Deals left open by held edits that close as-is, making the scored sample smaller.
    pub left_open_by_held: usize,
    /// Deals whose strategy as it stands places the entry nearer the price than the trade's own
    /// corridor, taken out of the sample before the search under [`SearchParams::keep_corridor`]
    /// (`tally::nearer_at_base`).
    pub nearer_corridor: usize,
    /// Entry points scored by a whole search of the exit under them — a search of both groups
    /// ([`nested`]); zero for a search of one, and for one that walks both groups together.
    pub entry_points: usize,
    /// Points scored on the entry fills of a point scored before ([`fills`]), whether their exit
    /// was replayed or its folded result was read from the memo.
    pub fills_reused: usize,
    /// Point requests refused by a corridor rule.
    pub cornered: usize,
    /// Point requests that kept the corridor but left some deal's take unknown
    /// ([`SearchMiss::UnknownTake`]).
    pub unknown_take: usize,
    /// Point requests refused because replay left at least one deal unjudged.
    pub unjudged_refused: usize,
}

/// What the search found.
#[derive(Clone, Debug)]
pub struct SearchResult {
    /// The winning values, in strategy spelling — only the fields that moved off the base of
    /// at least one deal.
    pub values: Vec<(String, String)>,
    /// The fields the search varied, sorted: each one's answer is in `values`, or it is at the
    /// strategies' own value where that value is on the field's grid ([`pinned`]) — never at what
    /// the held edits had it at, which the search set aside.
    pub searched: Vec<String>,
    /// What they achieve on the deals they were fitted on.
    pub train: Tally,
    /// What they achieve on the deals held back, when any were.
    pub holdout: Option<Tally>,
    /// How many of the deals held back the answer bought and left open inside the tape — none
    /// may be among the deals it was fitted on; the holdout is only scored, so it says them. A
    /// search over an outside engine counts here too the deals the engine had no answer for.
    pub holdout_open: usize,
    /// What the `holdout_open` deals would make closed at the last print of their tapes
    /// ([`VariantScore::open_profit`]) — an estimate beside `holdout`, never part of it.
    pub holdout_open_profit: f64,
    /// The fact over the deals the search was fitted on ([`SampleItem::fact`]); over items nobody
    /// traded, [`Self::base_train`].
    pub fact_train: Tally,
    /// The strategies as they stand — no held edit over them, no field moved — replayed by the
    /// same model over the deals the search was fitted on: what a write of the answer replaces.
    /// The answer is held against this rather than the fact, so the model's own error on the
    /// scope sits on both sides and cancels. `None` where the model cannot judge them whole
    /// there: a deal with an unknown take, one it leaves unjudged or open, or under
    /// `scoring::BASE_MIN_TRADED_PCT` per cent of the deals traded (`scoring::whole_replay`).
    pub base_train: Option<Tally>,
    /// Chronological training deals excluded because their replay windows reach the holdout.
    pub purged: usize,
    /// The fact over the deals held back, when any were — the slice `holdout` is scored on.
    pub fact_holdout: Option<Tally>,
    /// [`Self::base_train`]'s replay over the deals held back; `None` without a holdout too.
    pub base_holdout: Option<Tally>,
    /// Whether the answer loses on the holdout: it leaves a held-back deal open, or its holdout
    /// profit is below what it is held against there ([`Self::holdout_reference`]).
    pub holdout_loses: bool,
    /// The seed the restarts were derived from.
    pub seed: u64,
    /// How the run went.
    pub stats: SearchStats,
}

impl SearchResult {
    /// What the answer is held against on the deals it was fitted on: the strategies as they
    /// stand under the same model, or the fact where the model could not replay them.
    pub fn train_reference(&self) -> &Tally {
        self.base_train.as_ref().unwrap_or(&self.fact_train)
    }

    /// What the answer is held against on the deals held back, when any were — chosen as
    /// [`Self::train_reference`] is, per slice.
    pub fn holdout_reference(&self) -> Option<&Tally> {
        self.base_holdout.as_ref().or(self.fact_holdout.as_ref())
    }

    /// Whether every slice the answer is scored on has the strategies' own replay beside it.
    /// Without one the comparison falls back to the fact and carries the model's error whole,
    /// so it can refuse an answer but never recommend one.
    pub fn base_known(&self) -> bool {
        self.base_train.is_some() && (self.holdout.is_none() || self.base_holdout.is_some())
    }
}

/// A point that leaves deals open inside the tape — an entry whose exits the tape is too short to
/// judge whole — and earns more on the deals it closes than the answer, or stands where the
/// search has no answer ([`candidate`], [`super::Suggested::candidate`]).
#[derive(Clone, Debug)]
pub struct Candidate {
    /// Its values, in strategy spelling — only the fields that moved off the base of at least
    /// one deal, as [`SearchResult::values`].
    pub values: Vec<(String, String)>,
    /// What it makes on the training deals it closed; an open deal is no trade and not in `n`.
    pub train: Tally,
    /// Training deals it bought and left open inside the tape.
    pub open: usize,
    /// Training deals the search was fitted on — those it closed, those it left open and those
    /// it never bought: what its closed share is of.
    pub deals: usize,
}
