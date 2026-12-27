//! State of the "Entry/Exit" axis: the scope's deals with what the terminal holds for each
//! (tape covered or not, the model's verdict on the fact), the KPI of the whole scope beside
//! the KPI of the replayable subset, the "now" values of the parameter grid, and the queue of
//! tape fetches the user asked for.
//!
//! Split from the rendering (`ticks/mod.rs`) like every other axis: the load paths write here,
//! the render path only reads.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::Entity;
use moon_ui::MoonInputState;

use super::axis::TicksAxis;
use super::tape::{PackedTape, PendingDeal};
use crate::load_state::LoadState;
use moon_core::db::tuner::VarStats;
use moon_core::db::tuner::threshold_search::SearchHandle;
use moon_core::db::tuner::ticks::params::range::{FieldSpan, TickRange};
use moon_core::db::tuner::ticks::params::{ParamGroup, ParamSection, TICK_PARAMS, TickParam};
use moon_core::db::tuner::ticks::search::{self, SearchResult};
use moon_core::db::tuner::ticks::{Deal, Verdict, fit_for_search, fit_on_fact_stop};
use moon_core::market::trade_replay::TickStatus;
use moon_core::market::trade_replay::venue_caps::TickValue;

/// Share of hits under which a group is flagged, per cent, when the search settings do not say.
/// A warning, not a lock (LinKvo, 2026-09-26): the search learns on the reproduced trades alone
/// (`fit_for_search`, and `fit_on_fact_stop` where admitted), and the accuracy line under the
/// grid says how much of the history that is — a group under the share may still be searched, its heading says the answer speaks for
/// fewer trades (`TicksState::gate_pct`).
pub(in crate::analytics::tuner) const DEFAULT_GATE_PCT: u32 = 80;

/// The Entry/Exit axis holds 30 % back by default: a point fitted on the whole period has no
/// out-of-sample check. The By-filter axis keeps its own default (`filter::state::DEFAULT_TRAIN`).
pub(in crate::analytics::tuner) const TICKS_DEFAULT_TRAIN: usize = 70;

/// Bytes of tape kept in memory across every fit row, for the variants and the search — what
/// four million prints took before they were packed ([`PackedTape`]), which now holds three times
/// as many. Past it a row is still "covered" — the model ran on it — but its tape is let go and
/// the row sits out of the variant columns; the caption says how many.
pub(in crate::analytics::tuner) const MAX_RETAINED_BYTES: usize = 4_000_000 * 24;

pub(in crate::analytics::tuner) use moon_core::db::tuner::ticks::{DealId, DealKey};

/// What the terminal holds for one deal's window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::analytics::tuner) enum TapeStatus {
    /// The prints cover the window: the model ran.
    Covered,
    /// Nothing, or a hole, inside the window; a fetch may fill it.
    Missing,
    /// No way to ask: the core is not connected, or the coin resolves to no market of its
    /// catalog and to none the local tape store holds. The fetch button skips such rows.
    NoAddress,
    /// A fetch is in flight for this row.
    Fetching,
    /// A fetch answered without covering the window; the venue's own word on why.
    Refused(TickStatus),
}

/// One deal of the table with everything the replay learned about it.
#[derive(Clone, Debug)]
pub(in crate::analytics::tuner) struct DealRow {
    pub(in crate::analytics::tuner) deal: Deal,
    pub(in crate::analytics::tuner) tape: TapeStatus,
    /// The fact reproduced, or `None` while the tape is missing.
    pub(in crate::analytics::tuner) verdict: Option<Verdict>,
    /// `(exchange_key, market)` of the deal's core, resolved at load time; `None` is
    /// [`TapeStatus::NoAddress`].
    pub(in crate::analytics::tuner) address: Option<Arc<RowAddress>>,
    /// The window's prints, packed, kept for the variants and the search while the row is fit
    /// and the memory cap allows; `None` otherwise.
    pub(in crate::analytics::tuner) ticks: Option<PackedTape>,
    /// The archived points of the trade's own entry line, when the archive holds it —
    /// where the order stood before the tape begins, and the core's first moves.
    pub(in crate::analytics::tuner) entry_line: Option<Arc<[(i64, f64)]>>,
    /// What the terminal HOLDS of the window, as `(lead_ms, trail_ms)`: how far before the
    /// entry and past the exit the held coverage reaches, including the requested tail.
    /// `None` until the tape stage answered, or
    /// when it holds nothing. The table's "tape" column; each replay uses this row's own trail.
    pub(in crate::analytics::tuner) held: Option<(i64, i64)>,
}

impl DealRow {
    pub(in crate::analytics::tuner) fn unread(
        deal: Deal,
        address: Option<Arc<RowAddress>>,
    ) -> Self {
        Self {
            deal,
            tape: if address.is_some() {
                TapeStatus::Missing
            } else {
                TapeStatus::NoAddress
            },
            verdict: None,
            address,
            ticks: None,
            entry_line: None,
            held: None,
        }
    }

    /// Classify a short tail against the pass's shared admission inputs.
    pub(in crate::analytics::tuner) fn short_tail_with(
        &self,
        admission: &super::tail::Admission,
    ) -> bool {
        let (Some(_), Some((_, trail))) = (&self.address, self.held) else {
            return false;
        };
        self.tape == TapeStatus::Covered
            && trail >= 0
            && trail < i64::from(admission.min_s) * 1_000
            && !admission.fillable(self, trail)
    }

    /// Offer station candidates using the same policy throughout the pass.
    pub(in crate::analytics::tuner) fn station_candidate_with(
        &self,
        admission: &super::tail::Admission,
    ) -> bool {
        self.address.is_some()
            && (matches!(self.tape, TapeStatus::Missing | TapeStatus::Refused(_))
                || (self.reproduced()
                    && !admission.holds(self.held)
                    && !self.short_tail_with(admission)))
    }

    /// Automatic reloads wait for publication; an explicit fetch can still requeue the row.
    pub(in crate::analytics::tuner) fn autoload_ready_at(&self, now_ms: i64) -> bool {
        !matches!(self.tape,
            TapeStatus::Refused(TickStatus::ArchivePending { retry_at_ms }) if now_ms < retry_at_ms)
    }

    /// Cancel a progress mark without losing the model coverage a short-tail refill started with.
    fn unmark_fetching(&mut self) {
        if self.tape == TapeStatus::Fetching {
            self.tape = if self.verdict.is_some() {
                TapeStatus::Covered
            } else {
                TapeStatus::Missing
            };
        }
    }

    /// Check fetch reach against the population's captured source policy and clock.
    pub(in crate::analytics::tuner) fn fetchable_with(
        &self,
        admission: &super::tail::Admission,
    ) -> bool {
        let now_ms = admission.now_ms;
        let min_tail_s = admission.min_s;
        let Some(address) = &self.address else {
            return false;
        };
        if matches!(
            self.tape,
            TapeStatus::Missing | TapeStatus::Refused(TickStatus::ArchivePending { .. })
        ) {
            if address.venue.is_some() {
                return true;
            }
            let Some((from, to)) = moon_core::db::tuner::ticks::model_window(
                &self.deal,
                moon_core::market::trade_replay::margin_ms(),
                moon_core::market::trade_replay::long_position_ms(),
            )
            .and_then(|window| window.focus_spans().hull()) else {
                return false;
            };
            return super::fetch::job::reachable_after_station(
                address.venue,
                &address.market,
                from,
                to,
                self.deal.close_ms,
                now_ms,
            );
        }
        let trail_ms = self.held.map_or(0, |(_, trail)| trail.max(0));
        if self.short_tail_with(admission) {
            return false;
        }
        self.reproduced()
            && trail_ms < i64::from(min_tail_s) * 1_000
            && if address.venue.is_some() {
                use moon_core::market::trade_replay::venue_caps::{Fetchable, fetchable};
                matches!(
                    fetchable(
                        address.venue,
                        &address.market,
                        self.deal.close_ms.saturating_add(trail_ms),
                        now_ms
                    ),
                    Fetchable::Rest | Fetchable::Archive
                )
            } else {
                super::fetch::job::reachable_after_station(
                    address.venue,
                    &address.market,
                    self.deal.close_ms.saturating_add(trail_ms),
                    self.deal
                        .close_ms
                        .saturating_add(i64::from(min_tail_s) * 1_000),
                    self.deal.close_ms,
                    now_ms,
                )
            }
    }

    /// Whether the variants and the search run on this row: it is [`Self::reproduced`], holds
    /// the shortest tail or an unfillable short tail, and has no hole between the buy and the close
    /// (`Deal::gap`). The table shows every row; this is the sample.
    pub(in crate::analytics::tuner) fn fit_with(&self, admission: &super::tail::Admission) -> bool {
        self.reproduced()
            && (admission.holds(self.held) || self.short_tail_with(admission))
            && self.deal.gap.is_none()
    }

    /// Whether the tape covers the window and the model reproduced the trade on its own
    /// settings (`fit_for_search`), or missed only its stop's moment within the admitted bound
    /// (`fit_on_fact_stop`) — the part of [`Self::fit_with`] the footer's counts of the rows
    /// left out for their tape (a short tail, a hole) start from.
    pub(in crate::analytics::tuner) fn reproduced(&self) -> bool {
        self.tape == TapeStatus::Covered
            && self.verdict.as_ref().is_some_and(|v| {
                fit_for_search(v) || fit_on_fact_stop(v, &super::model_cfg::current())
            })
    }

    /// Whether the row is in the sample on the fact's own stop alone (`fit_on_fact_stop`): its
    /// stop missed only the moment. Such a row joins a run only when the run leaves that stop
    /// standing (`params::moves_fact_stop`, [`super::variants`]'s `prepared_deals`).
    pub(in crate::analytics::tuner) fn on_fact_stop(&self) -> bool {
        self.on_fact_stop_with(&super::model_cfg::current())
    }

    /// [`Self::on_fact_stop`] under `model`, for a caller that reads the settings once for many
    /// rows.
    pub(in crate::analytics::tuner) fn on_fact_stop_with(
        &self,
        model: &moon_core::db::tuner::ticks::ModelSettings,
    ) -> bool {
        self.verdict
            .as_ref()
            .is_some_and(|v| !fit_for_search(v) && fit_on_fact_stop(v, model))
    }

    /// Whether the row is fit but holds no tape — one the memory cap let go under a wider scope.
    /// Carried into a new scope it would stay tapeless: stage C reads only the rows it was not
    /// handed, so the narrower selection it now fits in would never get it back. A report reload
    /// is the same scope, where the cap would only drop it again; a scope reload re-reads it.
    pub(in crate::analytics::tuner) fn lost_tape(
        &self,
        admission: &super::tail::Admission,
    ) -> bool {
        self.fit_with(admission) && self.ticks.is_none()
    }

