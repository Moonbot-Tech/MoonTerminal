//! The variant column and the search of the "Entry/Exit" axis: the edits behind В1, their
//! debounced rescore over the replayable rows, the search that fills В1 over the grids the
//! ranges resolve to (`ranges.rs`), and the write of В1 through the shared confirmation dialog.
//!
//! Every score here is a replay — `variant_tally` over the fit rows whose tape is in memory
//! (`TicksData::replayable`) — so the columns describe the SAME subset the "Fact · fit" column
//! describes, never the whole scope. The captions say "by N" for that reason. One exception: a
//! row in the sample on the fact's own stop alone (`DealRow::on_fact_stop`, under
//! `ModelSettings::stop_moment_admit_ms`) sits out a run that moves that stop
//! (`params::moves_fact_stop`), so such a run's subset is the fit rows less those.
//!
//! A variant's values are laid over each deal's OWN strategy as it stands now
//! (`TicksData::own`), not over what the selected strategies agree on: a field they disagree on
//! and the variant leaves alone runs every deal at its strategy's value.
//!
//! A replay leans on what each trade's own record proves wherever a variant keeps the trade's
//! own settings: the entry fills where the report says, and the stop fires when and where the
//! core's did (`record::StopAnchor`) — the book the tape does not carry, answered by the fact.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use gpui::*;
use rust_i18n::t;

use super::super::super::AnalyticsView;
use super::axis::TicksAxis;
use super::state::{CutCache, CutKey, DealPlan, StopOutcome, SuggState, stopped_note};
use super::tape::{PendingDeal, prepare_sample};
use crate::analytics::bg::ReadLane;
use moon_core::db::tuner::VarStats;
use moon_core::db::tuner::threshold_search::SearchHandle;
use moon_core::db::tuner::ticks::batch_search::Checks;
use moon_core::db::tuner::ticks::params::range::Grids;
use moon_core::db::tuner::ticks::params::{self, ParamGroup, TickParam};
use moon_core::db::tuner::ticks::search::{
    DEFAULT_MAX_PASSES, MIN_HOLDOUT, MIN_SEARCH_DEALS, PreparedDeal, SearchMiss, SearchParams,
    Suggested, check_corridors, comparable, default_min_n, sample_floor, suggest_with_candidate,
    train_len, variant_tally_by_deal,
};
use moon_core::db::tuner::ticks::{fact_stats, stats_of};

mod probe;
pub(super) use probe::painted as probe_painted;

#[cfg(test)]
mod tests;

/// How long a burst of cell edits may keep coalescing before the columns are rescored.
const VARIANT_DEBOUNCE: Duration = Duration::from_millis(350);

/// How often a running search's row is looked at for a moved restart count.
const SEARCH_POLL: Duration = Duration::from_millis(250);

/// Restarts the search runs with, out of the box's text: the default when empty or
/// unreadable, clamped to a sane range.
pub(super) fn restarts_of(text: &str) -> usize {
    text.trim()
        .parse::<usize>()
        .unwrap_or(DEFAULT_RESTARTS)
        .clamp(1, 10_000)
}

/// One variant scored over the comparable deal set, with the fact over that same set.
struct Scored {
    stats: VarStats,
    plan: DealPlan,
    open: usize,
    open_profit: f64,
    untraded: usize,
    n: usize,
    /// The cut the score was taken over, fresh or reused.
    cut: CutCache,
}

/// Score a fresh or cached cut against exactly the same core-specific deals.
/// The cached membership and the plan must both survive identical report uids on other cores.
fn score_variant(
    mut deals: Vec<PreparedDeal>,
    key: CutKey,
    cached: Option<CutCache>,
    defaults: &HashMap<String, f64>,
    values: &[(String, String)],
) -> Scored {
    let cut = if let Some(cut) = cached.filter(|c| c.key == key) {
        deals.retain(|d| cut.kept.contains(&d.deal.key()));
        cut
    } else {
        // The base is the strategies as they stand, with no fields held or searched.
        let (held, locked, grids) = (HashMap::new(), Default::default(), Grids::default());
        let base = SearchParams {
            held: &held,
            defaults,
            kind: &key.kind,
            vary_entry: false,
            vary_exit: false,
            locked: &locked,
            grids: &grids,
            restarts: 1,
            min_n: None,
            seed: None,
            train_frac: 1.0,
            max_passes: 1,
            model: key.model,
            keep_corridor: key.keep_corridor,
            risk: Default::default(),
            screen_entry: false,
        };
        let (kept, base_open, base_nearer) = comparable(&deals, &base);
        deals = kept;
        CutCache {
            key,
            kept: Arc::new(deals.iter().map(|d| d.deal.key()).collect()),
            base_open,
            base_nearer,
            fact: fact_stats(deals.iter().map(|d| &d.deal)),
        }
    };
    let (score, money) =
        variant_tally_by_deal(&deals, defaults, &cut.key.kind, values, cut.key.model);
    // DealResults keeps one slot per input, including a None for an untraded deal.
    // Pair each result with its originating core before skipping empty slots.
    debug_assert_eq!(deals.len(), money.len());
    let plan = deals
        .iter()
        .zip(money)
        .filter_map(|(d, (uid, value))| {
            debug_assert_eq!(d.deal.report_uid, uid);
            Some((d.deal.key(), value?))
        })
        .collect();
    Scored {
        stats: stats_of(score.tally, score.spent),
        plan,
        open: score.open,
        open_profit: score.open_profit,
        untraded: score.untraded,
        n: deals.len(),
        cut,
    }
}

/// Restarts when the box is empty.
pub(super) const DEFAULT_RESTARTS: usize = moon_core::db::tuner::ticks::search::DEFAULT_RESTARTS;

/// Passes per restart the search runs with, out of the box's text: the search's default when
/// empty or unreadable, clamped to a sane range.
pub(super) fn passes_of(text: &str) -> usize {
    text.trim()
        .parse::<usize>()
        .unwrap_or(DEFAULT_MAX_PASSES)
        .clamp(1, 1_000)
}