    /// Take everything a replay learned about this row from its answer: the tape's word, the
    /// verdict, the model inputs derived for the deal (the price step, the archived pre-spike
    /// ask and take, the placed hook depth, the core's own delta-modifier sum, where the entry
    /// order was placed, the
    /// core's step lag, what the fact proves about the stop, the entry the trade ran with, the
    /// tape's hole, the live deltas), the prints, the entry line and the held coverage.
    /// Every fold of a replay answer goes through here: the variants replay the STORED row
    /// (`prepared_deals`), so a take lifted to the archive's pre-spike ask in the verdict but
    /// read off the tape in the variants puts the two on different levels, and a row folded
    /// without its held coverage reads a trail of 0 and clips that row's variant tape at its close.
    pub(in crate::analytics::tuner) fn take_replay(&mut self, answer: DealRow) {
        self.tape = answer.tape;
        self.verdict = answer.verdict;
        self.deal.tick = answer.deal.tick;
        self.deal.pre_spike_ask = answer.deal.pre_spike_ask;
        self.deal.archived_take = answer.deal.archived_take;
        self.deal.hook_depth_pct = answer.deal.hook_depth_pct;
        self.deal.fact_modifier = answer.deal.fact_modifier;
        self.deal.entry_placed = answer.deal.entry_placed;
        self.deal.step_lag_ms = answer.deal.step_lag_ms;
        self.deal.ticker_phase = answer.deal.ticker_phase;
        self.deal.round_trip_ms = answer.deal.round_trip_ms;
        self.deal.stop_anchor = answer.deal.stop_anchor;
        self.deal.own_entry = answer.deal.own_entry;
        self.deal.gap = answer.deal.gap;
        self.deal.delta_track = answer.deal.delta_track;
        self.deal.quotes = answer.deal.quotes;
        self.deal.bars = answer.deal.bars;
        self.ticks = answer.ticks;
        self.entry_line = answer.entry_line;
        self.held = answer.held;
    }
}

/// Where a deal's prints live, as the replay worker keys them, plus what a fetch needs.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::analytics::tuner) struct RowAddress {
    pub(in crate::analytics::tuner) core_uid: u64,
    /// The directory venue, when known; cores also serve exchanges without public routes.
    pub(in crate::analytics::tuner) venue: Option<moon_core::venue::Venue>,
    pub(in crate::analytics::tuner) exchange_key: String,
    pub(in crate::analytics::tuner) market: String,
    /// BTC's market on the same exchange, as the catalog spells it — the BTC deltas are read off
    /// its bars; `None` when the catalog names none, and those deltas keep the snapshot.
    pub(in crate::analytics::tuner) btc_market: Option<String>,
    /// What a contract of the market's public route is worth, for prints held in contracts.
    pub(in crate::analytics::tuner) tick_value: TickValue,
}

/// One "now" cell of the parameter grid over the selected strategies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::analytics::tuner) enum NowValue {
    /// Every selected strategy holds this value (or leaves the field at default).
    Same(String),
    /// The selected strategies disagree; the grid prints "varies".
    Differs,
}

/// The loaded picture of the axis for one scope.
#[derive(Clone, Debug, Default)]
pub(in crate::analytics::tuner) struct TicksData {
    /// Whose scope this is. The backtest's holds no trade: its kinds, values and grid are the
    /// selected strategies' own (`tapes::load`).
    pub(in crate::analytics::tuner) axis: TicksAxis,
    /// All closed report-scope rows, before replay eligibility gates, for sample-bias context.
    pub(in crate::analytics::tuner) all: VarStats,
    /// Chronological by close, as `read_deals` orders them.
    pub(in crate::analytics::tuner) rows: super::snapshots::SnapshotRows<DealRow>,
    /// Deal key to chronological row position, built once per publication.
    pub(in crate::analytics::tuner) row_index: Arc<HashMap<DealKey, usize>>,
    /// The floor under which this publication discarded tapes outside the replayable sample.
    pub(in crate::analytics::tuner) retained_min_s: u32,
    /// The report's Depth, before prepare_deal replaces it with the depth implied by the take.
    /// Only MoonHook reports with a parsed depth contribute an entry.
    pub(in crate::analytics::tuner) report_hook_depths: Arc<HashMap<DealKey, f64>>,
    /// Scope rows without millisecond stamps — in the Fact column, not in the table.
    pub(in crate::analytics::tuner) without_ms: usize,
    /// Service rows with stamps the axis never takes (funding, liquidations, joined sells, no
    /// strategy, and a sale that moved more coins than the entry bought — a spot position
    /// topped up from the wallet balance) — in the Fact column, not in the table.
    pub(in crate::analytics::tuner) service: usize,
    /// Trades without an identity, with unsupported kinds or with manual or panic exits.
    /// They still contribute to the Fact column.
    pub(in crate::analytics::tuner) untunable: usize,
    /// One column: the rows fit for the search ([`DealRow::fit_with`]) whose tape is in memory — the
    /// sample the variants replay, and the baseline they are compared with. The whole scope is not shown: the axis
    /// works on the fit rows only (the developer's call, 2026-09-23).
    pub(in crate::analytics::tuner) kpi: Vec<VarStats>,
    /// `(hits, total)` of the entry group over the covered rows, not-judged included.
    pub(in crate::analytics::tuner) entry_share: (usize, usize),
    /// `(hits, total)` of the exit group over the covered rows, not-judged included.
    pub(in crate::analytics::tuner) exit_share: (usize, usize),
    /// The model's accuracy over every covered row — unjudged ones counted against it — for
    /// the line under the grid after a search (`accuracy.rs`).
    pub(in crate::analytics::tuner) accuracy: super::accuracy::Accuracy,
    /// Strategy kinds present among the rows, for the entry group's availability.
    pub(in crate::analytics::tuner) kinds: Vec<String>,
    /// The parameter grid's "now" column, by field key.
    pub(in crate::analytics::tuner) now: HashMap<String, NowValue>,
    /// Each strategy of the rows as it stands now, by `(strategy_id, core_uid)` — the base the
    /// variants and the search lay their values over on that strategy's deals
    /// ([`PreparedDeal::own`]). The grid folds these into one "now" cell; a replay must not,
    /// or a field the strategies disagree on runs every deal at its default.
    pub(in crate::analytics::tuner) own: OwnValues,
    /// The exit fields outside the model each strategy of the scope and of the selection switches
    /// on (`unmodelled.rs`), read with [`Self::own`] — what a search and a write warn about.
    pub(in crate::analytics::tuner) unmodelled: Arc<super::unmodelled::UnmodelledMap>,
    /// The parameter grid's rows by section (`sections::layout`), published with the rows so a
    /// layout never meets another scope's "now" values or kinds.
    pub(in crate::analytics::tuner) grid: Arc<[super::sections::GridSection]>,
    /// Each number knob's automatic search span over the live strategies and the selection
    /// (`params::range::field_span`), by key; a field nothing is known of is absent.
    pub(in crate::analytics::tuner) spans: Arc<HashMap<&'static str, FieldSpan>>,
    /// The number knobs the schema types as integers — their typed ranges are cut to whole
    /// numbers.
    pub(in crate::analytics::tuner) integers: Arc<HashSet<&'static str>>,
}

/// What [`TicksData::tape_budget`] counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::analytics::tuner) struct TapeBudget {
    pub(in crate::analytics::tuner) rows: usize,
    pub(in crate::analytics::tuner) fit: usize,
    /// Fit rows with their tape in memory — the sample.
    pub(in crate::analytics::tuner) replayable: usize,
    /// Fit rows whose tape the cap let go.
    pub(in crate::analytics::tuner) dropped: usize,
    pub(in crate::analytics::tuner) prints: usize,
    pub(in crate::analytics::tuner) bytes: usize,
}

/// Strategies' current values by `(strategy_id, core_uid)`, one shared map per strategy.
pub(in crate::analytics::tuner) type OwnValues = HashMap<(i64, u64), Arc<HashMap<String, String>>>;

impl TicksData {
    /// A replay can change the stored deal's hook depth. Restart it from the report, including
    /// when a new strategy snapshot no longer provides a usable HookSellLevel.
    pub(super) fn replay_input(&self, row: &DealRow) -> Deal {
        let mut deal = row.deal.clone();
        deal.hook_depth_pct = self.report_hook_depths.get(&deal.key()).copied();
        deal
    }

    /// Build the core-aware index for a newly published row set.
    pub(in crate::analytics::tuner) fn rebuild_row_index(&mut self) {
        self.row_index = Arc::new(
            self.rows
                .iter()
                .enumerate()
                .map(|(index, row)| (row.deal.key(), index))
                .collect(),
        );
    }

    /// Return the persistent index, lazily initializing synthetic or test publications.
    fn row_index(&mut self) -> &Arc<HashMap<DealKey, usize>> {
        if self.row_index.is_empty() && !self.rows.is_empty() {
            self.rebuild_row_index();
        }
        &self.row_index
    }

    /// Rows whose window the tape covers.
    pub(in crate::analytics::tuner) fn covered(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| r.tape == TapeStatus::Covered)
            .count()
    }

    /// Missing rows and reproduced short tails that REST or an archive can still extend.
    pub(in crate::analytics::tuner) fn fetchable(&self) -> impl Iterator<Item = &DealRow> {
        self.fetchable_at(
            moon_core::util::now_unix_ms_i64(),
            super::tail::effective_s(),
        )
    }

    /// Resolve one consistent clock and tail floor for the whole offered population.
    pub(in crate::analytics::tuner) fn fetchable_at(
        &self,
        now_ms: i64,
        min_tail_s: u32,
    ) -> impl Iterator<Item = &DealRow> {
        let admission = super::tail::Admission::at(min_tail_s, now_ms);
        self.rows
            .iter()
            .filter(move |r| r.fetchable_with(&admission))
    }

    /// The table's tuning readiness: its sample, covered and fetchable rows, on one clock —
    /// what the card's verdict and the strategy list's "Tuning" column both read.
    pub(in crate::analytics::tuner) fn readiness(
        &self,
        now_ms: i64,
        min_tail_s: u32,
    ) -> super::readiness::Readiness {
        super::readiness::Readiness::of_rows(&self.rows, now_ms, min_tail_s)
    }

    /// Rows fit for the search ([`DealRow::fit_with`]), tape in memory or not.
    pub(in crate::analytics::tuner) fn fit(&self) -> usize {
        let admission = super::tail::Admission::current();
        self.rows.iter().filter(|r| r.fit_with(&admission)).count()
    }

    /// Fit rows whose tape is in memory — what the variants and the search replay. A row the
    /// model does not reproduce is out whatever its tape: what the model answers for a variant
    /// of it is not an answer (`fit_for_search`).
    pub(in crate::analytics::tuner) fn replayable(&self) -> impl Iterator<Item = &DealRow> {
        let admission = super::tail::Admission::current();
        self.rows
            .iter()
            .filter(move |r| r.fit_with(&admission) && r.ticks.is_some())
    }

    /// The share gate per group: whether the model reproduces at least `gate` (a fraction) of
    /// the fact — below it the group's heading warns. `None` when nothing answered yet.
    pub(in crate::analytics::tuner) fn group_passes(
        &self,
        group: ParamGroup,
        gate: f64,
    ) -> Option<bool> {
        let (hits, n) = self.share_of(group);
        (n > 0).then(|| hits as f64 / n as f64 >= gate)
    }

    /// Whether the kinds of the scope have a model of the group: every kind has an exit, the
    /// entry only where [`Self::entry_modelled`].
    fn group_modelled(&self, group: ParamGroup) -> bool {
        match group {
            ParamGroup::Entry => self.entry_modelled(),
            ParamGroup::Exit => true,
        }
    }

    /// Whether a group may be searched: its kinds have a model of it, and at least one trade is
    /// fit for the search (the caller's cached `fit` count) — the search learns on those alone (`fit_for_search`,
    /// which needs the exit reproduced for an entry search too), so without one there is nothing
    /// to learn on. The share gate does not lock it ([`DEFAULT_GATE_PCT`], [`Self::under_gate`]).
    pub(in crate::analytics::tuner) fn group_searchable(
        &self,
        group: ParamGroup,
        fit: usize,
    ) -> bool {
        self.group_modelled(group) && fit > 0
    }

    /// `(hits, answered)` of a modelled group under the share gate — none reproduced included,
    /// the worst case — which the grid heading, the search's tooltips and the write dialogs warn
    /// of: the search learns on the reproduced trades alone. `None` for a group at or over the
    /// gate, or with no model.
    pub(in crate::analytics::tuner) fn under_gate(
        &self,
        group: ParamGroup,
        gate: f64,
    ) -> Option<(usize, usize)> {
        (self.group_modelled(group) && self.group_passes(group, gate) == Some(false))
            .then(|| self.share_of(group))
    }

    /// `(hits, total)` of one group over the covered rows, not-judged included.
    pub(in crate::analytics::tuner) fn share_of(&self, group: ParamGroup) -> (usize, usize) {
        match group {
            ParamGroup::Entry => self.entry_share,
            ParamGroup::Exit => self.exit_share,
        }
    }

    /// The one kind of the scope, when there is exactly one; the search needs one to know
    /// which fields exist.
    pub(in crate::analytics::tuner) fn single_kind(&self) -> Option<&str> {
        match self.kinds.as_slice() {
            [kind] => Some(kind.as_str()),
            _ => None,
        }
    }

    /// Whether every kind in the scope has an entry model — the Entry group's switch.
    pub(in crate::analytics::tuner) fn entry_modelled(&self) -> bool {
        !self.kinds.is_empty()
            && (self.axis == TicksAxis::Backtest
                || self
                    .kinds
                    .iter()
                    .all(|k| moon_core::db::tuner::ticks::entry_model_for(k)))
    }

    /// The kinds without an entry model, for the group's caption.
    pub(in crate::analytics::tuner) fn unmodelled_kinds(&self) -> Vec<&str> {
        self.kinds
            .iter()
            .map(String::as_str)
            .filter(|k| !moon_core::db::tuner::ticks::entry_model_for(k))
            .collect()
    }
}

/// One of the fetch job's words on a row ([`TicksState::edit_rows`]).
pub(in crate::analytics::tuner) enum RowEdit {
    /// A walk went out for missing tape or a short tail: the row reads "fetching".
    MarkFetching,
    /// The walk was stopped: restore any pad coverage the refill started with.
    UnmarkFetching,
    /// The replay and its original Hook depth, before the model prepared the row.
    Replay(Box<DealRow>, Option<f64>),
}

/// The search of the axis, as far as the row shows it.
pub(in crate::analytics::tuner) enum SuggState {
    Idle,
    /// A run in flight: its handle for the stop button and the progress caption, and the
    /// restart count it was LAUNCHED with — the box stays editable while it runs, and the
    /// caption must count against what is actually running.
    Running {
        handle: SearchHandle,
        total: usize,
        /// Restarts launched side by side, used to measure first-wave throughput.
        parallel: usize,
        /// Wall-clock start of the launched run, including its queue wait.
        started: Instant,
        /// Measured estimate for the scope launched by this run.
        estimate: Option<Duration>,
        /// Train and holdout counts of the launched sample, independent of the editable dropdown.
        sample: (usize, usize),
        /// Stop was pressed: the search is winding down to the best variant it found so far.
        stopping: bool,
        /// Points one restart is counted at before any finishes (`SearchSize::points` over the
        /// restarts); zero when the size is unknown ([`super::estimate::run_permille`]).
        planned: f64,
        /// The most of the run the bar has shown, in thousandths: a restart's cost learned from
        /// the first ones to finish may be higher than the count, and the bar does not step back
        /// for it.
        shown: std::cell::Cell<u16>,
    },
}

impl SuggState {
    /// What the running search has done, in thousandths, never less than the bar showed
    /// before ([`super::estimate::run_permille`]); `None` while idle.
    pub(in crate::analytics::tuner) fn run_permille(&self) -> Option<u16> {
        let SuggState::Running {
            handle,
            total,
            parallel,
            planned,
            shown,
            ..
        } = self
        else {
            return None;
        };
        let now = super::estimate::run_permille(
            handle.completed(),
            *total,
            *parallel,
            handle.scored(),
            handle.finished_scored(),
            *planned,
        )
        .max(shown.get());
        shown.set(now);
        Some(now)
    }
}

/// What stopped a running search and threw its answer away ([`TicksState::stop_search`]).
///
/// The card says it once the run is gone: a search of an hour that a reload ends otherwise
/// leaves an idle card behind, and the trader who comes back to it reads "everything reset"
/// with nothing to tell a scope change from a lost run (2026-11-20, v0.68.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::analytics::tuner) enum SearchStop {
    /// The deals the search ran over changed: the strategies, cores, period or filters, or a
    /// report setting the scope is read under (display zone, valuation mode, core names).
    Scope,
    /// The table was read again from scratch.
    Reload,
    /// The model settings every row is judged under changed.
    Model,
    /// The Analytics window closed; nobody is left to read the card.
    WindowClosed,
}

impl SearchStop {
    /// The reason as the axis log spells it.
    fn log_name(self) -> &'static str {
        match self {
            Self::Scope => "scope change",
            Self::Reload => "manual reload",
            Self::Model => "model settings",
            Self::WindowClosed => "window closed",
        }
    }

    /// Locale key of the card's line about the stop; `None` where no card is left to show it.
    pub(in crate::analytics::tuner) fn note_key(self) -> Option<&'static str> {
        match self {
            Self::Scope => Some("analytics.ticks.sum.cut_scope"),
            Self::Reload => Some("analytics.ticks.sum.cut_reload"),
            Self::Model => Some("analytics.ticks.sum.cut_model"),
            Self::WindowClosed => None,
        }
    }
}

impl Drop for TicksState {
    /// A search outlives nothing: closing the window while one runs would otherwise leave it
    /// on the shared pool to the end, its answer going nowhere.
    fn drop(&mut self) {
        self.stop_search(SearchStop::WindowClosed);
    }
}