/// Explain why the Search controls are waiting, deferring sample refusal until tape answers.
fn search_status_tip(state: &super::state::TicksState) -> Option<String> {
    if let Some(sentence) = state.axis.engine().sentence() {
        return Some(sentence);
    }
    if state.tapes.is_counting() {
        return Some(t!("analytics.backtest.search_waits").to_string());
    }
    if state.tapes.is_loading_fives() {
        return Some(t!("backtest_fives.search_waits").to_string());
    }
    // The selected strategies' deals are not read and judged yet: the buttons wait for them.
    // Only while a read is under way — a failed one is the card's own error, not "loading".
    if !state.sample_ready()
        && !matches!(
            state.data,
            crate::load_state::LoadState::Failed(_) | crate::load_state::LoadState::NotReady
        )
    {
        return Some(t!(state.axis.words("analytics.ticks.pick.loading")).to_string());
    }
    if state.tape_reading {
        return Some(t!("analytics.ticks.fetch_reading").to_string());
    }
    if state
        .data
        .data()
        .is_some_and(|d| !d.kinds.is_empty() && d.single_kind().is_none())
    {
        return Some(t!(state.axis.words("analytics.ticks.sugg_one_kind")).to_string());
    }
    state
        .search_too_few()
        .map(|n| miss_note(state.axis, SearchMiss::TooFew { n }, 0))
}

/// What a search runs over: when each piece of its sample was over, in the order it takes them,
/// and the run, which is called off the UI thread.
pub(super) struct SearchSample {
    pub(super) over_ms: Vec<i64>,
    /// What the page says it learns on and holds back, by how many pieces it learns on.
    pub(super) told: Box<dyn Fn(usize) -> (usize, usize)>,
    pub(super) run: SearchRun,
}