/// State of one tuning page over tape: its parameters, its variant and its search, and on
/// "Entry/Exit" the trades they are held against.
pub(in crate::analytics) struct TicksState {
    /// Which page this is.
    pub(in crate::analytics::tuner) axis: TicksAxis,
    pub(in crate::analytics::tuner) data: LoadState<TicksData>,
    /// Formula structure used to project the slot draft; retained while that draft has slots.
    pub(in crate::analytics::tuner) formula_identity:
        Option<moon_core::db::tuner::ticks::params::FormulaIdentity>,
    /// The period `data`'s rows were read under, `(from, to)` in UTC seconds as the query holds
    /// them — set with the rows they describe, so a report names the rows' period and not one a
    /// pending reload will read.
    pub(in crate::analytics::tuner) loaded_period: Option<(i64, i64)>,
    /// The variant column's edits (В1): field key to value in strategy spelling. An empty map is
    /// an untouched column, drawn as the base. One column: the second one went on 2026-09-25,
    /// its place in the grid taken by the search ranges.
    pub(in crate::analytics::tuner) variant: HashMap<String, String>,
    /// The variant's KPI over the replayable rows, `None` until computed or while the variant is
    /// untouched.
    pub(in crate::analytics::tuner) var_stats: Option<VarStats>,
    /// How many replayable rows the variant KPI was computed over, for its caption.
    pub(in crate::analytics::tuner) var_n: usize,
    /// Deals the variant bought and left open inside the tape: out of its tally, their estimate
    /// beside its profit ([`super::variants`]).
    pub(in crate::analytics::tuner) var_open: usize,
    /// What the `var_open` deals would make closed at the last print of their tapes, in the
    /// tally's metric (`VariantScore::open_profit`).
    pub(in crate::analytics::tuner) var_open_profit: f64,
    /// Deals the variant never bought — its entry did not fill.
    pub(in crate::analytics::tuner) var_untraded: usize,
    /// The fact over the very deals the variant was scored over — the replayable rows less
    /// those the strategies as they stand leave open (`search::comparable`); `None` until a
    /// variant is scored, when the "Fact" column shows the summary's value.
    pub(in crate::analytics::tuner) set_fact: Option<VarStats>,
    /// Replayable rows the strategies as they stand leave open, out of every column.
    pub(in crate::analytics::tuner) base_open: usize,
    /// Replayable rows the strategies as stored come nearer than the trade's own corridor, out
    /// of every column under the corridor switch (`search::comparable`).
    pub(in crate::analytics::tuner) base_nearer: usize,
    /// The last cut of the sample (`search::comparable`), reused while its key holds: it
    /// depends on the deals, the defaults, the kind and the model, never on the variant.
    pub(in crate::analytics::tuner) cut_cache: Option<CutCache>,
    /// Generation of the variant KPI recompute; a stale completion is dropped.
    pub(in crate::analytics::tuner) var_seq: u64,
    /// The pending debounced recompute; dropping it cancels it.
    pub(in crate::analytics::tuner) var_task: Option<gpui::Task<()>>,
    /// The grid's and the row's input boxes, created lazily and kept across repaints.
    pub(in crate::analytics::tuner) inputs: HashMap<String, Entity<MoonInputState>>,
    /// The placeholder each range cell's box was last given, by its id in `inputs` — set again
    /// only when what the search takes there moved (`ranges.rs`).
    pub(in crate::analytics::tuner) placeholders: HashMap<String, String>,
    /// Unticked rows: held by the search at В1's value where В1 has one, else at the strategy's,
    /// bar what a switch it turns on needs. Persisted.
    pub(in crate::analytics::tuner) locked: HashSet<String>,
    /// The ticked rows, on an axis that does not tick every field by itself: a field in neither
    /// set has not been met and takes the axis' default ([`Self::settle_ticks`]). `None` where
    /// every field outside `locked` is ticked. Persisted.
    pub(in crate::analytics::tuner) ticked: Option<HashSet<String>>,
    /// The search ranges typed over the automatic ones, by field key; a field absent is fully
    /// automatic. Persisted.
    pub(in crate::analytics::tuner) ranges: BTreeMap<String, TickRange>,
    /// Steps per field the automatic ranges are cut into, as typed; empty = the default.
    /// Persisted.
    pub(in crate::analytics::tuner) steps: String,
    /// The field "Search" on one field varies — the one whose name was clicked last.
    pub(super) selected_field: Option<String>,
    /// The search settings, as typed; all but the minimum trades persist.
    pub(in crate::analytics::tuner) iters: String,
    pub(in crate::analytics::tuner) min_trades: String,
    pub(in crate::analytics::tuner) train_pct: usize,
    /// Base seed of the restarts; empty draws one per search.
    pub(in crate::analytics::tuner) seed: String,
    /// The seed the last completed search ran with, to pin it.
    pub(in crate::analytics::tuner) last_seed: Option<u64>,
    /// Passes of coordinate descent per restart; empty = the search's default.
    pub(in crate::analytics::tuner) passes: String,
    /// The group gate, per cent of reproduced trades; empty = [`DEFAULT_GATE_PCT`].
    pub(in crate::analytics::tuner) gate_pct: String,
    /// How much deeper than the fact's max drawdown an answer may fall, per cent; empty = the
    /// search's default ([`super::risk`]).
    pub(in crate::analytics::tuner) dd_worse_pct: String,
    /// How much lower than the fact's win rate an answer may be, per cent; empty = the default.
    pub(in crate::analytics::tuner) wr_worse_pct: String,
    /// Whether the search keeps every trade's entry corridor at least as far from the price as
    /// the trade's own (`SearchParams::keep_corridor`). On unless the user turned it off.
    pub(in crate::analytics::tuner) keep_corridor: bool,
    /// Whether a search of both groups screens the entry moves before an exit search under each
    /// (`SearchParams::screen_entry`). On unless the user turned it off.
    pub(in crate::analytics::tuner) screen_entry: bool,
    /// "Recount on request only" (`TicksAxisLayout::manual_refresh`), the checkbox beside
    /// "Enabled only": the strategy list's "Tuning" column is counted for the selected
    /// strategies alone, once on selection, and not at all with none selected (`ready.rs`);
    /// while the rows in force are the current scope's, a report move or a tape filing marks the
    /// card behind (`report_behind`, `tape_behind`) instead of reloading it, and the column is
    /// not recounted for them. Off unless the user turned it on.
    pub(in crate::analytics::tuner) manual_refresh: bool,
    /// The report moved since the rows in force were read, and `manual_refresh` held them.
    pub(in crate::analytics::tuner) report_behind: bool,
    /// The station filed tape or changed its refusals since the rows in force were judged, and
    /// `manual_refresh` held them; the generations stay unread until a catch-up reads them.
    pub(in crate::analytics::tuner) tape_behind: bool,
    /// A search asked for while the card was behind: started once the catch-up load has judged
    /// the current scope's rows, so it never runs on rows short of the newest trades. Holds the
    /// search's `only` field.
    pub(in crate::analytics::tuner) pending_search: Option<Option<&'static str>>,
    /// Whether the search settings popover is open.
    pub(in crate::analytics::tuner) sugg_cfg_open: bool,
    /// Whether the model settings popover is open.
    pub(in crate::analytics::tuner) model_cfg_open: bool,
    pub(in crate::analytics::tuner) sugg: SuggState,
    pub(in crate::analytics::tuner) sugg_seq: u64,
    /// What the last completed search found, for the holdout caption.
    pub(in crate::analytics::tuner) last_result: Option<SearchResult>,
    /// What `last_result` rests on, where the axis' search checks it; read only through
    /// [`Self::current_checks`].
    last_checks: Option<moon_core::db::tuner::ticks::batch_search::Checks>,
    /// How many of the tapes the store let go while that search ran; none on "Entry/Exit".
    pub(super) last_lost: usize,
    /// What `last_result` was found on, where candles that come to it later make it old.
    last_sample: Option<super::tapes::Sample>,
    /// Wall-clock duration of the last successful search; retired with its result.
    pub(in crate::analytics::tuner) last_search_elapsed: Option<Duration>,
    /// The variant's changes as the last search landed them: its verdict speaks for that
    /// point alone ([`TicksState::current_result`]).
    pub(in crate::analytics::tuner) result_variant: Vec<(String, String)>,
    /// Search information for the status line, including ranges replaced by automatic ones.
    pub(in crate::analytics::tuner) sugg_note: Option<String>,
    /// Fatal refusal or miss, separate from informational range warnings.
    pub(in crate::analytics::tuner) sugg_refusal: Option<String>,
    /// Whether the summary's search diagnostics are expanded.
    pub(in crate::analytics::tuner) details_open: bool,
    /// Captured inline consent, retired when the point or search scope changes.
    pub(in crate::analytics::tuner) write_confirm: Option<super::summary::WriteConfirm>,
    /// `TicksData::kpi` under the shape the shared matrix reads; applied together with `data`.
    pub(in crate::analytics::tuner) kpi: LoadState<Vec<VarStats>>,
    /// Generation of the load in flight; an older completion is dropped.
    pub(in crate::analytics::tuner) seq: u64,
    /// The loaded picture no longer matches the scope or the report generation.
    pub(in crate::analytics::tuner) dirty: bool,
    /// `(column key, descending)` of the deal table.
    pub(in crate::analytics::tuner) sort: Option<(String, bool)>,
    /// The table shows only the rows fit for the search ([`DealRow::fit_with`]) — the sample the
    /// variants and the search actually run on: tape covering the window, and the model
    /// reproducing the trade, with its tape still retained. Off by default: the rows without their tape are the ones the
    /// fetch button exists for, and a filter that hides them hides the work to be done.
    ///
    /// The model's verdict became part of the sample on the developer's call (2026-09-23): a
    /// trade the model cannot reproduce on its own settings — a book it has no copy of, a rule
    /// it does not have, an input the record did not keep — answers nothing true for a variant.
    /// The worry that held this back before — a sample narrowed to what the model already fits
    /// is fitted on itself — is why the cut is the verdict on the trade's OWN settings, taken
    /// once per load, never the variant's.
    pub(in crate::analytics::tuner) only_fit: bool,
    /// Optional footer filter, combined with the sample-only switch.
    pub(in crate::analytics::tuner) chip: Option<super::why::DealChip>,
    /// Population counts independent of the currently displayed filter.
    pub(in crate::analytics::tuner) chip_counts: Option<super::rows::ChipCounts>,
    /// Primary reason classification shared by row filtering, ordering and footer counts.
    pub(in crate::analytics::tuner) classified: Option<super::rows::Classified>,
    /// The sorted row order, cached against `rows_rev` and the sort.
    pub(in crate::analytics::tuner) order: Option<super::rows::OrderCache>,
    /// Bumped whenever `data` changes, so the cached order is rebuilt.
    pub(in crate::analytics::tuner) rows_rev: u64,
    /// Shared render figures, invalidated by population, admission and source changes.
    pub(in crate::analytics::tuner) population:
        std::cell::RefCell<Option<super::rows::PopulationCache>>,
    /// Localized delta caption and tooltip for the current row publication.
    pub(super) delta_summary: Option<super::delta_summary::Cache>,
    /// The task listening to the process-wide fetch job (`fetch::job`) for this view; `None`
    /// until a batch is started or found running. Dropped with the view, which ends it.
    pub(in crate::analytics::tuner) fetch_task: Option<gpui::Task<()>>,
    /// Last station filing this view re-read, even when no venue job was queued.
    pub(in crate::analytics::tuner) station_generation: u64,
    /// Keep save warnings conservative until a replay has checked the latest station filing.
    station_recheck_pending: bool,
    /// Refusal changes can admit rows whose retained tape must be loaded again.
    pub(in crate::analytics::tuner) station_refusal_revision: u64,
    /// A station-tape wake arrived while a search was running and waits for its landing
    /// (`AnalyticsView::station_tape_woke`); a search that is stopped drops it (`stop_search`).
    pub(in crate::analytics::tuner) station_wake_pending: bool,
    /// Fetch events may land after leaving Entry/Exit. Rescore them on the next visit.
    pub(super) variant_refresh_pending: bool,
    /// A strategy write asked the table to be read again while a search was running, and the
    /// read waits for the search to land ([`TicksState::defer_reread`]). A full reload of the
    /// table reads the written values and consumes it; a report reload does not (`load.rs`).
    pub(in crate::analytics::tuner) reread_pending: bool,
    /// What stopped the last search that never landed; said on the card until the next start.
    pub(in crate::analytics::tuner) stopped_by: Option<SearchStop>,
    /// Whether that task is still in its loop — it ends with the batch, and the next batch
    /// attaches a fresh one.
    pub(in crate::analytics::tuner) fetch_listening: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Generation of the tape stage in flight; an older stage's answer is dropped (`load.rs`).
    pub(in crate::analytics::tuner) tape_seq: u64,
    /// The model settings every judged row of the table was judged under, when one set is known
    /// — what lets a reload carry a row's verdict instead of replaying it (`load.rs`, stage B).
    /// `None` until a tape stage has judged the table, and from a change of the settings until
    /// the stage that re-judges it has folded.
    pub(in crate::analytics::tuner) judged_under:
        Option<moon_core::db::tuner::ticks::ModelSettings>,
    /// The tape store's revision (`trade_cache::filed_since`) read when the published rows were
    /// carried. A later reload revisits recoverable misses and station-extended tails
    /// (`refiled.rs`). Read before the tape stage asks the store, so a write landing in
    /// between only costs one more ask, never a missed one. Moved with the rows of each stage B
    /// that publishes, never before.
    pub(in crate::analytics::tuner) tape_rev: u64,
    /// Whether the tape stage of a load is still reading the rows' tape off the worker: until
    /// it folds, every addressed row reads "missing" without meaning it.
    pub(in crate::analytics::tuner) tape_reading: bool,
    /// The selection scope's revision: moved by every scope change ([`Self::invalidate`]) and
    /// by nothing else — a report that moved, a clock axis that moved or a model setting is the
    /// same scope. Save and Make a copy are judged against it ([`Self::write_scope_settled`]).
    scope_rev: u64,
    /// The scope revision the rows in `data` were published under; `None` before any publish.
    /// A failure that keeps the stale rows keeps their mark too.
    rows_scope: Option<u64>,
    /// The scope revision of the rows the last finished tape stage judged. A stage that
    /// re-judges rows left over from a previous scope carries that scope's mark, not the
    /// current one.
    judged_scope: Option<u64>,
    /// The summary card's last verdict and its sentence outside a tape read, with the scope
    /// label they were for: shown again while the next read runs, so the card does not lose its
    /// rows and jump on every reload (`summary.rs`). A running search is never kept here, and a
    /// scope change forgets it (`invalidate`).
    pub(super) shown_verdict: std::cell::RefCell<Option<(String, super::summary::Verdict, String)>>,
    /// The Fact-versus-variant matrix last drawn settled, with the scope label it was for:
    /// drawn again while a load reads, so the card keeps its rows instead of folding to a
    /// "Loading…" line and back (`mod.rs`, `ticks_kpi`). A scope change forgets it.
    pub(super) shown_kpi: std::cell::RefCell<Option<(String, Arc<Vec<VarStats>>)>>,
    /// The entry requirement (`entry_tape.rs`) moved since the last tape stage folded: rows a
    /// load in flight chose to carry were judged under the other one, so the next stage reads
    /// every row and may shrink their coverage (`load.rs`, `start_tape_stage`). Cleared by a
    /// stage's fold, never by its start, so a superseded stage hands it on.
    pub(in crate::analytics::tuner) entry_tape_moved: bool,
    /// The trade pane under the table (`trade_pane.rs`); of it "Backtest" uses only whether it is
    /// open.
    pub(in crate::analytics::tuner) trade: super::trade_pane::TradePane,
    /// "Backtest" alone: the tapes and what the strategies make on them (`tapes`).
    pub(in crate::analytics::tuner) tapes: super::tapes::state::TapesState,
    /// The variant's result per core and deal, as `(money in the sample's unit, per cent)`
    /// — what the column counted for that deal (`variant_tally_by_deal`). A deal absent is one
    /// the variant makes no trade of, or one outside the replayed sample. Scored with the
    /// column, cleared with it.
    pub(in crate::analytics::tuner) plan: DealPlan,
    /// `sections::schema_signature` of the store when the latest load chose the keys of its
    /// "now" values — set when the load is ASKED, so a load already running under a new schema
    /// is not asked for again (`grid.rs`).
    pub(in crate::analytics::tuner) keys_sig: Option<u64>,
    /// The schema signature a reload was last asked for because the latest load chose its keys
    /// under another; one ask per signature, so a failed reload is not retried every frame.
    pub(in crate::analytics::tuner) schema_reload: Option<u64>,
    /// The grid's sections the user opened; every section starts folded (`grid.rs`).
    pub(in crate::analytics::tuner) open_sections: HashSet<ParamSection>,
    /// The rows the last tape stage left "missing" after a held read that read every stretch
    /// it needed, by deal key, with the inputs to each verdict. A reload carries such a
    /// row while all of it still holds instead of asking the store again (`load.rs`, stage B).
    pub(in crate::analytics::tuner) settled: Arc<HashMap<DealKey, SettledMiss>>,
    /// What the published rows were loaded from, once their tape stage has judged them: a
    /// report-driven reload under an equal key keeps them as they are (`signature.rs`).
    pub(in crate::analytics::tuner) reload_key: Option<super::signature::ReloadKey>,
    /// The instant the clock alone may move a row settled under `reload_key`
    /// (`signature::settled_until`); the key no longer stands for the rows from then on.
    pub(in crate::analytics::tuner) reload_until_ms: i64,
    /// The last replay and tape lines logged; a pass that would print the same says nothing.
    pub(in crate::analytics::tuner) logged: (Option<String>, Option<String>),
}

/// A "missing" verdict made off a held read that read every stretch it needed — not merely
/// answered — and what it was made under. Stage B carries the row while all of it holds.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::analytics::tuner) struct SettledMiss {
    /// The held coverage the verdict read, as the row keeps it.
    pub(in crate::analytics::tuner) held: Option<(i64, i64)>,
    /// Whether the short tail was admitted (`load::short_allowed`) when the verdict was made.
    pub(in crate::analytics::tuner) short_allowed: bool,
    pub(in crate::analytics::tuner) model: moon_core::db::tuner::ticks::ModelSettings,
    pub(in crate::analytics::tuner) sample: super::signature::SamplePolicy,
    /// The station refusals' revision (`fetch::station::refusal_revision`).
    pub(in crate::analytics::tuner) refusal_revision: u64,
    /// The exchange key, market and venue the read asked.
    pub(in crate::analytics::tuner) market: (String, String, Option<moon_core::venue::Venue>),
}

impl TicksState {
    /// Keep a slot draft bound to its original comparison structure across current-value reloads.
    pub(in crate::analytics::tuner) fn capture_formula_identity(
        &mut self,
        identity: Option<moon_core::db::tuner::ticks::params::FormulaIdentity>,
    ) {
        if !self
            .variant
            .keys()
            .any(|key| moon_core::db::tuner::ticks::params::formula_slot(key).is_some())
        {
            self.formula_identity = identity;
        }
    }

    /// Record the key the published rows were settled under, with the instant the clock alone
    /// may move one of them.
    pub(in crate::analytics::tuner) fn settle_key(
        &mut self,
        key: Option<super::signature::ReloadKey>,
        now_ms: i64,
    ) {
        self.reload_until_ms = match (&key, self.data.data()) {
            (Some(key), Some(data)) => {
                super::signature::settled_until(&data.rows, key.sample.min_tail_s, now_ms)
            }
            _ => i64::MAX,
        };
        self.reload_key = key;
    }
}

#[cfg(test)]
impl Default for TicksState {
    /// The "Entry/Exit" axis as it opens.
    fn default() -> Self {
        Self::new(TicksAxis::Model)
    }
}

impl super::axis::PerAxis<TicksState> {
    /// The scope changed: both pages are of the previous one ([`TicksState::invalidate`]).
    pub(in crate::analytics) fn invalidate(&mut self) {
        for state in self.iter_mut() {
            state.invalidate();
        }
    }

    /// The report axis moved ([`TicksState::invalidate_for_axis`]). The tapes stay where they are;
    /// the trades on them may have moved, which is news like any other of the report's.
    pub(in crate::analytics) fn invalidate_for_axis(&mut self) {
        self[TicksAxis::Model].invalidate_for_axis();
        self[TicksAxis::Backtest].report_behind = true;
    }

    /// The report moved ([`TicksState::mark_report_stale`]). The tapes on screen are read again on
    /// request only (`tapes::load`).
    pub(in crate::analytics) fn mark_report_stale(&mut self) {
        self[TicksAxis::Model].mark_report_stale();
        self[TicksAxis::Backtest].report_behind = true;
    }
}

impl TicksState {
    /// Start with an idle search and no scored variant.
    pub(in crate::analytics) fn new(axis: TicksAxis) -> Self {
        Self {
            axis,
            data: LoadState::default(),
            formula_identity: None,
            loaded_period: None,
            variant: HashMap::new(),
            var_stats: None,
            var_n: 0,
            var_open: 0,
            var_open_profit: 0.0,
            var_untraded: 0,
            set_fact: None,
            base_open: 0,
            base_nearer: 0,
            cut_cache: None,
            var_seq: 0,
            var_task: None,
            inputs: HashMap::new(),
            placeholders: HashMap::new(),
            locked: HashSet::new(),
            ticked: (axis == TicksAxis::Backtest).then(HashSet::new),
            ranges: BTreeMap::new(),
            steps: String::new(),
            selected_field: None,
            iters: String::new(),
            min_trades: String::new(),
            train_pct: TICKS_DEFAULT_TRAIN,
            seed: String::new(),
            last_seed: None,
            passes: String::new(),
            gate_pct: String::new(),
            dd_worse_pct: String::new(),
            wr_worse_pct: String::new(),
            keep_corridor: true,
            screen_entry: true,
            manual_refresh: false,
            report_behind: false,
            tape_behind: false,
            pending_search: None,
            sugg_cfg_open: false,
            model_cfg_open: false,
            sugg: SuggState::Idle,
            sugg_seq: 0,
            last_result: None,
            last_checks: None,
            last_lost: 0,
            last_sample: None,
            last_search_elapsed: None,
            result_variant: Vec::new(),
            sugg_note: None,
            sugg_refusal: None,
            details_open: false,
            write_confirm: None,
            kpi: LoadState::default(),
            seq: 0,
            dirty: true,
            sort: Some((super::columns::COL_TIME.to_string(), true)),
            only_fit: false,
            chip: None,
            chip_counts: None,
            classified: None,
            order: None,
            rows_rev: 0,
            population: Default::default(),
            delta_summary: None,
            fetch_task: None,
            station_generation: 0,
            station_recheck_pending: false,
            station_refusal_revision: 0,
            station_wake_pending: false,
            variant_refresh_pending: false,
            reread_pending: false,
            stopped_by: None,
            fetch_listening: Default::default(),
            tape_reading: false,
            scope_rev: 0,
            rows_scope: None,
            judged_scope: None,
            shown_verdict: Default::default(),
            shown_kpi: Default::default(),
            entry_tape_moved: false,
            judged_under: None,
            tape_rev: 0,
            tape_seq: 0,
            trade: super::trade_pane::TradePane::new(axis),
            tapes: Default::default(),
            plan: HashMap::new(),
            keys_sig: None,
            schema_reload: None,
            open_sections: HashSet::new(),
            settled: Arc::new(HashMap::new()),
            reload_key: None,
            reload_until_ms: i64::MAX,
            logged: (None, None),
        }
    }
}

/// The plan column and its sort read the same result for each core's own deal.
pub(in crate::analytics::tuner) type DealPlan = HashMap<DealKey, (f64, f64)>;

/// What the comparable cut is keyed on: the rows' revision, each deal with its held trail, the
/// kind, the model and the defaults — every input of `search::comparable` but the tapes, which
/// the revision covers.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::analytics::tuner) struct CutKey {
    pub(in crate::analytics::tuner) rows_rev: u64,
    pub(in crate::analytics::tuner) deals: Vec<(DealKey, i64)>,
    pub(in crate::analytics::tuner) kind: String,
    pub(in crate::analytics::tuner) model: moon_core::db::tuner::ticks::ModelSettings,
    pub(in crate::analytics::tuner) defaults: Vec<(String, f64)>,
    /// The corridor switch: under it the cut also drops the deals the strategies come nearer
    /// than (`search::comparable`).
    pub(in crate::analytics::tuner) keep_corridor: bool,
}

/// One cut of the sample: the deals kept, how many the base leaves open, and the fact over the
/// kept ones.
#[derive(Clone, Debug)]
pub(in crate::analytics::tuner) struct CutCache {
    pub(in crate::analytics::tuner) key: CutKey,
    pub(in crate::analytics::tuner) kept: Arc<HashSet<DealKey>>,
    pub(in crate::analytics::tuner) base_open: usize,
    /// How many the strategies as stored come nearer than (`search::comparable`).
    pub(in crate::analytics::tuner) base_nearer: usize,
    pub(in crate::analytics::tuner) fact: VarStats,
}

/// A variant's changes over the base as `(key, value)` pairs, sorted, blanks left out — what Save
/// writes and what the KPI is computed for ([`TicksState::variant_changes`]).
pub(in crate::analytics::tuner) fn changes_of(
    variant: &HashMap<String, String>,
) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = variant
        .iter()
        .filter(|(_, v)| !v.trim().is_empty())
        .map(|(k, v)| (k.clone(), v.trim().to_string()))
        .collect();
    out.sort();
    out
}

impl TicksState {
    /// The group gate as a fraction: the typed per cent, else [`DEFAULT_GATE_PCT`], within 0–100.
    pub(in crate::analytics::tuner) fn gate(&self) -> f64 {
        let pct = self
            .gate_pct
            .trim()
            .parse::<u32>()
            .unwrap_or(DEFAULT_GATE_PCT)
            .min(100);
        f64::from(pct) / 100.0
    }

    /// Take the persisted settings of the axis ([`TicksAxis::layout_slot`]).
    pub(in crate::analytics) fn restore(&mut self, saved: &moon_core::config::TicksAxisLayout) {
        self.iters = saved.iters.map(|n| n.to_string()).unwrap_or_default();
        // A layout written before the 70 % default holds the old 100 % for everyone: it is
        // not the user's choice, and the out-of-sample check reaches them once.
        self.train_pct = saved
            .train
            .filter(|_| saved.train_v2)
            .map(|n| n as usize)
            .filter(|n| super::super::filter::state::TRAIN_OPTIONS.contains(n))
            .unwrap_or(TICKS_DEFAULT_TRAIN);
        self.seed = saved.seed.clone().unwrap_or_default();
        self.passes = saved.passes.map(|n| n.to_string()).unwrap_or_default();
        self.gate_pct = saved.gate_pct.map(|n| n.to_string()).unwrap_or_default();
        self.dd_worse_pct = saved
            .dd_worse_pct
            .map(|n| n.to_string())
            .unwrap_or_default();
        self.wr_worse_pct = saved
            .wr_worse_pct
            .map(|n| n.to_string())
            .unwrap_or_default();
        self.locked = saved.locked.iter().cloned().collect();
        if let Some(ticked) = &saved.ticked {
            self.ticked = Some(ticked.iter().cloned().collect());
        }
        self.selected_field.clone_from(&saved.selected_field);
        self.trade.open = saved.trade_open;
        self.keep_corridor = !saved.allow_closer_corridor;
        self.screen_entry = !saved.exit_under_every_entry;
        self.manual_refresh = saved.manual_refresh;
        self.tapes.restore_exchanges(saved.exchanges.as_ref());
        self.tapes.restore_listings(&saved.listings);
        self.steps = saved
            .steps_per_param
            .map(|n| n.to_string())
            .unwrap_or_default();
        self.ranges = saved.ranges.clone();
    }