/// A search, to its end or to a stop on the handle: its answer, and what the answer rests on where
/// the axis checks it, and how much of the sample was gone by its end.
pub(super) type SearchRun = Box<
    dyn FnOnce(
            &[&'static TickParam],
            &SearchParams<'_>,
            &SearchHandle,
        ) -> (Suggested, Option<Checks>, usize)
        + Send,
>;

/// The model's search over the replayable trades.
fn model_sample(pending: Vec<PendingDeal>) -> SearchSample {
    SearchSample {
        over_ms: pending.iter().map(|p| p.deal.close_ms).collect(),
        told: {
            let n = pending.len();
            Box::new(move |train| (train, n.saturating_sub(train)))
        },
        run: Box::new(move |_, params, handle| {
            let deals = prepare_sample(pending);
            (suggest_with_candidate(&deals, params, handle), None, 0)
        }),
    }
}

impl AnalyticsView {
    /// The replayable rows as the search and the columns take them, their tapes still packed:
    /// the caller hands them to [`prepare_sample`] off the UI thread, which unpacks them and
    /// limits each tape to that deal's own held trail.
    ///
    /// A row in the sample on the fact's own stop alone (`DealRow::on_fact_stop`) joins only a
    /// run that leaves that stop standing: one whose changed fields — `changed`, the variant's or
    /// the search's — include no field the fact's stop depends on (`params::moves_fact_stop`).
    /// Under any other run its variant would fire the model's stop, which the row proves mistimed.
    pub(super) fn prepared_deals<'k>(
        &self,
        changed: impl IntoIterator<Item = &'k str>,
    ) -> Vec<PendingDeal> {
        let keeps_fact_stop = keeps_fact_stop(changed);
        self.ticks
            .data
            .data()
            .map(|d| {
                d.replayable()
                    .filter(|row| keeps_fact_stop || !row.on_fact_stop())
                    .filter_map(|row| d.prepared(row))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The fields a search over `scope` moves: every field of a searched group the scope does not
    /// hold.
    fn ticks_searched(
        &self,
        axis: TicksAxis,
        scope: &super::estimate::Scope,
    ) -> Vec<&'static TickParam> {
        self.ticks[axis]
            .params()
            .into_iter()
            .filter(|f| match f.group {
                ParamGroup::Entry => scope.vary_entry,
                ParamGroup::Exit => scope.vary_exit,
            })
            .filter(|f| !scope.locked.contains(f.key))
            .collect()
    }

    /// The fields a search over `scope` changes: the ones it searches and the ones В1 holds for every deal (`SearchParams::held`).
    pub(super) fn ticks_search_changed(
        &self,
        axis: TicksAxis,
        scope: &super::estimate::Scope,
    ) -> Vec<String> {
        self.ticks_searched(axis, scope)
            .into_iter()
            .map(|f| f.key.to_string())
            .chain(
                self.ticks[axis]
                    .variant_changes()
                    .into_iter()
                    .map(|(key, _)| key),
            )
            .collect()
    }

    /// How many rows a search of `only` replays — [`Self::prepared_deals`]'s own rule, counted
    /// without unpacking a tape: what its time estimate is priced on. On "Backtest" the tapes it
    /// runs over.
    ///
    /// Read on every render of the card: with the setting off no row stands on the fact's stop
    /// and this is the cached count; only an admitting setting walks the rows — once, under one
    /// read of the settings.
    pub(super) fn ticks_run_rows(&self, axis: TicksAxis, only: Option<&'static str>) -> usize {
        let model = super::model_cfg::current();
        if axis == TicksAxis::Backtest {
            return self.ticks[axis].sample();
        }
        if model.stop_moment_admit_ms <= 0 {
            return self.ticks.population().replayable;
        }
        let Ok(scope) = self.ticks_search_scope(axis, only) else {
            return 0;
        };
        let keeps = keeps_fact_stop(
            self.ticks_search_changed(axis, &scope)
                .iter()
                .map(String::as_str),
        );
        self.ticks.data.data().map_or(0, |d| {
            d.replayable()
                .filter(|row| keeps || !row.on_fact_stop_with(&model))
                .count()
        })
    }

    /// Arm a debounced rescore of the variant column — every edit of a cell, every row that
    /// joins the replayable set, goes through here.
    pub(in crate::analytics::tuner) fn arm_ticks_variants(&mut self, cx: &mut Context<Self>) {
        // A В1 entry value or a landed search can move the entry requirement (`entry_tape.rs`);
        // the rows are judged again first, and their fold arms the columns.
        if self.ticks_sync_entry_tape(cx) {
            // The column's score is of the previous В1 and the previous rows: dropped now, so
            // a cleared or retyped В1 never shows it while the rows are read again.
            self.ticks.clear_var_score();
            self.set_ticks_plan(HashMap::new());
            return;
        }
        if !self.ticks.tape_reading
            && probe::armed()
            && self.ticks.data.data().is_some_and(|d| d.fit() > 0)
            && probe::fire()
        {
            probe::dump_schema(self.backend.read(cx).session.store());
            self.ticks_start_search(TicksAxis::Model, None, cx);
        }
        self.latest_reads.cancel(&[ReadLane::TicksVariants]);
        self.ticks.var_seq = self.ticks.var_seq.wrapping_add(1);
        // Nothing to score: an untouched column costs no clone of the rows and no replay — a
        // fetch over hundreds of rows re-arms this once per row.
        if self.ticks.variant_changes().is_empty() {
            self.ticks.clear_var_score();
            self.set_ticks_plan(HashMap::new());
            // The trade pane's modelled trades go with the columns.
            self.ticks_refresh_model_trades(cx);
            return;
        }
        let req = self.ticks.var_seq;
        self.ticks.var_task = Some(cx.spawn(async move |this, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            executor.timer(VARIANT_DEBOUNCE).await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.ticks.var_seq == req {
                        this.run_ticks_variants(req, cx);
                    }
                });
            });
        }));
    }

    /// Score the touched variant over the replayable rows the strategies as they stand close
    /// (`search::comparable`), and the fact over the same rows: one deal set for both columns.
    fn run_ticks_variants(&mut self, req: u64, cx: &mut Context<Self>) {
        let values = self.ticks.variant_changes();
        let pending = self.prepared_deals(values.iter().map(|(key, _)| key.as_str()));
        let Some(data) = self.ticks.data.data() else {
            return;
        };
        let kind = data.single_kind().unwrap_or_default().to_string();
        let defaults = self.filter_defaults(cx);
        let model = super::model_cfg::current();
        let mut sorted_defaults: Vec<(String, f64)> =
            defaults.iter().map(|(k, v)| (k.clone(), *v)).collect();
        sorted_defaults.sort_by(|a, b| a.0.cmp(&b.0));
        let key = CutKey {
            rows_rev: self.ticks.rows_rev,
            deals: pending.iter().map(|p| (p.deal.key(), p.trail_ms)).collect(),
            kind,
            model,
            defaults: sorted_defaults,
            keep_corridor: self.ticks.keep_corridor,
        };
        let cached = self.ticks.cut_cache.clone();
        self.spawn_latest_db(
            &[ReadLane::TicksVariants],
            false,
            cx,
            move || {
                let deals = prepare_sample(pending);
                if values.is_empty() || deals.is_empty() {
                    return None;
                }
                Some(score_variant(deals, key, cached, &defaults, &values))
            },
            move |this, scored, cx| {
                if this.ticks.var_seq != req {
                    return;
                }
                this.ticks.clear_var_score();
                match scored {
                    Some(s) => {
                        this.ticks.var_stats = Some(s.stats);
                        this.ticks.var_open = s.open;
                        this.ticks.var_open_profit = s.open_profit;
                        this.ticks.var_untraded = s.untraded;
                        this.ticks.set_fact = Some(s.cut.fact.clone());
                        this.ticks.base_open = s.cut.base_open;
                        this.ticks.base_nearer = s.cut.base_nearer;
                        this.ticks.var_n = s.n;
                        this.ticks.cut_cache = Some(s.cut);
                        this.set_ticks_plan(s.plan);
                    }
                    None => this.set_ticks_plan(HashMap::new()),
                }
                // The trade pane draws what the columns now count.
                this.ticks_refresh_model_trades(cx);
                cx.notify();
            },
        );
    }

    /// Take the variant's per-deal results; a table sorted by the plan column is re-sorted.
    fn set_ticks_plan(&mut self, plan: DealPlan) {
        self.ticks.plan = plan;
        if self
            .ticks
            .sort
            .as_ref()
            .is_some_and(|(key, _)| key == super::columns::COL_PLAN)
        {
            self.ticks.order = None;
        }
    }

    /// V1 is another point than its figures were counted for: the model scores it again by itself,
    /// the backtest counts when it is asked to, by its button or by a search.
    fn ticks_variant_moved(&mut self, axis: TicksAxis, cx: &mut Context<Self>) {
        match axis {
            TicksAxis::Model => self.arm_ticks_variants(cx),
            // What is drawn on the chosen tape is of other settings now.
            TicksAxis::Backtest => {
                self.draw_tape_trades(cx);
                cx.notify();
            }
        }
    }

    /// One cell of the variant changed: store it.
    pub(in crate::analytics::tuner) fn set_ticks_variant(
        &mut self,
        axis: TicksAxis,
        key: &str,
        value: String,
        cx: &mut Context<Self>,
    ) {
        self.ticks[axis].set_variant(key, value);
        self.ticks_variant_moved(axis, cx);
    }

    /// Clear the variant column and retire its previous refusal and consent.
    pub(in crate::analytics::tuner) fn ticks_clear_variant(
        &mut self,
        axis: TicksAxis,
        cx: &mut Context<Self>,
    ) {
        self.ticks[axis].write_confirm = None;
        self.ticks[axis].sugg_refusal = None;
        self.ticks[axis].tapes.searched = false;
        self.ticks[axis].forget_changes();
        if self.ticks[axis].variant.is_empty() {
            self.ticks[axis].last_pick = None;
        }
        self.ticks[axis].clear_var_score();
        self.ticks[axis].plan.clear();
        self.ticks_reset_variant_inputs(axis);
        self.ticks_variant_moved(axis, cx);
        cx.notify();
    }

    /// Drop the input boxes of the variant column so they are recreated from the stored values.
    fn ticks_reset_variant_inputs(&mut self, axis: TicksAxis) {
        self.ticks[axis]
            .inputs
            .retain(|id, _| !id.starts_with(super::grid::VARIANT_INPUT_PREFIX));
    }

    /// Whether a group may be searched ([`super::state::TicksData::group_searchable`]): the
    /// kind's support and a reproduced trade to learn from — the share gate only warns.
    pub(in crate::analytics::tuner) fn ticks_group_searchable(
        &self,
        axis: TicksAxis,
        group: ParamGroup,
    ) -> bool {
        self.ticks[axis]
            .data
            .data()
            .is_some_and(|data| data.group_searchable(group, self.ticks[axis].sample()))
    }

    /// The tooltips of "Search" and "Search all": what each varies and where its answer lands —
    /// the selected field by name, the number of ticked fields of the searchable groups, and on
    /// both the groups searched under the share gate ([`Self::ticks_gate_warnings`]) — the grid
    /// heading that says so can be scrolled away by the time the button is pressed. A scope of
    /// several kinds, which neither searches, says so on both.
    /// An unanswered tape read takes precedence over sample refusal in both tooltips.
    pub(super) fn ticks_search_tips(&self, axis: TicksAxis) -> (String, String) {
        if let Some(status) = search_status_tip(&self.ticks[axis]) {
            return (status.clone(), status);
        }
        let data = self.ticks[axis].data.data();
        let one = match self.ticks[axis].active_field() {
            Some(key) => t!("analytics.ticks.suggest_one_tip", field = key).to_string(),
            None => t!("analytics.ticks.suggest_one_none").to_string(),
        };
        let entry_on = data.is_some_and(|d| d.entry_modelled());
        let ticked = data.map_or(0, |d| {
            // Both group captions reuse the same population count as the KPI.
            let has_fit = self.ticks[axis].sample() > 0;
            let (entry_ok, exit_ok) = (entry_on && has_fit, has_fit);
            d.grid
                .iter()
                .flat_map(super::sections::GridSection::knobs)
                .filter(|k| super::grid::knob_ticks(axis, k, entry_on))
                .filter(|k| !self.ticks[axis].locked.contains(k.key))
                .filter(|k| match k.group {
                    ParamGroup::Entry => entry_ok,
                    ParamGroup::Exit => exit_ok,
                })
                .count()
        });
        let all = t!(axis.words("analytics.ticks.suggest_all_tip"), n = ticked).to_string();
        let gated = self.ticks_gate_warnings(axis, [ParamGroup::Entry, ParamGroup::Exit]);
        if gated.is_empty() {
            return (one, all);
        }
        let with = |tip: String| format!("{tip}\n\n{}", gated.join("\n"));
        (with(one), with(all))
    }

    /// Per group of `groups` the share of deals the model reproduces (not-judged ones counted
    /// against), plus a line for a group under the share gate, none reproduced included, and one
    /// when the last search's point loses out of sample to what it is held against there
    /// (`SearchResult::holdout_reference`). The search
    /// learns on the fit trades alone (`TicksData::under_gate`). The search's tooltips and the
    /// write dialogs carry it — the gate no longer locks such a group out, so a variant searched
    /// on a small share of the fact can reach a live strategy, and the dialog is the last place
    /// to say so.
    fn ticks_gate_warnings(
        &self,
        axis: TicksAxis,
        groups: impl IntoIterator<Item = ParamGroup>,
    ) -> Vec<String> {
        let Some(data) = self.ticks[axis].data.data() else {
            return Vec::new();
        };
        let gate = self.ticks.gate();
        let mut seen = Vec::new();
        let mut warns: Vec<String> = groups
            .into_iter()
            // How much of the fact is repeated is the model's to answer for; the backtest's own
            // share has a line of its own under its figures.
            .filter(|_| axis == TicksAxis::Model)
            .filter(|group| {
                let first = !seen.contains(group);
                seen.push(*group);
                first
            })
            .flat_map(|group| {
                let name = match group {
                    ParamGroup::Entry => t!("analytics.ticks.group_entry"),
                    ParamGroup::Exit => t!("analytics.ticks.group_exit"),
                };
                // What the search answers for, always — not-judged deals count against it.
                let modelled = group != ParamGroup::Entry || data.entry_modelled();
                let (hits, n) = data.share_of(group);
                let answers = (modelled && n > 0).then(|| {
                    format!(
                        "{name}: {}",
                        t!("analytics.ticks.answers_for", hits = hits, n = n)
                    )
                });
                let under = data.under_gate(group, gate).map(|(hits, n)| {
                    t!(
                        "analytics.ticks.gate_warn",
                        group = name,
                        hits = hits,
                        n = n,
                        gate = (gate * 100.0).round() as i64
                    )
                    .to_string()
                });
                answers.into_iter().chain(under)
            })
            .collect();
        // Only while the column still is the search's point: a hand edit since is some other.
        if let Some(r) = self.ticks[axis].current_result() {
            if r.holdout_loses {
                warns.push(t!(axis.words("analytics.ticks.warn_holdout_loses")).to_string());
            }
            if r.holdout.as_ref().is_none_or(|h| h.n < MIN_HOLDOUT) {
                warns.push(t!(axis.words("analytics.ticks.warn_whole_period")).to_string());
            }
        }
        warns
    }

    /// The groups a variant's changes move — the gate's warning at write time is about them.
    fn changed_groups(&self, axis: TicksAxis, changes: &[(String, String)]) -> Vec<ParamGroup> {
        let params = self.ticks[axis].params();
        changes
            .iter()
            .filter_map(|(key, _)| params.iter().find(|f| f.key == key).map(|f| f.group))
            .collect()
    }

    /// "Search all": every ticked field of the searchable groups, each from the
    /// strategies, the unticked ones held at В1's value; the answer goes into В1
    /// ([`land_answer`]).
    pub(in crate::analytics::tuner) fn ticks_suggest(
        &mut self,
        axis: TicksAxis,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ticks_run_search(axis, None, window, cx);
    }

    /// "Search": the selected field alone, ticked or not, from the strategies, the rest of В1 held
    /// as it stands; the answer goes into that cell of В1 — emptied when it is the strategies'
    /// own — and the cells of the values it completed ([`land_answer`]).
    pub(in crate::analytics::tuner) fn ticks_suggest_one(
        &mut self,
        axis: TicksAxis,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(key) = self.ticks[axis].active_field() {
            self.ticks_run_search(axis, Some(key), window, cx);
        }
    }

    /// A search asked for: first the question when it is estimated long (`estimate.rs`), then
    /// the warning when a strategy it runs on switches on an exit field the model does not have
    /// (`unmodelled.rs`) — the search then starts on their answers.
    fn ticks_run_search(
        &mut self,
        axis: TicksAxis,
        only: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A click from a frame drawn before the selection changed: the new scope's deals are
        // not read and judged yet, so there is nothing to search.
        if !axis.ready()
            || self.ticks[axis].tapes.is_counting()
            || self.ticks[axis].tapes.is_loading_fives()
            || !self.ticks[axis].search_available()
            || !self.ticks[axis].sample_ready()
        {
            return;
        }
        if !self.ticks_confirm_long_search(axis, only, window, cx) {
            self.ticks_search_confirmed(axis, only, window, cx);
        }
    }

    /// A search past the question of its length: the warning, then the start.
    pub(super) fn ticks_search_confirmed(
        &mut self,
        axis: TicksAxis,
        only: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // What the model leaves out is the model's to warn of; the backtest runs every field.
        let warned = axis == TicksAxis::Model && self.ticks_warn_before_search(only, window, cx);
        if !warned {
            self.ticks_start_search(axis, only, cx);
        }
    }

    /// Say why a search did not start.
    fn ticks_search_refused(&mut self, axis: TicksAxis, key: &str, cx: &mut Context<Self>) {
        log::info!(
            target: moon_core::diagnostics::TICKS_AXIS_TARGET,
            "[x] ticks search: refused, {key}, shares entry {:?} exit {:?}",
            self.ticks[axis].data.data().map(|d| d.share_of(ParamGroup::Entry)),
            self.ticks[axis].data.data().map(|d| d.share_of(ParamGroup::Exit))
        );
        self.ticks[axis].refuse_search(t!(axis.words(key)).to_string());
        cx.notify();
    }

    /// Run the search into В1: over every ticked field (`only` = `None`), or over one field with
    /// every other held — at the strategies' value, or at В1's where В1 changes it. A searched
    /// field starts from the strategies whatever В1 holds for it.
    pub(super) fn ticks_start_search(
        &mut self,
        axis: TicksAxis,
        only: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        // The scope's deals must be read and judged: the confirmation dialogs re-enter here, and
        // the selection may have changed while one was open.
        if !self.ticks[axis].search_available() || !self.ticks[axis].sample_ready() {
            return;
        }
        // A catch-up asked for by an earlier click is still reading: this click replaces its
        // request rather than searching the rows the catch-up is about to replace.
        if self.ticks[axis].pending_search.is_some() {
            self.ticks[axis].pending_search = Some(only);
            return;
        }
        // "Recount on request only": a reload of the held rows already reading (a Refresh, a
        // Save, the tail box) is a catch-up of its own, and searching now would take the rows it
        // is about to replace; a card behind the newest trades or tape asks for one. Either way
        // the search starts once the rows are judged (`start_pending_search`).
        if axis == TicksAxis::Model && self.ticks[axis].holds_on_request() {
            let reading = self.ticks[axis].tape_reading
                || matches!(
                    self.ticks[axis].data,
                    crate::load_state::LoadState::Loading { .. }
                );
            if reading || self.ticks[axis].behind() {
                self.ticks[axis].pending_search = Some(only);
                if !reading {
                    self.ticks_catch_up(cx);
                }
                cx.notify();
                return;
            }
        }
        self.ticks_start_search_now(axis, only, cx);
    }

    /// Start the search over the rows in force, with no catch-up first: the click's path once it
    /// is not behind, and the catch-up's own end (`start_pending_search`), which must not chase
    /// a trade that closed while it read — on a live fleet it would never start.
    pub(super) fn ticks_start_search_now(
        &mut self,
        axis: TicksAxis,
        only: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        if !self.ticks[axis].search_available() {
            return;
        }
        let Some(data) = self.ticks[axis].data.data() else {
            return;
        };
        let Some(kind) = data.single_kind().map(String::from) else {
            return self.ticks_search_refused(axis, "analytics.ticks.sugg_one_kind", cx);
        };
        let model = axis.settings();
        // Laid over every deal's own strategy before the search's point: В1 as it stands. The
        // fields the search leaves alone run at В1's value; the searched ones start from the
        // strategies whatever В1 holds for them — the search sets their values aside
        // (`SearchParams::held`, LinKvo 2026-09-25).
        let held: HashMap<String, String> =
            self.ticks[axis].variant_changes().into_iter().collect();
        let scope = match self.ticks_search_scope(axis, only) {
            Ok(scope) => scope,
            Err(Some(key)) => return self.ticks_search_refused(axis, key, cx),
            Err(None) => return,
        };
        let changed = self.ticks_search_changed(axis, &scope);
        let fields = self.ticks[axis].params();
        let super::estimate::Scope {
            vary_entry,
            vary_exit,
            locked,
        } = scope;
        let sample = match axis {
            TicksAxis::Model => {
                model_sample(self.prepared_deals(changed.iter().map(String::as_str)))
            }
            TicksAxis::Backtest => match self.tapes_sample(cx) {
                Some(sample) => sample,
                None => return,
            },
        };
        let judged_on = (axis == TicksAxis::Backtest).then(|| self.ticks[axis].tapes.sample());
        let SearchSample { over_ms, told, run } = sample;
        let sample_n = over_ms.len();
        if sample_n == 0 {
            // Every replayable row stood on the fact's own stop, which this run moves.
            let key = if self.ticks[axis].population().replayable > 0 {
                "analytics.ticks.sugg_fact_stop_only"
            } else {
                "analytics.ticks.sugg_no_tape"
            };
            return self.ticks_search_refused(axis, key, cx);
        }
        if let Err(miss) = sample_floor(sample_n) {
            self.ticks[axis].refuse_search(miss_note(axis, miss, 0));
            cx.notify();
            return;
        }
        let defaults = self.filter_defaults(cx);
        let restarts = probe::restarts().unwrap_or_else(|| restarts_of(&self.ticks[axis].iters));
        let max_passes = passes_of(&self.ticks[axis].passes);
        let seed = self.ticks[axis].seed.trim().parse::<u64>().ok();
        let min_n = self.ticks[axis]
            .min_trades
            .trim()
            .parse::<i64>()
            .ok()
            .filter(|n| *n > 0);
        let train_frac = super::super::filter::state::train_frac(self.ticks[axis].train_pct);
        let keep_corridor = self.ticks[axis].keep_corridor;
        let risk = self.ticks[axis].risk_limits();
        let screen_entry = self.ticks[axis].screen_entry;
        // The grids are resolved now, from the ranges as they stand: a range edited while the
        // search runs is the next search's.
        let (grids, set_aside) = self.ticks_search_grids(axis);
        // A floor over the slice the search fits on no point can keep: say so before a run that
        // can only come back empty. Counted on every replayable row: the search then drops the
        // deals the strategies as they stand leave open (`closing::closable_at_base`) and, under
        // the corridor switch, those they come nearer than (`nearer_at_base`), so a floor this
        // lets through can still fail there, and the search says so itself. A tape holds any
        // number of trades, so there the search alone can tell.
        let train_n = train_len(&over_ms, train_frac);
        let past = |n: &i64| axis == TicksAxis::Model && *n > train_n as i64;
        if let Some(n) = min_n.filter(past) {
            let note = t!("analytics.ticks.sugg_floor_sample", n = n, m = train_n);
            self.ticks[axis].refuse_search(note.to_string());
            cx.notify();
            return;
        }
        let handle = SearchHandle::new();
        let started = std::time::Instant::now();
        let size = self.ticks_search_size(axis, only);
        let estimate = size.and_then(|size| self.ticks_search_time(axis, &size, only));
        let cost_key = size.and_then(|size| self.ticks_cost_key(axis, &size, restarts, sample_n));
        // What one restart is counted at, for the bar before the first one finishes.
        let planned = size.map_or(0.0, |size| size.points / restarts.max(1) as f64);
        self.ticks[axis].start_search(
            handle.clone(),
            restarts,
            cost_key.map_or_else(
                || super::estimate::side_by_side(axis, restarts),
                |k| k.parallel,
            ),
            started,
            estimate,
            told(train_n),
            planned,
        );
        self.ticks[axis].sugg_seq = self.ticks[axis].sugg_seq.wrapping_add(1);
        // A typed range the search set aside for the automatic one is said, not swallowed.
        self.ticks[axis].sugg_note = (!set_aside.is_empty()).then(|| {
            t!(
                "analytics.ticks.range_set_aside",
                fields = set_aside.join(", ")
            )
            .to_string()
        });
        let seq = self.ticks[axis].sugg_seq;
        log::info!(
            target: moon_core::diagnostics::TICKS_AXIS_TARGET,
            "[x] ticks search: start #{seq}, {restarts} restart(s) x {max_passes} pass(es) over {sample_n} deal(s) or tape(s), entry {vary_entry}, exit {vary_exit}, {} steps per field, typed ranges set aside {set_aside:?}",
            self.ticks[axis].steps_per_param()
        );
        probe::watch(handle.clone(), restarts, seq);
        self.poll_ticks_search(axis, handle.clone(), seq, cost_key, started, cx);
        let timing_handle = handle.clone();
        self.spawn_latest_db(
            &[axis.search_lane()],
            false,
            cx,
            move || {
                let params = SearchParams {
                    held: &held,
                    defaults: &defaults,
                    kind: &kind,
                    vary_entry,
                    vary_exit,
                    locked: &locked,
                    grids: &grids,
                    restarts,
                    min_n,
                    seed,
                    train_frac,
                    max_passes,
                    model,
                    keep_corridor,
                    risk,
                    screen_entry,
                };
                // The floor holds over the set the search scored: the deals the strategies as
                // they stand leave open, or place nearer the price than the trade did, are cut
                // from it first.
                let (
                    Suggested {
                        result,
                        candidate,
                        searched,
                    },
                    checks,
                    lost,
                ) = run(&fields, &params, &handle);
                let result = result.and_then(|found| {
                    sample_floor(
                        sample_n
                            .saturating_sub(found.stats.left_open)
                            .saturating_sub(found.stats.nearer_corridor),
                    )
                        .map(|()| found)
                });
                // A candidate is laid over В1 only beside a result the sample may be searched for.
                let candidate = candidate.filter(|_| !matches!(result, Err(SearchMiss::TooFew { .. })));
                (result, candidate, searched, checks, lost)
            },
            move |this, (result, candidate, searched, checks, lost), cx| {
                log::info!(
                    target: moon_core::diagnostics::TICKS_AXIS_TARGET,
                    "[x] ticks search: #{seq} answered after {} ms ({}), current #{}",
                    started.elapsed().as_millis(),
                    match &result {
                        Ok(found) => format!(
                            "found {:?}, train_profit={:.4} vs base_profit={:?} vs fact_profit={:.4}, holdout_profit={:?} vs base_profit={:?} vs fact_profit={:?}, holdout_loses {}",
                            found.values,
                            found.train.profit,
                            found.base_train.as_ref().map(|b| b.profit),
                            found.fact_train.profit,
                            found.holdout.as_ref().map(|h| h.profit),
                            found.base_holdout.as_ref().map(|b| b.profit),
                            found.fact_holdout.as_ref().map(|f| f.profit),
                            found.holdout_loses
                        ),
                        Err(miss) => format!("nothing: {miss:?}"),
                    },
                    this.ticks[axis].sugg_seq
                );
                if this.ticks[axis].sugg_seq != seq {
                    return;
                }
                // A Stop that cut restarts short (`finish_search`): the answer lands as a finished
                // run's, and says how much of the run it stands on. Its poller already published
                // the restarts it measured; the cut run's wall time would skew them.
                let stopped = timing_handle.abandoned();
                if !stopped {
                    super::estimate::take_search_cost(cost_key, timing_handle.completed(), restarts, started.elapsed());
                }
                this.ticks[axis].sugg = SuggState::Idle;
                this.ticks[axis].tapes.searched = true;
                // В1 as the search found it: a candidate is laid over this, never over the
                // answer, whose completed values (a `TakeProfit` its `UseTakeProfit` brought) sit
                // outside the searched fields and would stay behind in the candidate's column.
                let before = this.ticks[axis].variant.clone();
                match result {
                    Ok(result) => {
                        // The answer's own В1: what its holdout verdict speaks for
                        // (`current_result`). A candidate laid over В1 below is another point, so
                        // the verdict stays off the column while it holds the candidate.
                        let mut answered = this.ticks[axis].variant.clone();
                        land_answer(&mut answered, &result.searched, &result.values);
                        this.ticks[axis].variant = answered;
                        this.ticks[axis].result_variant = this.ticks[axis].variant_changes();
                        this.ticks[axis].last_seed = Some(result.seed);
                        let (note, _) = stopped_note(
                            stopped,
                            StopOutcome::Found {
                                restarts: result.stats.restarts,
                                requested: result.stats.requested,
                            },
                            candidate.is_some(),
                            this.ticks[axis].sugg_note.take(),
                        );
                        this.ticks[axis].sugg_note = note;
                        this.ticks[axis].land_result(result, checks, lost, judged_on);
                        this.ticks[axis].last_search_elapsed = Some(started.elapsed());
                    }
                    // Why nothing: the floor no point kept — the typed one, or the search's own
                    // half of the training slice (`default_min_n`) —, the corridor none kept, no
                    // point that closed every trade it bought, or nothing at all. The previous
                    // answer's verdict no longer speaks for the column either.
                    Err(miss) => {
                        this.ticks[axis].last_result = None;
                        this.ticks[axis].last_search_elapsed = None;
                        let floor = min_n.unwrap_or_else(|| default_min_n(train_n));
                        let (note, refusal) = stopped_note(
                            stopped,
                            StopOutcome::Missed {
                                too_few: matches!(miss, SearchMiss::TooFew { .. }),
                                note: miss_note(axis, miss, floor),
                                completed: timing_handle.completed(),
                                launched: restarts,
                            },
                            candidate.is_some(),
                            this.ticks[axis].sugg_note.take(),
                        );
                        this.ticks[axis].sugg_note = note;
                        this.ticks[axis].sugg_refusal = match lost {
                            0 => refusal,
                            n => Some(super::summary::lost_text(n)),
                        };
                    }
                }
                // The point that earns more on the deals it closed but leaves some open goes
                // into В1 in place of the answer (LinKvo, 2026-10-07): its values in the cells,
                // and the column scores it like any variant — the trades it closed, "by N of M",
                // the deals it left open and what they make at the tape's end.
                if let Some(candidate) = &candidate {
                    let mut laid = before;
                    land_answer(&mut laid, &searched, &candidate.values);
                    this.ticks[axis].variant = laid;
                }
                if this.ticks[axis].last_result.is_some() || candidate.is_some() {
                    this.ticks[axis].last_pick = Some(this.pick_source_label());
                    this.ticks_reset_variant_inputs(axis);
                    this.ticks_variant_moved(axis, cx);
                    if axis == TicksAxis::Backtest {
                        this.count_found(cx);
                    }
                } else if axis == TicksAxis::Model {
                    // A miss arms nothing, yet a tick changed during the run waits for its end.
                    this.ticks_sync_entry_tape(cx);
                }
                // A strategy write's re-read held back for the run goes through now, unless
                // landing already reloaded above (`ticks_replay_again` consumes it). Its reload
                // asks for the missing rows as it ends, so it stands in for a held station wake.
                if this.ticks[axis].reread_pending {
                    this.reload_axis(axis.mode(), cx);
                } else if this.ticks[axis].station_wake_pending {
                    // A station-tape wake that came during the run was held back so its reload
                    // would not stop the search; the answer has landed, so it goes through now —
                    // unless landing itself restarted the replay above, which drops the flag
                    // (`stop_search`) and asks for the missing rows as that reload ends.
                    this.station_tape_woke(cx);
                }
                // The report moved while the table waited for the search, and nothing above has
                // started its reload.
                let reloading = matches!(
                    this.ticks[axis].data,
                    crate::load_state::LoadState::Loading { .. }
                );
                if this.ticks[axis].dirty && !reloading && this.axis_on_screen(axis) {
                    this.request_axis_if_stale(axis.mode(), cx);
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    /// Repaint the search row while the run it follows goes on, each time its restart count or
    /// its bar moves — nothing else repaints a quiet window, and the bar would stand still for
    /// the whole run. The bar moves in thousandths, so a run repaints about a thousand times
    /// over its length, not at every poll. Publishes restart timing for the next button
    /// estimate. Ends when the run finished or was replaced (`sugg_seq`); closing the window
    /// stops its unobserved search.
    fn poll_ticks_search(
        &self,
        axis: TicksAxis,
        handle: SearchHandle,
        seq: u64,
        cost_key: Option<super::estimate::CostKey>,
        started: std::time::Instant,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            let mut shown = None;
            loop {
                executor.timer(SEARCH_POLL).await;
                let mut running = false;
                let view_gone = cx.update(|cx| {
                    this.update(cx, |this, cx| {
                        // The answer sets the row idle without a new generation.
                        running = this.ticks[axis].sugg_seq == seq
                            && matches!(this.ticks[axis].sugg, SuggState::Running { .. });
                        // A restart runs for minutes: the bar moves with the points the
                        // running ones score, and a search of both groups with its entry points.
                        let done = (
                            handle.completed(),
                            handle.points(),
                            this.ticks[axis].sugg.run_permille(),
                        );
                        if running && shown != Some(done) {
                            if let SuggState::Running { total, .. } = &this.ticks[axis].sugg {
                                super::estimate::take_search_cost(
                                    cost_key,
                                    done.0,
                                    *total,
                                    started.elapsed(),
                                );
                            }
                            shown = Some(done);
                            cx.notify();
                        }
                    })
                    .is_err()
                });
                if view_gone {
                    handle.cancel();
                    return;
                }
                if !running {
                    return;
                }
            }
        })
        .detach();
    }

    /// Stop a running search; what it found so far is kept and lands as its result.
    pub(in crate::analytics::tuner) fn ticks_stop_suggest(
        &mut self,
        axis: TicksAxis,
        cx: &mut Context<Self>,
    ) {
        self.ticks[axis].finish_search();
        cx.notify();
    }

    /// "Make a copy": a new strategy with В1's changes.
    pub(in crate::analytics::tuner) fn ticks_open_copy_dialog(
        &mut self,
        axis: TicksAxis,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.axis_write_ready(axis.kind(), cx) {
            return;
        }
        let targets = self.selected_targets();
        let changes = self.ticks[axis].variant_changes();
        let warns = self.ticks_write_warns(axis, &targets, &changes, cx);
        self.open_copy_with(
            super::super::shared::SaveDialog {
                targets,
                changes,
                warns,
                formula: self.ticks[axis].formula_identity.clone(),
                ..Default::default()
            },
            window,
            cx,
        );
    }

    /// Gather write warnings once when preparing Save, Copy, or an inline confirmation.
    pub(super) fn ticks_write_warns(
        &self,
        axis: TicksAxis,
        targets: &[super::super::shared::SaveTarget],
        changes: &[(String, String)],
        cx: &Context<Self>,
    ) -> Vec<String> {
        let mut warns = match axis {
            TicksAxis::Model => self.ticks_change_warnings(changes, cx),
            // The corridor is the model's reading of a MoonShot; the backtest runs the order.
            TicksAxis::Backtest => Vec::new(),
        };
        warns.extend(self.ticks_unguarded_warning(axis, targets, changes, cx));
        if axis == TicksAxis::Model {
            warns.extend(self.ticks_unmodelled_warns(targets, cx));
        }
        warns.extend(self.ticks_gate_warnings(axis, self.changed_groups(axis, changes)));
        // Save stays available while the card re-replays the same scope (issue #1332); the
        // warnings above are then built over rows not all judged yet, and the consent says so.
        if self.ticks[axis].rows_unjudged() {
            warns.push(t!("analytics.ticks.sum.confirm_unjudged").to_string());
        }
        warns
    }

    /// The honesty lines of a write. A variant whose corridor fields are inverted
    /// (`MShotPriceMin ≥ MShotPrice`, which the search never proposes) is judged on a corridor
    /// the core's fields do not describe; one whose corridor comes nearer the price than a
    /// trade's own — the rule the search keeps under "keep the corridor"
    /// (`search::check_corridors`), asked of В1 as it will be written, typed or found — is
    /// judged on a sample without the spikes such an order would catch, so the dialog says on
    /// how many trades it does. Over the rows the columns and the search replay, each on its
    /// strategy's current values as they take them, so "M" is the column's "by N"; and only
    /// for a variant that moves an Entry field or `MaxModifier`, which caps the corridor too
    /// (`params::moves_entry`) — one that leaves the corridor alone moves nothing a warning
    /// could be about.
    fn ticks_change_warnings(
        &self,
        changes: &[(String, String)],
        cx: &Context<Self>,
    ) -> Vec<String> {
        let moves_entry = changes.iter().any(|(key, _)| params::moves_entry(key));
        let Some(data) = self.ticks.data.data().filter(|_| moves_entry) else {
            return Vec::new();
        };
        let keeps = keeps_fact_stop(changes.iter().map(|(key, _)| key.as_str()));
        let deals: Vec<(
            &moon_core::db::tuner::ticks::Deal,
            Arc<HashMap<String, String>>,
        )> = data
            .replayable()
            .filter(|r| keeps || !r.on_fact_stop())
            .map(|r| {
                let own = data
                    .own
                    .get(&(r.deal.strategy_id, r.deal.core_uid))
                    .cloned()
                    .unwrap_or_default();
                (&r.deal, own)
            })
            .collect();
        let defaults = self.filter_defaults(cx);
        let mut warns = Vec::new();
        let check = check_corridors(
            deals.iter().map(|(deal, own)| (*deal, own.as_ref())),
            &defaults,
            changes,
            super::model_cfg::current(),
        );
        if check.inverted > 0 {
            warns.push(
                t!(
                    "analytics.ticks.inverted_warn",
                    n = check.inverted,
                    m = check.checked
                )
                .to_string(),
            );
        }
        if check.nearer > 0 {
            warns.push(
                t!(
                    "analytics.ticks.closer_warn",
                    n = check.nearer,
                    m = check.checked
                )
                .to_string(),
            );
        }
        warns
    }

    /// The warning of a write that leaves a strategy it lands on with nothing standing to close a
    /// trade — no stop, and no trailing without a take profit: the search refuses such a point
    /// (`search::unguarded_strategies`), a variant typed by hand is said to do so. Over the
    /// write's own targets the axis has read; one it has not is named by
    /// `ticks_unmodelled_warns`.
    fn ticks_unguarded_warning(
        &self,
        axis: TicksAxis,
        targets: &[super::super::shared::SaveTarget],
        changes: &[(String, String)],
        cx: &Context<Self>,
    ) -> Vec<String> {
        let Some(data) = self.ticks[axis].data.data() else {
            return Vec::new();
        };
        let owns: Vec<&HashMap<String, String>> = targets
            .iter()
            .filter_map(|t| data.own.get(&(t.sid, t.core)))
            .map(|o| o.as_ref())
            .collect();
        let n = moon_core::db::tuner::ticks::search::unguarded_strategies(
            owns.iter().copied(),
            &self.filter_defaults(cx),
            data.single_kind().unwrap_or_default(),
            changes,
            axis.settings(),
        );
        if n == 0 {
            return Vec::new();
        }
        vec![t!("analytics.ticks.unguarded_warn", n = n, m = owns.len()).to_string()]
    }
}

impl super::state::TicksState {
    /// Take the reason a search did not start: it is that press's answer.
    pub(super) fn refuse_search(&mut self, note: String) {
        self.sugg_refusal = Some(note.clone());
        self.sugg_note = Some(note);
        self.tapes.searched = true;
    }
}

/// Lay a search's answer over В1 — a search of one field or of every one alike. A searched field
/// is searched anew from the strategies, whatever В1 held for it (LinKvo, 2026-09-25), so its cell
/// takes the answer, or is emptied when the answer leaves it at the strategies' own value. The
/// fields the search left alone keep their cells, and so does every value it completed for a
/// switch it turned on (`search::deps` — `UseTakeProfit` brings its `TakeProfit`) by taking it
/// from the answer, which the search scored and Save must write with it.
///
/// Args:
///     v1: В1's cells.
///     searched: The fields the search varied
///         ([`SearchResult::searched`](moon_core::db::tuner::ticks::search::SearchResult)).
///     values: The answer ([`SearchResult::values`](moon_core::db::tuner::ticks::search::SearchResult)).
fn land_answer(v1: &mut HashMap<String, String>, searched: &[String], values: &[(String, String)]) {
    for key in searched {
        v1.remove(key);
    }
    v1.extend(values.iter().cloned());
}

/// Why a search came back with nothing, as the status band says it; `floor` is the trade floor
/// the run held ([`SearchMiss::Floor`]).
pub(super) fn miss_note(axis: TicksAxis, miss: SearchMiss, floor: i64) -> String {
    match miss {
        SearchMiss::Floor => t!("analytics.ticks.sugg_floor", n = floor).to_string(),
        SearchMiss::TooFew { n } => t!(
            axis.words("analytics.ticks.sugg_too_few"),
            n = n,
            min = MIN_SEARCH_DEALS
        )
        .to_string(),
        SearchMiss::Corridor => t!("analytics.ticks.sugg_corridor").to_string(),
        SearchMiss::UnknownTake => t!("analytics.ticks.sugg_unknown_take").to_string(),
        SearchMiss::Unclosed => t!("analytics.ticks.sugg_unclosed").to_string(),
        SearchMiss::Risk => t!(axis.words("analytics.ticks.sugg_risk")).to_string(),
        SearchMiss::Nothing => t!("analytics.ticks.sugg_none").to_string(),
    }
}

/// Whether a run changing `changed` leaves the fact's own stop standing, so the rows in the sample
/// on that stop alone (`DealRow::on_fact_stop`) may join it (`params::moves_fact_stop`).
fn keeps_fact_stop<'k>(changed: impl IntoIterator<Item = &'k str>) -> bool {
    !changed.into_iter().any(params::moves_fact_stop)
}