    /// Keep a user's choice across scopes, but only offer a field present and usable now.
    pub(super) fn active_field(&self) -> Option<&'static str> {
        let key = self.selected_field.as_deref()?;
        let data = self.data.data()?;
        data.grid
            .iter()
            .flat_map(super::sections::GridSection::knobs)
            .find(|knob| {
                knob.key == key && super::grid::knob_ticks(self.axis, knob, data.entry_modelled())
            })
            .map(|knob| knob.key)
    }

    /// Every parameter the axis can search: the model's own table, or on "Backtest" the knobs of
    /// the grid the live schema laid out.
    pub(super) fn params(&self) -> Vec<&'static TickParam> {
        match self.axis {
            TicksAxis::Model => TICK_PARAMS.iter().collect(),
            TicksAxis::Backtest => self
                .data
                .data()
                .map(|data| {
                    data.grid
                        .iter()
                        .flat_map(super::sections::GridSection::knobs)
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    /// Only change the requested rows. Hidden fields keep their saved checkbox state.
    pub(super) fn set_checked(&mut self, fields: &[&str], on: bool) {
        for &key in fields {
            if on {
                self.locked.remove(key);
            } else {
                self.locked.insert(key.to_owned());
            }
            if let Some(ticked) = &mut self.ticked {
                if on {
                    ticked.insert(key.to_owned());
                } else {
                    ticked.remove(key);
                }
            }
        }
    }

    /// Give every field of the grid the user has not met yet its axis' own tick
    /// ([`TicksAxis::ticked_by_default`]): the fields come with the schema of the scope's kind, so
    /// there is no list to start from.
    fn settle_ticks(&mut self) {
        let (Some(ticked), Some(data)) = (&mut self.ticked, self.data.data()) else {
            return;
        };
        for field in data
            .grid
            .iter()
            .flat_map(super::sections::GridSection::knobs)
        {
            if self.locked.contains(field.key) || ticked.contains(field.key) {
                continue;
            }
            let side = if self.axis.ticked_by_default(field) {
                &mut *ticked
            } else {
                &mut self.locked
            };
            side.insert(field.key.to_owned());
        }
    }

    /// Which kinds these ticks and В1 owe their entry order's life, as `entry_tape.rs` bits.
    pub(in crate::analytics::tuner) fn entry_tape_wanted(&self) -> u8 {
        let variant = self.variant_changes();
        super::entry_tape::wanted(&self.locked, variant.iter().map(|(key, _)| key.as_str()))
    }

    /// Put in force which kinds owe their entry order's life, as these ticks say
    /// (`entry_tape.rs`), without judging anything again — for a window whose rows are not
    /// loaded yet, so the strategy list's first readiness pass counts under them.
    pub(in crate::analytics) fn adopt_entry_tape(&self) {
        super::entry_tape::replace(self.entry_tape_wanted());
    }

    /// Steps per field the automatic ranges are cut into, out of the typed box.
    pub(in crate::analytics::tuner) fn steps_per_param(&self) -> u32 {
        moon_core::db::tuner::ticks::params::range::steps_of(self.steps.trim().parse::<u32>().ok())
    }

    /// The axis' settings as the layout persists them, the model's from their process-wide
    /// store. The model's and the shortest tail belong to "Entry/Exit" alone.
    pub(in crate::analytics::tuner) fn saved(&self) -> moon_core::config::TicksAxisLayout {
        let number = |text: &str| text.trim().parse::<u32>().ok();
        let mut locked: Vec<String> = self.locked.iter().cloned().collect();
        locked.sort();
        let ticked = self.ticked.as_ref().map(|ticked| {
            let mut ticked: Vec<String> = ticked.iter().cloned().collect();
            ticked.sort();
            ticked
        });
        moon_core::config::TicksAxisLayout {
            iters: number(&self.iters),
            train: Some(self.train_pct as u32),
            train_v2: true,
            seed: Some(self.seed.trim().to_string()).filter(|s| s.parse::<u64>().is_ok()),
            passes: number(&self.passes),
            gate_pct: number(&self.gate_pct),
            dd_worse_pct: super::risk::typed_pct(&self.dd_worse_pct),
            wr_worse_pct: super::risk::typed_pct(&self.wr_worse_pct),
            locked,
            ticked,
            selected_field: self.selected_field.clone(),
            model: self.axis.settings(),
            trade_open: self.trade.open,
            allow_closer_corridor: !self.keep_corridor,
            exit_under_every_entry: !self.screen_entry,
            min_tail_s: (self.axis == TicksAxis::Model).then(super::tail::current_s),
            steps_per_param: number(&self.steps),
            ranges: self.ranges.clone(),
            manual_refresh: self.manual_refresh,
            exchanges: self.tapes.saved_exchanges(),
            listings: self.tapes.saved_listings(),
        }
    }

    /// Report-derived numbers are stale; the next entry into the mode reloads them — unless
    /// "recount on request only" holds the rows in force, which then only say they are behind.
    pub(in crate::analytics) fn mark_report_stale(&mut self) {
        if self.holds_on_request() {
            self.report_behind = true;
        } else {
            self.dirty = true;
        }
    }

    /// Whether "recount on request only" holds the rows in force against report moves and tape
    /// filings: the switch is on and the rows on screen are the current scope's. A scope change
    /// (a selection, a period, a filter) is never held — those rows describe nothing any more.
    pub(in crate::analytics::tuner) fn holds_on_request(&self) -> bool {
        self.manual_refresh && self.data.data().is_some() && self.rows_scope == Some(self.scope_rev)
    }

    /// Whether the held rows are behind the report or the tape store.
    pub(in crate::analytics::tuner) fn behind(&self) -> bool {
        self.report_behind || self.tape_behind
    }

    /// Settle a finished load against the report it read: a newer commit keeps the card owing a
    /// catch-up — a reload when it is live, a "behind" mark when the switch holds it. A failed
    /// read always owes one: it is a retry, not a report move.
    ///
    /// Args:
    ///     stale: Whether the report moved while the load read (`refresh::report_result_is_stale`).
    ///     failed: Whether the load failed.
    pub(in crate::analytics::tuner) fn settle_reload(&mut self, stale: bool, failed: bool) {
        self.report_behind = false;
        if stale && !failed && self.holds_on_request() {
            self.report_behind = true;
            self.dirty = false;
        } else {
            self.dirty = stale || failed;
        }
    }

    /// The card search may start only while no search already owns the lane.
    ///
    /// Returns:
    ///     `false` while a suggestion run is in flight.
    pub(super) fn search_available(&self) -> bool {
        !matches!(self.sugg, SuggState::Running { .. })
    }

    /// The scope changed: every row belongs to the previous scope. The fetch batch is the
    /// process's, not the scope's, and runs on; its answers land on rows by id where present.
    pub(in crate::analytics) fn invalidate(&mut self) {
        // The rows on screen now belong to the previous scope: no write until the new scope's
        // rows are published and judged (`write_scope_settled`).
        self.scope_rev = self.scope_rev.wrapping_add(1);
        self.trade.clear_selection();
        self.tapes.invalidate();
        self.write_confirm = None;
        // What the previous scope was behind on, and a search asked for over it, go with it. The
        // tapes are read by the period and not by the strategies: only their own read catches up.
        if self.axis == TicksAxis::Model {
            self.report_behind = false;
        }
        self.tape_behind = false;
        self.pending_search = None;
        // The new scope's load reads the strategies' values as they stand, whichever path it
        // comes by; a write re-read held for the previous scope's search is owed no more.
        self.reread_pending = false;
        self.retire_rows();
        // A running search and its last answer describe the previous scope's deals. A note
        // about an earlier cut goes with them; only a search this change cuts is said.
        self.stopped_by = None;
        self.stop_search(SearchStop::Scope);
        // Nor does the last search's holdout: В1's caption would print it beside a column
        // rescored over deals it never saw.
        self.last_result = None;
        // Nor may the card's verdict stand in for the next scope's while its tape is read.
        self.shown_verdict.replace(None);
        self.shown_kpi.replace(None);
        self.last_search_elapsed = None;
        // A note about the previous scope's search says nothing about this one.
        self.sugg_note = None;
        self.sugg_refusal = None;
    }

    /// The report axis moved — a core's clock offset measured, or measured again: the rows are
    /// read again on the new axis, but the scope is the same strategies over the same period,
    /// and a running search goes on. It runs on its own copy of the deals and lands in В1, whose
    /// columns are then rescored over the reloaded rows — as across a report that moved
    /// (`load.rs`). Stopped here, no search outlived the minutes after a start, while the cores
    /// adopt their offsets one by one (2026-09-24: the axis moved every ~30 s).
    pub(in crate::analytics) fn invalidate_for_axis(&mut self) {
        self.retire_rows();
    }

    /// Retire the rows and everything scored over them; the variant EDITS are the user's and
    /// stay, to be rescored over the new rows.
    fn retire_rows(&mut self) {
        self.dirty = true;
        self.seq = self.seq.wrapping_add(1);
        self.rows_rev = self.rows_rev.wrapping_add(1);
        self.order = None;
        self.var_seq = self.var_seq.wrapping_add(1);
        self.var_task = None;
        self.cut_cache = None;
        self.clear_var_score();
        self.plan.clear();
        if let Some(data) = self.data.data_mut() {
            for index in 0..data.rows.len() {
                if data.rows[index].tape == TapeStatus::Fetching {
                    data.rows[index].unmark_fetching();
                }
            }
        }
    }

    /// Whether entering the mode requires a load — mirrors `CoinsState::needs_reload`.
    pub(in crate::analytics) fn needs_reload(&self) -> bool {
        self.data.data().is_none() || self.dirty
    }

    /// Hold a strategy write's re-read of the table back while a search runs.
    ///
    /// The write's own re-read, and the one its confirmation watch asks for up to
    /// `STRATEGY_EDIT_WATCH_TIMEOUT` later, are full reloads, and a full reload stops the
    /// search: saving a variant and starting the next search lost that search without a word
    /// as soon as the core confirmed the save. The written values change no deal the search
    /// copied, so the read waits for its landing instead (`variants.rs`).
    ///
    /// Returns:
    ///     `true` when a search is running and the read was deferred; `false` when the caller
    ///     reads now.
    pub(in crate::analytics::tuner) fn defer_reread(&mut self) -> bool {
        if !matches!(self.sugg, SuggState::Running { .. }) {
            return false;
        }
        self.reread_pending = true;
        true
    }

    /// Ask a running search to stop and forget it; its completion is dropped by the
    /// generation. A run actually cut short is remembered with its reason, for the card.
    pub(in crate::analytics::tuner) fn stop_search(&mut self, reason: SearchStop) {
        if let SuggState::Running { handle, total, .. } = &self.sugg {
            log::info!(
                target: moon_core::diagnostics::TICKS_AXIS_TARGET,
                "[x] ticks search: stopped by {} at {}/{total} restart(s)",
                reason.log_name(),
                handle.completed()
            );
            handle.cancel();
            self.stopped_by = Some(reason);
        }
        self.sugg = SuggState::Idle;
        self.sugg_seq = self.sugg_seq.wrapping_add(1);
        // A stopped search never lands, so it cannot run a wake held for its end, and the flag
        // must not outlive it into another search. The wake is dropped, not replayed: a row it
        // was for is asked about by the next pass over the missing rows — the reload that
        // stopped the search usually ends in one — and no later than the table's next load.
        self.station_wake_pending = false;
    }

    /// Ask a running search to stop and KEEP what it found so far: its completion still lands,
    /// as a finished run's would, so the generation is left alone.
    pub(in crate::analytics::tuner) fn finish_search(&mut self) {
        if let SuggState::Running {
            handle,
            total,
            stopping,
            ..
        } = &mut self.sugg
        {
            if *stopping {
                return;
            }
            log::info!(
                target: moon_core::diagnostics::TICKS_AXIS_TARGET,
                "[x] ticks search: stopped by Stop at {}/{total} restart(s), keeping the best so far",
                handle.completed()
            );
            handle.finish();
            *stopping = true;
        }
    }

    /// Publish a launched search while retiring consent and refusal for the previous point.
    pub(in crate::analytics::tuner) fn start_search(
        &mut self,
        handle: SearchHandle,
        total: usize,
        parallel: usize,
        started: Instant,
        estimate: Option<Duration>,
        sample: (usize, usize),
        planned: f64,
    ) {
        self.write_confirm = None;
        self.sugg_refusal = None;
        self.stopped_by = None;
        self.sugg = SuggState::Running {
            handle,
            total,
            parallel,
            started,
            estimate,
            sample,
            stopping: false,
            planned,
            shown: std::cell::Cell::new(0),
        };
    }

    /// The variant's changes over the base as `(key, value)` pairs, sorted — what Save writes
    /// and what the KPI is computed for. The backtest runs every field a strategy has, so there
    /// only those the scope's strategies do have: a value set for a strategy of another kind waits
    /// in the column for one of its own.
    pub(in crate::analytics::tuner) fn variant_changes(&self) -> Vec<(String, String)> {
        let mut changes = changes_of(&self.variant);
        if !changes.is_empty()
            && self.axis == TicksAxis::Backtest
            && let Some(data) = self.data.data()
        {
            let mut rows = (data.grid.iter())
                .flat_map(|section| &section.rows)
                .map(|row| row.key.as_str())
                .peekable();
            if rows.peek().is_some() {
                let known: HashSet<&str> = rows.collect();
                changes.retain(|(key, _)| known.contains(key.as_str()));
            }
        }
        changes
    }

    /// Empty the variant column of the scope's changes; what waits for another strategy stays, a
    /// threshold aside: it belongs to one formula ([`Self::capture_formula_identity`]).
    pub(super) fn forget_changes(&mut self) {
        if self.axis == TicksAxis::Model {
            self.variant.clear();
            return;
        }
        for (key, _) in self.variant_changes() {
            self.variant.remove(&key);
        }
        self.variant
            .retain(|key, _| moon_core::db::tuner::ticks::params::formula_slot(key).is_none());
    }

    /// The last search's answer while the variant column still is its point — a hand edit since
    /// makes its holdout verdict about some other point.
    pub(in crate::analytics::tuner) fn current_result(&self) -> Option<&SearchResult> {
        self.last_result
            .as_ref()
            .filter(|_| self.variant_changes() == self.result_variant)
    }

    /// Take a finished search's answer with what it rests on, how many of the tapes it was over the
    /// store let go meanwhile, and what those tapes were.
    pub(super) fn land_result(
        &mut self,
        result: SearchResult,
        checks: Option<moon_core::db::tuner::ticks::batch_search::Checks>,
        lost: usize,
        sample: Option<super::tapes::Sample>,
    ) {
        self.last_result = Some(result);
        self.last_checks = checks;
        self.last_lost = lost;
        self.last_sample = sample;
    }

    /// Whether the last search's answer, while the variant column still is its point, was found on
    /// other candles than its tapes have now.
    pub(super) fn is_result_outdated(&self) -> bool {
        self.current_result().is_some()
            && (self.last_sample.as_ref()).is_some_and(|sample| self.tapes.is_outdated(sample))
    }

    /// What the last search's answer rests on, while the variant column still is its point.
    pub(in crate::analytics::tuner) fn current_checks(
        &self,
    ) -> Option<&moon_core::db::tuner::ticks::batch_search::Checks> {
        self.current_result()?;
        self.last_checks.as_ref()
    }

    /// Whether the variant holds anything to write.
    pub(in crate::analytics::tuner) fn has_changes(&self) -> bool {
        !self.variant_changes().is_empty()
    }

    /// Acknowledge a station wake without discarding verdicts on other markets. An interrupted
    /// reload must still check the filings before a report refresh may skip the tape stage.
    pub(super) fn acknowledge_station_tape(&mut self, generation: u64, refusal_revision: u64) {
        if self.station_generation != generation {
            self.station_recheck_pending = true;
            self.reload_key = None;
        }
        self.station_generation = generation;
        self.station_refusal_revision = refusal_revision;
        self.tape_behind = false;
    }

    /// Record that a tape stage finished judging the rows in force: they are judged for the
    /// scope they were published under, which a stage re-judging a previous scope's rows does
    /// not change.
    pub(in crate::analytics::tuner) fn mark_rows_judged(&mut self) {
        self.station_recheck_pending = false;
        self.judged_scope = self.rows_scope;
    }

    /// Stamp rows a report catch-up kept as they stand with the current scope. The skip that
    /// keeps them holds only for a reload key equal to the one their tape stage settled, and two
    /// equal keys publish the same rows (`signature.rs`): they ARE this scope's judged rows,
    /// even when the scope revision moved since, say a shared-filter reload that matched the same
    /// deals.
    pub(in crate::analytics::tuner) fn adopt_resumed_rows(&mut self) {
        self.rows_scope = Some(self.scope_rev);
        self.judged_scope = Some(self.scope_rev);
    }

    /// Whether Save and Make a copy may take the variant for the current selection.
    ///
    /// A write sends the variant's own values to the selected strategies; neither the report's
    /// newest rows nor the card's figures go into it. So a report that moves under the same
    /// scope — a trade closing, an open position updating, faster on a live fleet than any
    /// reload ends — leaves the gate open, and the reload's loading face or tape stage does not
    /// close it either (issue #1332): a same-scope reload carries every row it already judged,
    /// so the consent's warnings miss only the trades that closed since — the staleness the
    /// issue accepts. What it guards is the scope: after the selection changes, the previous
    /// strategy's rows and verdict stay on screen until the new scope's rows are published and
    /// judged by their tape stage, and a running search is still writing into the variant.
    ///
    /// A re-replay of the same scope's rows — a station filing refreshes some of them, a model
    /// change re-judges them — does not close it either: a filing follows every newly closed
    /// trade's tape, so on a busy fleet it would hold the buttons as the report did. The
    /// consent says instead that its warnings may be incomplete ([`Self::rows_unjudged`]).
    ///
    /// Returns:
    ///     `true` when the rows and KPI on screen are the current scope's, judged at least once,
    ///     and no search runs.
    pub(in crate::analytics::tuner) fn write_scope_settled(&self) -> bool {
        self.data.data().is_some()
            && self.kpi.data().is_some()
            && self.rows_judged_for_scope()
            && self.search_available()
    }

    /// Resolve clicks and overlays only against rows published for the current selection.
    /// A scope change can leave its predecessor's rows on screen until the next read lands.
    pub(super) fn trade_row(&self, key: DealKey) -> Option<&DealRow> {
        if self.rows_scope != Some(self.scope_rev) {
            return None;
        }
        self.data.data()?.indexed_trade(key)
    }

    /// A replica row can outlive the core that supplied its market address.
    pub(super) fn trade_source(&self, key: DealKey) -> Option<(&DealRow, &RowAddress)> {
        let row = self.trade_row(key)?;
        let address = row.address.as_deref().filter(|a| a.core_uid == key.0)?;
        Some((row, address))
    }

    /// Keep a resolved chart only while the same trade, replay inputs and market survive.
    /// A corrected replica record can retain the core's report number.
    fn keeps_trade(&self, key: DealKey, next: &TicksData) -> bool {
        let Some((before, address)) = self.trade_source(key) else {
            return false;
        };
        let Some(after) = next.indexed_trade(key) else {
            return false;
        };
        after.address.as_deref() == Some(address)
            && self.data.data().is_some_and(|data| {
                data.report_hook_depths.get(&key) == next.report_hook_depths.get(&key)
            })
            && before.deal.buy_set_ms == after.deal.buy_set_ms
            && super::load::carryable(&before.deal, &after.deal)
    }

    /// Whether the rows in force were published for the current scope and a tape stage has
    /// judged them at least once.
    pub(in crate::analytics::tuner) fn rows_judged_for_scope(&self) -> bool {
        self.rows_scope == Some(self.scope_rev) && self.judged_scope == Some(self.scope_rev)
    }

    /// Whether what a search or a count runs over is there: the rows judged for the scope, and on
    /// "Backtest" the tapes with the trades laid on them, which tell what a trade costs.
    pub(in crate::analytics::tuner) fn sample_ready(&self) -> bool {
        self.rows_judged_for_scope() && (self.axis == TicksAxis::Model || self.tapes.settled())
    }

    /// Whether the rows in force are being judged afresh, so the warnings a write builds from
    /// them can miss what the re-replay has not reached: rows republished without a verdict
    /// under the current model (`judged_under`), or a tape stage still reading.
    pub(in crate::analytics::tuner) fn rows_unjudged(&self) -> bool {
        self.axis == TicksAxis::Model
            && (self.judged_under.is_none() || self.tape_reading || self.station_recheck_pending)
    }

    /// The replayable rows while they are too few to search ([`search::sample_floor`]): the
    /// search buttons are off and the search row says why. `None` at or above the floor, and
    /// while nothing is loaded.
    pub(in crate::analytics::tuner) fn search_too_few(&self) -> Option<usize> {
        self.data.data()?;
        match self.axis {
            TicksAxis::Model => self.population().readiness.too_few(),
            TicksAxis::Backtest => {
                let tapes = self.tapes.played();
                search::sample_floor(tapes).is_err().then_some(tapes)
            }
        }
    }

    /// How many items a search has to learn on: the trades fit for it, or the tapes it is run over.
    pub(in crate::analytics::tuner) fn sample(&self) -> usize {
        match self.axis {
            TicksAxis::Model => self.population().fit,
            TicksAxis::Backtest => self.tapes.runs(),
        }
    }

    /// Resolve display counts on one clock, reusing them across the whole render tree.
    pub(in crate::analytics::tuner) fn population(&self) -> super::rows::Population {
        super::rows::population_at(
            self,
            super::tail::effective_s(),
            moon_core::util::now_unix_ms_i64(),
        )
    }

    /// The deals the variant column was scored on while they are too few to recommend it
    /// ([`search::sample_floor`]): its figures are not coloured as a gain and "Save" does not
    /// light up. A hand-typed variant stays scored and writable.
    pub(in crate::analytics::tuner) fn variant_too_few(&self) -> Option<usize> {
        self.var_stats.as_ref()?;
        search::sample_floor(self.var_n)
            .is_err()
            .then_some(self.var_n)
    }

    /// Set one variant cell and retire advice and consent from the previous point.
    pub(in crate::analytics::tuner) fn set_variant(&mut self, key: &str, value: String) {
        self.write_confirm = None;
        self.sugg_refusal = None;
        if value.trim().is_empty() {
            self.variant.remove(key);
        } else {
            self.variant.insert(key.to_string(), value);
        }
    }

    /// Apply the fetch job's word on some rows, by id, in order — then ONE recount. A hop of the
    /// job's listener brings every answer queued since the last one, and a recount per answer
    /// is a pass over the whole table each: hundreds of answers served off the disk in a few
    /// seconds made that a pass over the table hundreds of times. A row not in the table (the
    /// scope moved on) is skipped.
    ///
    /// Args:
    ///     edits: The deal key and change, in the order the job published them.
    ///
    /// Returns:
    ///     Whether a new replay landed in this sample and its variant scores are due.
    pub(in crate::analytics::tuner) fn edit_rows(
        &mut self,
        edits: impl IntoIterator<Item = (DealKey, RowEdit)>,
    ) -> bool {
        let mut edits = edits.into_iter().peekable();
        if edits.peek().is_none() {
            return false;
        }
        let Some(data) = self.data.data_mut() else {
            return false;
        };
        let index = Arc::clone(data.row_index());
        let mut touched = false;
        let mut replayed = false;
        for (key, edit) in edits {
            let Some(&i) = index.get(&key) else {
                continue;
            };
            // Inspect the shared row first. An ignored answer must not copy its whole chunk.
            let Some(row) = data.rows.get(i) else {
                continue;
            };
            match edit {
                RowEdit::MarkFetching
                    if matches!(
                        row.tape,
                        TapeStatus::Missing
                            | TapeStatus::Refused(TickStatus::ArchivePending { .. })
                    ) || (row.reproduced() && !super::tail::holds(row.held)) =>
                {
                    data.rows[i].tape = TapeStatus::Fetching;
                }
                RowEdit::UnmarkFetching if row.tape == TapeStatus::Fetching => {
                    data.rows[i].unmark_fetching();
                }
                RowEdit::MarkFetching | RowEdit::UnmarkFetching => continue,
                RowEdit::Replay(answer, report_hook_depth) => {
                    // The fetch job outlives the table. A report correction, clock-axis
                    // change or new market resolution can precede this older answer.
                    if row.address == answer.address
                        && data.report_hook_depths.get(&key).copied() == report_hook_depth
                        && super::load::same_trade(&row.deal, &answer.deal)
                    {
                        data.rows[i].take_replay(*answer);
                        replayed = true;
                    } else if row.tape == TapeStatus::Fetching {
                        data.rows[i].unmark_fetching();
                    } else {
                        continue;
                    }
                }
            }
            touched = true;
        }
        if !touched {
            return false;
        }
        // A mark moves neither the sample nor the shares; only an answer is worth the recount.
        if replayed {
            data.retain_within_cap();
            data.refresh_summary();
        }
        let kpi = data.kpi.clone();
        // In place as well, so the two load states stay in the same phase: a stale picture
        // edited during a reload stays stale in both, and a reload's outcome lands on both.
        if let Some(slot) = self.kpi.data_mut() {
            *slot = kpi;
        }
        // The tape and model columns sort by what just changed, so the order is rebuilt; the
        // rows themselves stay where they are.
        self.rows_rev = self.rows_rev.wrapping_add(1);
        self.order = None;
        replayed
    }

    /// Fold a batch of answered rows in by id — the tape stage's whole result — with one
    /// summary pass rather than one per row. A row not in the table (the scope moved on) is
    /// dropped.
    ///
    /// Args:
    ///     answers: The stage's rows.
    ///     rejudged: The stage judges the table under another entry requirement
    ///         (`entry_tape.rs`): what a row must hold changed, so its coverage may shrink and
    ///         every answer stands over the row's earlier word.
    pub(in crate::analytics::tuner) fn update_rows(
        &mut self,
        answers: Vec<DealRow>,
        rejudged: bool,
    ) {
        let Some(data) = self.data.data_mut() else {
            return;
        };
        let index = Arc::clone(data.row_index());
        for answer in answers {
            let Some(&i) = index.get(&answer.deal.key()) else {
                continue;
            };
            let slot = &mut data.rows[i];
            // The fetch job may have covered the row while this batch was being read, and
            // said so through the listener; a read from before its walk must not undo that.
            // Coverage only grows between reloads, so the fresher word is the covered one —
            // and a refusal the walk itself gave outranks a plain "missing" read from before
            // it, or the row would read as fetchable again and be queued once more.
            // A short-tail refusal also outranks an older Covered answer until tape grows.
            let stale = match (slot.tape, answer.tape) {
                (TapeStatus::Covered, TapeStatus::Covered) => {
                    slot.held.map(|(_, trail)| trail).unwrap_or(0)
                        > answer.held.map(|(_, trail)| trail).unwrap_or(0)
                }
                (TapeStatus::Covered, other) => other != TapeStatus::Covered,
                (TapeStatus::Refused(_), TapeStatus::Covered) => {
                    answer.held.map(|(_, trail)| trail).unwrap_or(0)
                        <= slot.held.map(|(_, trail)| trail).unwrap_or(0)
                }
                (TapeStatus::Refused(_), TapeStatus::Missing) => true,
                _ => false,
            };
            if stale && !rejudged {
                continue;
            }
            slot.take_replay(answer);
        }
        data.retain_within_cap();
        data.refresh_summary();
        let kpi = data.kpi.clone();
        if let Some(slot) = self.kpi.data_mut() {
            *slot = kpi;
        }
        self.rows_rev = self.rows_rev.wrapping_add(1);
        self.order = None;
    }

    /// Forget the variant's score and the deal set it was scored over.
    pub(in crate::analytics::tuner) fn clear_var_score(&mut self) {
        self.var_stats = None;
        self.var_n = 0;
        self.var_open = 0;
        self.var_open_profit = 0.0;
        self.var_untraded = 0;
        self.set_fact = None;
        self.base_open = 0;
        self.base_nearer = 0;
    }

    /// Put the published rows back in force after a reload that found nothing to change: the
    /// load's `begin` left them as the stale side of a load in flight.
    pub(in crate::analytics::tuner) fn resume(&mut self) {
        if let LoadState::Loading { stale: Some(v) } = &self.data {
            self.data = LoadState::Ready(Arc::clone(v));
        }
        if let LoadState::Loading { stale: Some(v) } = &self.kpi {
            self.kpi = LoadState::Ready(Arc::clone(v));
        }
    }

    /// Publish one loaded picture (or its failure) to both load states at once.
    pub(in crate::analytics::tuner) fn publish(
        &mut self,
        result: Result<TicksData, moon_core::db::ReadFail>,
        keep_on_failure: bool,
    ) {
        let mut result = result;
        if let Ok(data) = &mut result
            && data.row_index.is_empty()
            && !data.rows.is_empty()
        {
            data.rebuild_row_index();
        }
        // Published rows carry the scope they were loaded for; a failure keeps whatever rows,
        // and mark, stood before it.
        if let Ok(data) = &result {
            if self
                .trade
                .selected
                .is_some_and(|key| !self.keeps_trade(key, data))
            {
                self.trade.clear_selection();
            }
            self.rows_scope = Some(self.scope_rev);
        }
        let kpi = result.as_ref().map(|d| d.kpi.clone()).map_err(Clone::clone);
        self.kpi.apply_or_keep(kpi, keep_on_failure);
        self.data.apply_or_keep(result, keep_on_failure);
        self.settle_ticks();
        if self.trade.selected.is_some() && self.data.data().is_none() {
            self.trade.clear_selection();
        }
        self.rows_rev = self.rows_rev.wrapping_add(1);
        self.order = None;
    }
}

impl TicksData {
    /// An absent report number needs a real replica record before either trade view can open.
    fn indexed_trade(&self, key: DealKey) -> Option<&DealRow> {
        if matches!(key.1, DealId::ReportUid(0) | DealId::RecordId(0)) {
            return None;
        }
        self.rows
            .get(*self.row_index.get(&key)?)
            .filter(|row| row.deal.key() == key)
    }

    /// A row as the variants and the search replay it — its tape, its archived entry line, its
    /// held trail, its strategy's current values; `None` without a tape in memory. The tape
    /// stays packed and uncut: the caller unpacks off the UI thread and limits each deal to its
    /// own held trail ([`prepare_sample`](super::tape::prepare_sample)).
    pub(in crate::analytics::tuner) fn prepared(&self, row: &DealRow) -> Option<PendingDeal> {
        Some(PendingDeal {
            deal: row.deal.clone(),
            tape: row.ticks.clone()?,
            entry_line: row.entry_line.clone(),
            trail_ms: row.held.map(|(_, trail)| trail).unwrap_or(0),
            own: self
                .own
                .get(&(row.deal.strategy_id, row.deal.core_uid))
                .cloned()
                .unwrap_or_default(),
        })
    }

    /// Let go of the tapes nothing replays — a row that is not fit is never in the sample — and
    /// of those past the memory cap, oldest rows first: the newest deals are the ones a variant
    /// is most likely to be judged on. A row whose tape is dropped stays covered; it simply sits
    /// out of the variant columns. Run after every change of the retained set: the bulk load
    /// and each fetched row.
    pub(in crate::analytics::tuner) fn retain_within_cap(&mut self) {
        let admission = super::tail::Admission::current();
        let mut held = 0usize;
        // Newest first: the rows are chronological, so walk them backwards.
        for index in (0..self.rows.len()).rev() {
            let row = &self.rows[index];
            let Some(bytes) = row.ticks.as_ref().map(PackedTape::bytes) else {
                continue;
            };
            if !row.fit_with(&admission) || held + bytes > MAX_RETAINED_BYTES {
                self.rows[index].ticks = None;
            } else {
                held += bytes;
            }
        }
    }

    /// What the table holds of its tape, for the load's log line: the rows, the fit ones, the
    /// fit ones with their tape in memory, those the cap let go, and the prints and bytes held.
    pub(in crate::analytics::tuner) fn tape_budget(&self) -> TapeBudget {
        let admission = super::tail::Admission::current();
        let mut budget = TapeBudget {
            rows: self.rows.len(),
            ..TapeBudget::default()
        };
        for row in self.rows.iter().filter(|r| r.fit_with(&admission)) {
            budget.fit += 1;
            match &row.ticks {
                Some(tape) => {
                    budget.replayable += 1;
                    budget.prints += tape.len();
                    budget.bytes += tape.bytes();
                }
                None => budget.dropped += 1,
            }
        }
        budget
    }

    /// Recompute the fit-subset KPI and the ✓ shares from the rows — after a load or a fetch
    /// changed them. The shares stay over every covered row: they are how much of the tape the
    /// model reproduces, which is what the fit subset is cut from.
    pub(in crate::analytics::tuner) fn refresh_summary(&mut self) {
        // Over the rows the variants replay, not every fit row: a fit row whose tape the cap
        // let go is in no variant column, so it is in no "Fact" either.
        let subset = moon_core::db::tuner::ticks::fact_stats(self.replayable().map(|r| &r.deal));
        self.kpi = vec![subset];
        let verdicts = || self.rows.iter().filter_map(|r| r.verdict.as_ref());
        self.entry_share = moon_core::db::tuner::ticks::verify::share(verdicts().map(|v| v.entry));
        self.exit_share = moon_core::db::tuner::ticks::verify::share(verdicts().map(|v| v.exit));
        self.accuracy = super::accuracy::Accuracy::of(
            self.rows
                .iter()
                .filter(|r| r.tape == TapeStatus::Covered)
                .map(|r| r.verdict.as_ref()),
        );
    }
}

/// How a search ended, as far as its note cares.
pub(in crate::analytics::tuner) enum StopOutcome {
    /// An answer: `restarts` of the `requested` ones stand behind it.
    Found { restarts: usize, requested: usize },
    /// No answer: `note` says why; `completed` of the `launched` restarts ran.
    Missed {
        too_few: bool,
        note: String,
        completed: usize,
        launched: usize,
    },
}

/// The search note and refusal once a run lands, from whether a Stop cut it short, how it
/// ended, whether a candidate is laid over В1, and the note the launch already set
/// (`existing`). A refusal of `None` beside an answer leaves the current refusal as it is.
///
/// A stopped answer keeps the launch's note and adds how much of the run it stands on; a
/// stopped miss with a candidate shown says the same of the candidate's restarts and refuses
/// with the miss; without one, the Stop itself is the refusal. A sample too small to search
/// keeps its own reason, stopped or not.
pub(in crate::analytics::tuner) fn stopped_note(
    stopped: bool,
    outcome: StopOutcome,
    candidate_shown: bool,
    existing: Option<String>,
) -> (Option<String>, Option<String>) {
    let after = |n: usize, m: usize| {
        rust_i18n::t!("analytics.ticks.sum.stopped_after", n = n, m = m).to_string()
    };
    match outcome {
        StopOutcome::Found { .. } if !stopped => (existing, None),
        StopOutcome::Found {
            restarts,
            requested,
        } => {
            let after = after(restarts, requested);
            let note = match existing {
                Some(existing) => format!("{existing} {after}"),
                None => after,
            };
            (Some(note), None)
        }
        StopOutcome::Missed { too_few, note, .. } if !stopped || too_few => {
            (Some(note.clone()), Some(note))
        }
        StopOutcome::Missed {
            note,
            completed,
            launched,
            ..
        } if candidate_shown => (Some(after(completed, launched)), Some(note)),
        StopOutcome::Missed { .. } => {
            let empty = rust_i18n::t!("analytics.ticks.sum.stopped_empty").to_string();
            (Some(empty.clone()), Some(empty))
        }
    }
}
