//! The "Strategies" tab of the "Analytics" window — the strategy analysis workspace.
//! The list is always on the left (comparison by ID: trades/WR/profit/avg/PF/best/worst,
//! its own scroll), the modes are buttons in the list header (default — "Filters"):
//! - "Filters" — the threshold tuner on the right (KPI Fact vs v1/v2 + a from/to grid)
//!   SCOPED to the selected strategy, with the field histogram pinned at the bottom;
//! - "Coins" — the coin table UNDER the list, with the "Fact vs picked coins" KPI and the
//!   coin picker on the right.
//!
//! The whole "Strategy tuning" page. This root module keeps the selection state (anchor plus
//! Ctrl/Shift multi-selection) and the mode dispatcher; everything else lives in submodules. Shared by
//! every axis: `list` (the strategy list — filter bar, sort, column selector, table),
//! `columns` + `strat_columns` (the comparison-table descriptors and cells), `kpi` (the
//! "Fact vs variants" matrix), `save` (the write-confirmation dialog), `shared` (`TunerKind`,
//! the write targets and common UI helpers), `shell` (the toolbar and suggestion row). One
//! folder per axis: `filter/` — "By filter", `time/` — "By time", `coins/` — "By coin".

// The page splits three ways: what EVERY axis uses sits here at the root, and each axis owns a
// folder. A helper that only one axis calls belongs in that folder — kept at the root it stops
// being reviewable as shared, and the next axis inherits a dependency nobody chose.

// ————— shared by every axis —————
/// The auto-pick for every strategy of the list: the "Auto" column, its filter and progress.
mod auto_picks;
pub(super) use auto_picks::AutoPicks;
/// Tuning readiness for every strategy of the list: the "Tuning" column, its filter and progress.
mod ready;
pub(super) use ready::ReadyPass;
/// Shared non-wrapping bound headings and narrow variant sections.
mod bounds;
/// Its column descriptors: the metric pool both comparison tables draw from …
mod columns;
/// Shared material-change threshold for completed suggestions.
mod freshness;
/// The "Fact vs variants" KPI matrix, rendered by every axis out of plain `VarStats`.
mod kpi;
/// Shared responsive page and card frames, exercised by headless layout probes.
mod layout;
/// The strategy list — it stands beside all three axes, so it is not any one of them.
mod list;
/// The write-confirmation dialog (assemble → render → execute).
mod save;
/// The axis tag, write targets, and UI helpers shared by all three axes.
mod shared;
/// The common toolbar and suggestion row, dispatched by `TunerKind`.
mod shell;
/// Shared train/holdout metric line.
mod split;
/// … and the subset plus visibility bits that belong to the strategy list itself.
mod strat_columns;
pub(in crate::analytics) use strat_columns::restore_strat_columns;

// ————— one folder per axis —————
/// "By coin": the coin table, its row cache, its loads and its working coin lists.
mod coins;
/// Locale plural-form picker shared with the Summary's period-row toggle (D2).
pub(in crate::analytics) use coins::plural_key;
/// "By filter": the threshold grid, its histogram and its auto-suggestion.
mod filter;
/// "By time": the weekly schedule grid, the hour profile and the sliders.
pub(in crate::analytics) mod ticks;
mod time;

// State types held by `AnalyticsView` (the parent).
pub(super) use coins::picker::CoinListsState;
pub(super) use coins::state::CoinsState;
pub(super) use filter::state::TunerState;
pub(super) use list::{
    Conditions, StratListFilter, VisibleRows, core_names_changed, published_groups,
    restore_strat_sort,
};
pub(super) use ticks::axis::{PerAxis, TicksAxis};
pub(super) use ticks::state::TicksState;
pub(super) use time::state::TimeTunerState;

// Column descriptors of the comparison tables — re-exported so the submodules (`list`) take
// them via the usual `super::…` instead of reaching into `columns` directly. Visibility is
// exactly `tuner`.
pub(in crate::analytics::tuner) use coins::columns::{
    COIN_COLS, COIN_DEFAULT_SORT, COIN_NAME_MIN_W, COIN_ROW_GAP, COIN_ROW_PAD_X, COIN_TICK_W,
};
pub(in crate::analytics::tuner) use columns::{metric_cell, sort_arrow_of, toggle_sort_key};
use gpui::*;
use moon_ui::{MoonPalette, v_flex};
use rust_i18n::t;
pub(in crate::analytics::tuner) use strat_columns::{
    AUTO_MIN_W, AUTO_W, COL_BIT_READY, READY_MIN_W, READY_W, SORT_AUTO, SORT_READY,
};
pub(in crate::analytics::tuner) use strat_columns::{
    COL_BIT_AUTO, COL_BIT_CORE, COL_BIT_KIND, COL_BIT_LASTEDIT, CORE_MIN_W, CORE_W, CORE_W_MAX,
    KIND_MIN_W, KIND_W, LASTEDIT_MIN_W, LASTEDIT_W, METRIC_COLS, SORT_CORE, SORT_KIND,
    SORT_LASTEDIT, SORT_NAME, STRAT_NAME_MIN_W, STRAT_SORT_DEFAULT, metric_bit,
};
/// The default visible-column mask is read by the parent too (`analytics::mod`, when it
/// creates the view).
pub(super) use strat_columns::{STRAT_COLS_ALL, STRAT_COLS_DEFAULT, STRAT_COLS_DEFAULT_COINS};

use super::AnalyticsView;
use super::refresh::RefreshUrgency;
use crate::design;
use crate::load_state::LoadState;
use moon_core::config::layout::StratColsByMode;

/// Parse a strategy-list row key `"strategyid@core_uid"` (the list is split PER CORE)
/// → `(strategyid, Some(core_uid))`. Legacy without a core (`"5"`) → `(5, None)`;
/// a non-numeric key (not a strategy) → `None`.
pub(super) fn parse_strat_key(key: &str) -> Option<(i64, Option<u64>)> {
    match key.split_once('@') {
        Some((sid, core)) => Some((sid.parse().ok()?, core.parse::<u64>().ok())),
        None => Some((key.parse().ok()?, None)),
    }
}

/// Return whether a retained strategy row belongs to a caller-provided core scope.
///
/// Args:
///     key: Retained `strategy@core` row identity.
///     workspace: Admitted core ids, or `None` for an unrestricted scope.
///
/// Returns:
///     `true` when the row may participate in the caller's read or action operation.
fn strategy_selection_visible(key: &str, workspace: Option<&[u64]>) -> bool {
    workspace.is_none_or(|cores| {
        parse_strat_key(key)
            .and_then(|(_, core)| core)
            .is_some_and(|core| cores.contains(&core))
    })
}

/// Right-panel mode of the "Strategy tuning" tab (default — "By filter"):
/// by filter (thresholds), by coin (table), by time (the "hour of day" profile).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StratMode {
    Filters,
    Coins,
    Time,
    /// "Entry/Exit" — the tape replay.
    Ticks,
    /// "Backtest" — the strategy over the recorded tapes.
    Backtest,
}

/// Every axis, for the code that has to touch all of them (seeding the per-axis column masks).
///
/// Another axis added to `StratMode` without a slot in `cols_slot` fails to compile, and
/// without an entry here fails this array's length — so neither can be forgotten silently.
pub(super) const STRAT_MODES: [StratMode; 5] = [
    StratMode::Filters,
    StratMode::Coins,
    StratMode::Time,
    StratMode::Ticks,
    StratMode::Backtest,
];

impl StratMode {
    /// This axis' slot in the persisted per-axis column masks.
    ///
    /// Reading and writing go through the SAME accessor, so an axis cannot end up saving into
    /// one slot and restoring from another.
    pub(super) fn cols_slot(self, m: &mut StratColsByMode) -> &mut u16 {
        match self {
            StratMode::Filters => &mut m.filter,
            StratMode::Coins => &mut m.coins,
            StratMode::Time => &mut m.time,
            // A slot never chosen takes the axis default the moment it is asked for, so the
            // reference handed out is always a real mask.
            StratMode::Ticks => m.ticks.get_or_insert(self.default_cols()),
            StratMode::Backtest => m.backtest.get_or_insert(self.default_cols()),
        }
    }

    /// The tape axis this mode is the page of, if it is one.
    pub(super) fn ticks_axis(self) -> Option<TicksAxis> {
        match self {
            StratMode::Ticks => Some(TicksAxis::Model),
            StratMode::Backtest => Some(TicksAxis::Backtest),
            StratMode::Filters | StratMode::Coins | StratMode::Time => None,
        }
    }

    /// What this axis shows before the user chooses: only "By coin" spends width on the
    /// strategy's coin-list counts, because only there are they the subject.
    pub(super) fn default_cols(self) -> u16 {
        match self {
            StratMode::Coins => STRAT_COLS_DEFAULT_COINS,
            _ => STRAT_COLS_DEFAULT,
        }
    }

    /// Does this axis carry the coin auto-pick (its toolbar filter, Auto column and caption)?
    /// The batch picks coin lists, so only "By coin" is about it.
    pub(super) fn shows_auto(self) -> bool {
        self == StratMode::Coins
    }

    /// The columns this axis actually draws out of a saved mask: the Auto bit is dropped off
    /// "By coin" and the Tuning bit off "Entry/Exit", while the mask itself (the user's saved
    /// choice) stays untouched.
    pub(super) fn drawn_cols(self, mask: u16) -> u16 {
        let mut mask = mask;
        if !self.shows_auto() {
            mask &= !COL_BIT_AUTO;
        }
        if !self.shows_ready() {
            mask &= !COL_BIT_READY;
        }
        mask
    }

    /// Does this axis carry the tuning readiness (its toolbar filter, "Tuning" column and
    /// caption)? Readiness is the Entry/Exit search's, so only "Entry/Exit" is about it.
    pub(super) fn shows_ready(self) -> bool {
        self == StratMode::Ticks
    }
}

/// The id the "Backtest" page draws under, so that its scrolls and focus are not the ones of
/// "Entry/Exit", whose elements it shares.
const BACKTEST_PAGE_ID: &str = "an-axis-backtest";

impl AnalyticsView {
    /// Open the singleton Report window with this exact strategy and current Analytics filters.
    ///
    /// Args:
    ///     key: Strategy row key in `strategyid@core_uid` form.
    ///     name: Display name retained by the Report selector.
    ///     window: Analytics owner window.
    ///     cx: Analytics context used to open or retarget the Report window.
    ///
    /// Returns:
    ///     Nothing; malformed legacy keys are ignored.
    fn open_strategy_report(
        &self,
        key: &str,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((strategy_id, Some(core_uid))) = parse_strat_key(key) else {
            return;
        };
        let query = self.tuner_query_all();
        let workspace_group = self
            .backend
            .read(cx)
            .singleton_workspace()
            .map(|workspace| workspace.group);
        if !self
            .backend
            .read(cx)
            .workspace_action_allows_core(workspace_group.as_deref(), core_uid)
        {
            return;
        }
        let (date_from, date_to) = list::inclusive_report_bounds(query.from, query.to);
        let owner_display = window.display(cx).map(|display| display.id());
        crate::panels::open_scoped_report(
            self.backend.clone(),
            crate::panels::ReportScope {
                subject: crate::panels::ReportScopeSubject::Strategy {
                    key: moon_core::db::ReportStrategyKey {
                        core_uid,
                        strategy_id,
                    },
                    name,
                },
                date_from,
                date_to,
                side: query.side,
                emulator: query.emulator,
            },
            Some(window.window_handle()),
            owner_display,
            cx,
        );
    }

    /// Resolve an exact live strategy target from a row key.
    ///
    /// Args:
    ///     key: Strategy row key in `strategyid@core_uid` form.
    ///     cx: Application context used to read the live store.
    ///
    /// Returns:
    ///     Exact `(core_uid, unsigned strategy id)` when the non-manual row is live.
    fn live_strategy_target(&self, key: &str, cx: &App) -> Option<(u64, u64)> {
        let Some((strategy_id, Some(core_uid))) = parse_strat_key(key) else {
            return None;
        };
        if strategy_id == 0 {
            return None;
        }
        let live_id = strategy_id as u64;
        self.backend
            .read(cx)
            .session
            .store()
            .core(core_uid)
            .is_some_and(|core| {
                core.strategies
                    .iter()
                    .any(|strategy| strategy.id == live_id)
            })
            .then_some((core_uid, live_id))
    }

    /// Open Strategies on an exact live pair, rechecking liveness at click time.
    ///
    /// Args:
    ///     key: Strategy row key in `strategyid@core_uid` form.
    ///     window: Analytics owner window.
    ///     cx: Analytics context used to navigate.
    ///
    /// Returns:
    ///     Nothing; stale, manual, and malformed targets are ignored.
    fn open_live_strategy(&self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((core_uid, strategy_id)) = self.live_strategy_target(key, cx) else {
            return;
        };
        let workspace_group = self
            .backend
            .read(cx)
            .singleton_workspace()
            .map(|workspace| workspace.group);
        let owner_display = window.display(cx).map(|display| display.id());
        crate::strategies::open_goto(
            self.backend.clone(),
            core_uid,
            strategy_id,
            workspace_group,
            Some(window.window_handle()),
            owner_display,
            cx,
        );
    }

    /// Change the selected strategy: detail + tuner scope.
    ///
    /// Args:
    ///     sel: New anchor strategy key and display name, or `None` for all strategies.
    ///     cx: GPUI context used to start replacement axis reads and repaint.
    fn set_sel_strategy(&mut self, sel: Option<(String, String)>, cx: &mut Context<Self>) {
        self.cancel_axis_reads();
        self.sel_strategy = sel;
        // The tuner/profile scope changed — the old computations (suggest included) are wrong.
        self.tuner.invalidate();
        // The "By time" schedule grid is PER strategy: reset it so the previous strategy's
        // v1 does not leak onto the new one (otherwise Save would write foreign values).
        self.time_tuner.reset_grid();
        self.time_tuner.invalidate();
        // The coin lists were edited against the PREVIOUS strategy; carried over they would
        // read as "this strategy's coins". `invalidate` retires them along with the numbers.
        self.coins.invalidate();
        self.ticks.invalidate();
        self.coin_lists.invalidate();
        self.reload_axis(self.strat_mode, cx);
        cx.notify();
    }

    /// All currently selected strategies as write targets: the anchor first, then the
    /// Additional Ctrl- or Shift-selected targets. Each key `strategyid@core_uid` maps to
    /// `(sid, core, name)`.
    ///
    /// Gated by the ACTION authority, so it never offers a core the focused Auto group may not
    /// write to. Read and display callers use [`Self::visible_targets`] with
    /// [`Self::read_core_ids`] instead — the two answers differ on Auto+Overview, where the
    /// unpinned core filter can put an out-of-group row on screen.
    ///
    /// Returns:
    ///     Action-authorized targets only; refused retained rows are omitted without mutation.
    fn selected_targets(&self) -> Vec<shared::SaveTarget> {
        self.targets_visible_in(self.action_core_ids())
    }

    /// Walk the retained selection ONCE, anchor first, keeping the rows one core scope admits.
    ///
    /// The borrowing form is the one every caller is built on, because most of them want a count
    /// or a `(sid, core)` pair rather than an owned target: the page's card titles and both
    /// multi-selection predicates run on the render path, where materializing a `SaveTarget` per
    /// selected row — each cloning its name — would allocate once per frame and throw it away.
    ///
    /// Args:
    ///     workspace: Core ids the caller admits, or `None` to admit every selected row.
    ///
    /// Returns:
    ///     Anchor-first `(sid, core, name)` for the passing rows, borrowing the retained selection.
    fn visible_targets<'a>(
        &'a self,
        workspace: Option<&'a [u64]>,
    ) -> impl Iterator<Item = (i64, Option<u64>, &'a str)> + 'a {
        self.sel_strategy
            .iter()
            .chain(self.sel_extra.iter())
            .filter(move |(key, _)| strategy_selection_visible(key, workspace))
            .filter_map(|(key, name)| {
                parse_strat_key(key).map(|(sid, core)| (sid, core, name.as_str()))
            })
    }

    /// How many selected rows one core scope admits, without building a target for any of them.
    fn visible_target_count(&self, workspace: Option<&[u64]>) -> usize {
        self.visible_targets(workspace).count()
    }

    /// The read-visible selected rows as strategy-list row keys (`strategyid@core_uid`) — the
    /// same rows [`Self::visible_target_keys`] scopes a read to, in the shape the "Tuning"
    /// column keys its counts by.
    fn selected_row_keys(&self) -> std::collections::HashSet<String> {
        let workspace = self.read_core_ids();
        self.sel_strategy
            .iter()
            .chain(self.sel_extra.iter())
            .filter(|(key, _)| strategy_selection_visible(key, workspace))
            .filter(|(key, _)| parse_strat_key(key).is_some())
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// The passing rows as bare query identities — the shape both scoped reads need.
    fn visible_target_keys(&self, workspace: Option<&[u64]>) -> Vec<(i64, Option<u64>)> {
        self.visible_targets(workspace)
            .map(|(sid, core, _)| (sid, core))
            .collect()
    }

    /// Resolve the retained selection against one concrete core scope, with owned names.
    ///
    /// Args:
    ///     workspace: Core ids the caller admits, or `None` to admit every selected row.
    ///
    /// Returns:
    ///     Anchor-first targets whose cores pass, leaving the retained selection untouched.
    fn targets_visible_in(&self, workspace: Option<&[u64]>) -> Vec<shared::SaveTarget> {
        self.visible_targets(workspace)
            .map(|(sid, core, name)| shared::SaveTarget {
                sid,
                core,
                name: name.to_string(),
            })
            .collect()
    }

    /// Return action-authorized selected row keys without changing retained selection state.
    ///
    /// Returns:
    ///     Retained anchor and extra keys whose cores the action authority admits.
    pub(in crate::analytics) fn effective_strategy_selection(&self) -> Vec<String> {
        // Deliberately NOT derived from `visible_targets`: this keeps a key `parse_strat_key`
        // rejects, so an unparseable retained row still counts as present and cannot make the
        // observer read the selection as having silently changed.
        let workspace = self.action_core_ids();
        self.sel_strategy
            .iter()
            .chain(self.sel_extra.iter())
            .filter(|(key, _)| strategy_selection_visible(key, workspace))
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// Retire tuner state whose retained selection became hidden by an Auto workspace change.
    ///
    /// Returns:
    ///     Nothing; retained selection fields remain untouched for Classic restoration.
    pub(in crate::analytics) fn reconcile_workspace_strategy_scope(&mut self) {
        self.cancel_axis_reads();
        self.tuner.invalidate();
        self.time_tuner.reset_grid();
        self.time_tuner.invalidate();
        self.coins.invalidate();
        self.ticks.invalidate();
        self.coin_lists.invalidate();
        self.write_error = None;
    }

    /// Shared filters over the Strategies period WITHOUT the selected strategy scope.
    ///
    /// Hidden search completions and debounced reads still belong to this page when Summary
    /// or Calendar is visible; the active page's period must never change their population.
    pub(in crate::analytics::tuner) fn tuner_query_all(&self) -> moon_core::db::analytics::Query {
        self.query_for(self.strat_period)
    }

    /// Observation channel only (`MOON_ANALYTICS_PROBE=select`): adopt the first strategy
    /// that actually carries a coin list, so the "By coin" panels can be read in their
    /// loaded state without a human clicking a row. Never called in a normal run.
    ///
    /// Goes through `set_sel_strategy` rather than assigning the field, so the probe drives
    /// the SAME path a click does — a shortcut here would observe a state the app cannot
    /// otherwise reach.
    /// Returns whether it adopted one, so the caller can skip its own reload: adopting a
    /// strategy starts that pass already, and running both leaves two full scans racing.
    pub(super) fn probe_select_first(&mut self, cx: &mut Context<Self>) -> bool {
        if self.sel_strategy.is_some() {
            return false;
        }
        // The search probe (`ticks/variants/probe.rs`) observes the Entry/Exit axis.
        if std::env::var("MOON_TUNER_SEARCH_PROBE").is_ok_and(|v| v.starts_with("search")) {
            self.strat_mode = StratMode::Ticks;
        }
        // Addressed by the row KEY — `strategyid@core_uid`, the identity the whole page uses
        // — not by name: a name is a label, and the same one routinely sits on several cores
        // with entirely different lists, so naming one picks whichever copy comes first.
        // A bare `strategyid` is accepted too and takes the first core carrying it.
        let spec = super::probe_select_spec().unwrap_or("");
        // `select:K1,K2,…` — the first key is the anchor, the rest join it as a Ctrl-click would.
        let mut keys = spec.split(',');
        let want = keys.next().unwrap_or("");
        let extras: Vec<(String, String)> = self
            .strategy_data
            .data()
            .map(|d| {
                // Each by its key, or its bare id on the first core carrying it, as the anchor.
                keys.filter_map(|k| {
                    d.strategies.iter().find(|g| g.key == k).or_else(|| {
                        d.strategies
                            .iter()
                            .find(|g| g.key.split('@').next() == Some(k))
                    })
                })
                .map(|g| (g.key.clone(), g.name.clone()))
                .collect()
            })
            .unwrap_or_default();
        let pick = self.strategy_data.data().and_then(|d| {
            if want.is_empty() {
                // Nothing addressed: take the BIGGEST blacklist, since the unnamed form
                // exists to exercise the field's ordering and shading at once, and a
                // strategy holding one coin observes neither.
                d.strategies
                    .iter()
                    .filter(|g| g.bl > 0)
                    .max_by_key(|g| g.bl)
            } else {
                // The exact key first; failing that, the strategy id on any core. Taken as
                // asked, empty list included — putting the "this list is empty" state on
                // screen is one of the reasons to address a specific strategy.
                d.strategies.iter().find(|g| g.key == want).or_else(|| {
                    d.strategies
                        .iter()
                        .find(|g| g.key.split('@').next() == Some(want))
                })
            }
            .map(|g| (g.key.clone(), g.name.clone()))
        });
        match pick {
            Some(sel) => {
                self.sel_extra = extras;
                self.set_sel_strategy(Some(sel), cx);
                true
            }
            None => false,
        }
    }

    /// Whether any Ctrl- or Shift-selected strategies extend the anchor selection.
    pub(super) fn is_multi(&self) -> bool {
        self.visible_target_count(self.read_core_ids()) > 1
    }

    /// Label for "what these numbers cover", used by every card title on the page.
    ///
    /// The numbers are computed over the whole read-visible selection (`tuner_query`), so naming
    /// the anchor while several rows are highlighted would assert one strategy over N strategies'
    /// figures — a count is the only honest label there.
    pub(super) fn scope_label(&self) -> String {
        // One pass, and the only allocation is the label itself: this runs on every card title of
        // the page, and every name past the first is never read.
        let mut visible = self.visible_targets(self.read_core_ids());
        let Some((_, _, first)) = visible.next() else {
            return t!("analytics.strat.scope_all").to_string();
        };
        match visible.count() {
            0 => first.to_string(),
            rest => t!("analytics.strat.scope_many", n = rest + 1).to_string(),
        }
    }

    /// THE rule for every "in strategy" / "now" current-value display: a per-strategy current
    /// value is meaningful only when exactly ONE read-visible strategy is selected. With several
    /// selected each has its own value, so this returns `None` and callers render a neutral
    /// "varies" / blank instead of the anchor's (which would misrepresent the rest). Both tuning
    /// axes and the save dialog go through this so the behavior can't drift between them.
    pub(super) fn current_if_single<T>(&self, value: T) -> Option<T> {
        (self.visible_target_count(self.read_core_ids()) == 1).then_some(value)
    }

    /// The SET of selected strategies changed while the anchor stayed put. Every number on the
    /// page — the KPI matrix, histogram, and time profile — is computed over that set by
    /// `tuner_query`, so Ctrl toggles and Shift range replacements make all of it stale.
    ///
    /// Deliberately NOT `set_sel_strategy`: that resets the schedule grid, and multi-select
    /// exists precisely to tune values once and write them to many strategies. The anchor's
    /// own coin detail does not change either.
    ///
    /// Args:
    ///     cx: GPUI context used to start replacement axis reads and repaint.
    fn selection_scope_changed(&mut self, cx: &mut Context<Self>) {
        self.cancel_axis_reads();
        self.tuner.invalidate();
        self.time_tuner.invalidate();
        // The coin table's numbers AND its lists are scoped to the whole selection, so
        // adding or removing a strategy retires both — including any unsaved tick, whose
        // baseline (the union of the selected strategies' saved lists) just changed.
        self.coins.invalidate();
        self.ticks.invalidate();
        self.coin_lists.invalidate();
        // The write banner speaks about an edit that was kept for a retry. `invalidate` has
        // just thrown that edit away with the scope it belonged to, so the banner would go on
        // promising something recoverable that no longer exists.
        self.write_error = None;
        self.reload_axis(self.strat_mode, cx);
        cx.notify();
    }

    /// Plain click: single-select this row (clear the multi-set). Clicking the current anchor
    /// collapses a multi-select to just that anchor WITHOUT re-scoping (keeps its tuned v1);
    /// clicking the sole current selection clears it (toggle off).
    fn select_single(&mut self, key: String, name: String, cx: &mut Context<Self>) {
        let is_anchor = self.sel_strategy.as_ref().is_some_and(|(k, _)| *k == key);
        if is_anchor {
            if self.sel_extra.is_empty() {
                self.set_sel_strategy(None, cx); // sole selection → toggle off
            } else {
                // Anchor unchanged: drop the extras only, so set_sel_strategy's scope reset
                // (which wipes the tuned schedule) does not fire. The scope still NARROWED
                // from N strategies to one, so the numbers have to be recomputed.
                self.sel_extra.clear();
                self.selection_scope_changed(cx);
            }
        } else {
            self.sel_extra.clear();
            self.set_sel_strategy(Some((key, name)), cx);
        }
    }

    /// Ensure a strategy opened by double-click remains visibly selected behind its Report.
    ///
    /// Native double-click delivery includes an initial single click, which can toggle the sole
    /// anchor off. Existing anchor or extra membership is left untouched; only an absent clicked
    /// row becomes the sole anchor.
    ///
    /// Args:
    ///     key: Exact strategy/core key opened by the double-click.
    ///     name: Display label retained with a restored anchor.
    ///     cx: Analytics context used to refresh a changed scope.
    ///
    /// Returns:
    ///     Nothing; selection changes only when the clicked row is currently absent.
    fn select_for_report(&mut self, key: &str, name: &str, cx: &mut Context<Self>) {
        let selected = self
            .sel_strategy
            .as_ref()
            .is_some_and(|(selected_key, _)| selected_key == key)
            || self
                .sel_extra
                .iter()
                .any(|(selected_key, _)| selected_key == key);
        if !selected {
            self.sel_extra.clear();
            self.set_sel_strategy(Some((key.to_string(), name.to_string())), cx);
        }
    }

    /// Ctrl click: toggle this row in/out of the multi-set. The anchor (`sel_strategy`) drives
    /// detail, while the anchor and extras form the read scope and the action-authorized bulk
    /// targets. Removing the anchor promotes the first extra, or clears the whole selection.
    fn toggle_multi(&mut self, key: String, name: String, cx: &mut Context<Self>) {
        match &self.sel_strategy {
            None => {
                self.set_sel_strategy(Some((key, name)), cx);
                return;
            }
            Some((ak, _)) if *ak == key => {
                if self.sel_extra.is_empty() {
                    self.set_sel_strategy(None, cx);
                } else {
                    let (nk, nn) = self.sel_extra.remove(0);
                    self.set_sel_strategy(Some((nk, nn)), cx);
                }
                return;
            }
            _ => {}
        }
        if let Some(pos) = self.sel_extra.iter().position(|(k, _)| *k == key) {
            self.sel_extra.remove(pos);
        } else {
            self.sel_extra.push((key, name));
        }
        // The selected SET just changed — recompute over it, or the page would keep showing
        // the previous set's numbers under the new highlight.
        self.selection_scope_changed(cx);
    }

    /// Shift click: hold every drawn row between the anchor and this one.
    ///
    /// The anchor is `sel_strategy` itself, and Shift deliberately does NOT move it — the same
    /// rule Ctrl-click follows. The tuner has exactly one visible anchor (the amber row) and it
    /// drives scope/suggest/detail/KPI; a second, invisible range anchor would let the range
    /// origin and the highlighted row disagree with nothing on screen to explain it.
    ///
    /// The range REPLACES the extras rather than adding to them, and a click that resolves to the
    /// extras already held returns without touching anything: `selection_scope_changed` retires
    /// every axis and starts fresh reads, which is far too expensive to run for no change.
    ///
    /// With no anchor, or a row the drawn order does not hold, this falls back to a plain
    /// single-select — the row the user actually clicked is never lost to a modifier that had
    /// nothing to span. A drawn order that is momentarily EMPTY is the one case that does
    /// nothing at all, because there the fallback would be destructive; see `range_extras`.
    ///
    /// Args:
    ///     key: Row key that was shift-clicked.
    ///     name: Its display name, already through `strat_display`.
    ///     cx: GPUI context used to start replacement axis reads and repaint.
    fn select_range(&mut self, key: String, name: String, cx: &mut Context<Self>) {
        // The drawn order is read out in full before the mutation below, so no borrow into
        // `strategy_data` is alive while `self` is mutated.
        let order = self
            .strategy_data
            .data()
            .map(|d| list::drawn_order(&d.strategies, self.visible_indices()))
            .unwrap_or_default();
        let anchor = self.sel_strategy.as_ref().map(|(k, _)| k.as_str());
        let outcome = list::range_extras(anchor, &key, &order);
        match outcome {
            list::RangeOutcome::Extras(extras) if extras != self.sel_extra => {
                self.sel_extra = extras;
                self.selection_scope_changed(cx);
            }
            // Already holding exactly this span, or the order is momentarily unknown — see
            // `range_extras`. Doing nothing beats collapsing the selection the user was
            // extending, and beats re-running every axis read for an unchanged set.
            list::RangeOutcome::Extras(_) | list::RangeOutcome::Ignore => {}
            list::RangeOutcome::SingleSelect => self.select_single(key, name, cx),
        }
    }

    /// Stop the hidden axis' reads and the list's readiness pass on both mode and tab changes.
    pub(in crate::analytics) fn retire_hidden_tuner_reads(&mut self) {
        if self.strat_mode.shows_ready() {
            self.ready.leave_axis(&mut self.latest_reads);
        }
        if self.strat_mode.shows_auto() {
            self.auto_picks.cancel_pending(&mut self.latest_reads);
        }
        retire_hidden_axis_reads(
            self.strat_mode,
            &mut self.latest_reads,
            &mut self.tuner,
            &mut self.time_tuner,
            &mut self.coins,
            &mut self.coin_lists,
            &mut self.ticks,
        );
    }

    /// Change strategy mode and refresh the entered axis' data when it is stale.
    fn set_strat_mode(&mut self, mode: StratMode, cx: &mut Context<Self>) {
        if self.strat_mode == mode {
            return;
        }
        self.retire_hidden_tuner_reads();
        self.turn_from_big_chart(mode);
        self.strat_mode = mode;
        self.backend.update(cx, |backend, _| {
            backend.ui_session.analytics.strat_mode = mode;
        });
        self.request_axis_if_stale(mode, cx);
        cx.notify();
    }

    /// Render every axis through the shared page; coin batch settings need no selected row.
    pub(super) fn strategies_tab(
        &mut self,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mode = self.strat_mode;
        if self.is_managing() {
            let page = window.with_id(BACKTEST_PAGE_ID, |window| self.manage_page(p, window, cx));
            return self.tab_frame(page, p, cx);
        }
        let list = self.strat_list_card(p, window, cx);
        let bottom = match mode {
            StratMode::Filters => self.hist_card(p, cx),
            StratMode::Time => self.time_heatmap(p, cx),
            StratMode::Coins => self.coins_card(p, window, cx),
            StratMode::Ticks => self.ticks_card(p, window, cx),
            StratMode::Backtest => self.tapes_card(p, window, cx),
        };
        let narrow = layout::is_narrow(self.tuner_host_width, cx);
        let is_big = self.has_big_chart();
        let under = (mode == StratMode::Backtest).then(|| self.tapes_hours(p, cx));
        let pane = mode
            .ticks_axis()
            .filter(|&axis| self.ticks[axis].trade.open);
        let pane = pane.map(|axis| match axis {
            TicksAxis::Model => self.ticks_trade_pane(p, cx),
            TicksAxis::Backtest => self.tapes_pane(p, cx),
        });
        let rail = self.side_rail(p, cx);
        let side = (!self.side_collapsed).then(|| {
            let selected = self.visible_target_count(self.read_core_ids()) > 0;
            let loading = match mode {
                StratMode::Filters => {
                    matches!(self.tuner.stats, LoadState::Loading { stale: None })
                }
                StratMode::Time => {
                    matches!(self.time_tuner.stats, LoadState::Loading { stale: None })
                }
                StratMode::Coins => matches!(self.coins.stats, LoadState::Loading { stale: None }),
                StratMode::Ticks => matches!(self.ticks.data, LoadState::Loading { stale: None }),
                StratMode::Backtest => matches!(
                    self.ticks[TicksAxis::Backtest].data,
                    LoadState::Loading { stale: None }
                ),
            };
            let coin_settings = mode == StratMode::Coins && !selected;
            if !coin_settings
                && (loading || matches!(self.strategy_data, super::ProfitLoadState::Loading))
            {
                return self.tuner_empty_side(true, p, cx);
            }
            if !selected && mode != StratMode::Coins {
                return self.tuner_empty_side(false, p, cx);
            }
            let (kpi, params) = match mode {
                StratMode::Filters => (self.kpi_matrix(p, cx), self.fields_grid(p, window, cx)),
                StratMode::Time => (self.time_kpi(p, cx), self.time_grid(p, window, cx)),
                StratMode::Coins => {
                    let auto = self.coins_auto_card(p, window, cx);
                    let lists = self.coins_lists_card(p, window, cx);
                    let body = v_flex()
                        .w_full()
                        .child(self.shell_toolbar(
                            shared::TunerKind::Coins,
                            t!("analytics.tuner.fields_title").to_string(),
                            cx,
                        ))
                        .child(auto)
                        .into_any_element();
                    (
                        self.coins_kpi(p, cx),
                        layout::parameters(body, lists, p, window, cx),
                    )
                }
                StratMode::Ticks => {
                    let width = layout::side_width(self.tuner_host_width, cx);
                    let grid = self.ticks_grid(TicksAxis::Model, width, p, window, cx);
                    (self.ticks_kpi(p, cx), grid)
                }
                // The parameters' scroll is keyed while the card is built, before the page's id.
                StratMode::Backtest => window.with_id(BACKTEST_PAGE_ID, |window| {
                    let width = layout::side_width(self.tuner_host_width, cx);
                    let grid = self.ticks_grid(TicksAxis::Backtest, width, p, window, cx);
                    (self.tapes_kpi(p, cx), grid)
                }),
            };
            if is_big {
                let gap = layout::gap(cx);
                let head = v_flex().w_full().gap(gap).child(kpi).child(params);
                return head.into_any_element();
            }
            layout::side(kpi, params, cx)
        });
        let lay = |window: &mut Window, cx: &mut Context<Self>| match (under, pane) {
            (Some(under), Some(chart)) if is_big => {
                let page = layout::BigPage {
                    list,
                    rail,
                    side,
                    coins: bottom,
                    under,
                    coins_w: self.tapes_width(cx),
                    are_coins_folded: self.are_tapes_folded(),
                    chart,
                };
                layout::big_page(page, narrow, window, cx)
            }
            (under, pane) => {
                let stack_h = if mode == StratMode::Backtest && pane.is_some() {
                    layout::STACK_LISTS_CHART_H
                } else {
                    layout::STACK_LISTS_H
                };
                let fold = mode.ticks_axis();
                let left = v_flex()
                    .debug_selector(|| "tuner-left".into())
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .min_h_0()
                    .gap(design::ui_px(cx, 8.0))
                    .child(list)
                    .child(bottom)
                    .children(under)
                    .children(fold.map(|axis| self.ticks_trade_rail(axis, p, cx)))
                    .children(pane)
                    .into_any_element();
                layout::page(left, stack_h, rail, side, narrow, window, cx)
            }
        };
        // The scrolls are kept under the page's own id, as its elements are.
        let main = if mode == StratMode::Backtest {
            window.with_id(BACKTEST_PAGE_ID, |window| lay(window, cx))
        } else {
            lay(window, cx)
        };
        self.tab_frame(main, p, cx)
    }

    /// What stands around the cards of whichever axis is on screen: the measured width, the dialogs, and
    /// the drop of files.
    fn tab_frame(
        &mut self,
        main: AnyElement,
        p: MoonPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mode = self.strat_mode;
        let view = cx.entity().downgrade();
        let dialog = self.save_dialog_overlay(p, cx);
        let drag = (mode == StratMode::Time)
            .then(|| self.slider_drag_overlay(cx))
            .flatten();
        let page = div()
            .relative()
            .size_full()
            .child(
                canvas(
                    move |bounds, _, app| {
                        let width = f32::from(bounds.size.width);
                        let _ = view.update(app, |this, cx| {
                            if (this.tuner_host_width - width).abs() > 1.0 {
                                let was = layout::is_narrow(this.tuner_host_width, cx);
                                let narrow = layout::is_narrow(width, cx);
                                if was != narrow {
                                    this.refold_big_coins(narrow);
                                }
                                this.tuner_host_width = width;
                                cx.notify();
                            }
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(main)
            .children(dialog)
            .children(drag);
        // The two tape axes share their parameters, which draw under one set of element ids. Under
        // an id of its own the second page keeps its own scroll and focus.
        if mode == StratMode::Backtest {
            self.takes_files(page.id(BACKTEST_PAGE_ID), p, cx)
        } else {
            page.into_any_element()
        }
    }
}

impl AnalyticsView {
    /// Block only the initial strategy-list read; axis cards own subsequent loading states.
    pub(in crate::analytics::tuner) fn axis_read_overlay(&self, requested: bool) -> bool {
        requested && self.strategy_data.data().is_none()
    }

    /// Require a settled current baseline before preparing a new Save or Copy payload.
    ///
    /// Stale results remain useful on screen while cards refresh, but must not supply a
    /// previous strategy's thresholds or coin lists to a write after selection changes.
    ///
    /// "Entry/Exit" is judged by scope, not by report freshness: its write sends the variant's
    /// own values, so a report that moved under the same selection does not hold it back — on a
    /// strategy that keeps trading, no reload ever ended on the generation it started with and
    /// the buttons never lit (issue #1332). The other axes still wait for a settled read.
    /// Coins waits for current per-coin stats, but not its display-only KPI matrix: a local
    /// list edit re-arms that matrix before the same click requests the Save dialog.
    pub(in crate::analytics::tuner) fn axis_write_ready(&self, kind: shared::TunerKind) -> bool {
        if self.strategy_data.data().is_none() {
            return false;
        }
        match kind {
            shared::TunerKind::Ticks(axis) => self.ticks[axis].write_scope_settled(),
            _ if self.strategy_dirty => false,
            shared::TunerKind::Filter => fresh_tuner_data(&self.tuner.stats, self.tuner.dirty),
            shared::TunerKind::Time => {
                fresh_tuner_data(&self.time_tuner.stats, self.time_tuner.dirty)
            }
            shared::TunerKind::Coins => coins_write_ready(&self.coins),
        }
    }

    /// Fully reload one axis' data — the dispatch every scope change (selection, filters,
    /// period) goes through, so the "which reloads belong to which axis" list exists once.
    ///
    /// Exhaustive on purpose — no wildcard. A fourth axis must fail to compile here
    /// instead of silently reloading the filter tuner's data under its own name.
    pub(super) fn reload_axis(&mut self, mode: StratMode, cx: &mut Context<Self>) {
        match mode {
            StratMode::Filters => {
                self.reload_filter_axis(cx);
            }
            StratMode::Time => self.reload_time(cx),
            StratMode::Coins => self.reload_coins(cx),
            StratMode::Ticks => self.reload_ticks(cx),
            StratMode::Backtest => self.reload_tapes(cx),
        }
    }

    /// Reload a report-stale axis without overlapping its full-history scans.
    ///
    /// Args:
    ///     mode: Visible tuning axis to refresh.
    ///     show_overlay: Whether queued user work requires blocking progress feedback.
    ///     cx: GPUI context used to execute the serialized reads.
    pub(super) fn reload_axis_after_report(
        &mut self,
        mode: StratMode,
        show_overlay: bool,
        cx: &mut Context<Self>,
    ) {
        match mode {
            StratMode::Filters => self.reload_tuner_after_report(show_overlay, cx),
            StratMode::Time => self.reload_time_after_report(show_overlay, cx),
            StratMode::Coins => self.reload_coins_after_report(show_overlay, cx),
            StratMode::Ticks => self.reload_ticks_after_report(show_overlay, cx),
            StratMode::Backtest => self.reload_tapes_after_report(cx),
        }
    }

    /// Return whether one tuning axis is stale for the current report and user scope.
    ///
    /// Args:
    ///     mode: Tuning axis whose cached state should be inspected.
    ///
    /// Returns:
    ///     `true` when entering the axis must trigger a recomputation.
    pub(super) fn axis_needs_reload(&self, mode: StratMode) -> bool {
        match mode {
            StratMode::Filters => self.tuner.needs_reload(),
            StratMode::Time => self.time_tuner.needs_reload(),
            StratMode::Coins => self.coins.needs_reload(),
            StratMode::Ticks => self.ticks.needs_reload(),
            StratMode::Backtest => self.ticks[TicksAxis::Backtest].needs_reload(),
        }
    }

    /// Queue a stale tab-entry axis behind any Analytics database work already in flight.
    ///
    /// Args:
    ///     mode: Newly visible tuning axis.
    ///     cx: GPUI context used to arm the shared report refresh gate.
    pub(super) fn request_axis_if_stale(&mut self, mode: StratMode, cx: &mut Context<Self>) {
        if self.axis_needs_reload(mode) {
            self.report_busy_retries.reset();
            self.request_report_refresh(RefreshUrgency::User, true, cx);
        }
    }

    /// Reload the data of the ACTIVE tuning axis after WRITING to a strategy — refresh
    /// its chips/KPI. Deliberately NOT `reload_axis`: a write changes no past trades, so
    /// the filter histogram (a distribution over them) is left alone.
    pub(super) fn reload_active_tuner(&mut self, cx: &mut Context<Self>) {
        // Only a save reaches here: the strategies' lists may have moved, so the batch
        // auto-pick reruns against them.
        self.auto_picks.lists_changed();
        match self.strat_mode {
            StratMode::Filters => self.reload_tuner(cx),
            StratMode::Time => self.reload_time(cx),
            StratMode::Coins => self.reload_coins(cx),
            // A running Entry/Exit search outlives the write: the re-read waits for it.
            StratMode::Ticks => self.reload_ticks_after_write(cx),
            StratMode::Backtest => self.reload_tapes(cx),
        }
        // The other tape axis shows the same strategies' values: it owes a re-read too, when it is
        // next on screen.
        if let Some(axis) = self.strat_mode.ticks_axis() {
            self.ticks[axis.other()].dirty = true;
        }
    }
}

/// Renderable stale data is insufficient authority for a new write while a read is pending.
fn fresh_tuner_data<T>(state: &crate::load_state::LoadState<T>, dirty: bool) -> bool {
    !dirty && matches!(state, crate::load_state::LoadState::Ready(_))
}

/// Check the Coins baseline independently of the window and its shared strategy-list guard.
fn coins_write_ready(coins: &CoinsState) -> bool {
    fresh_tuner_data(&coins.stats, coins.dirty)
}

/// Retire only ordinary reads of the axis being left, preserving its edits and explicit jobs.
///
/// Cancellation leaves `db_ops` charged until the worker acknowledges it. The selected axis is
/// queued through the shared refresh gate, and a rapid return still owes every retired result.
/// Generations must move before an interrupted worker can publish its classified read failure.
fn retire_hidden_axis_reads(
    mode: StratMode,
    reads: &mut super::bg::LatestReads,
    tuner: &mut TunerState,
    time: &mut TimeTunerState,
    coins: &mut CoinsState,
    lists: &mut CoinListsState,
    ticks: &mut PerAxis<TicksState>,
) {
    use super::bg::ReadLane;

    let lanes: &[ReadLane] = match mode {
        StratMode::Filters => &[ReadLane::FilterKpi, ReadLane::FilterHistogram],
        StratMode::Time => &[ReadLane::Time],
        StratMode::Coins => &[ReadLane::Coins, ReadLane::CoinKpi, ReadLane::CoinPicked],
        StratMode::Ticks => &[
            ReadLane::Ticks,
            ReadLane::TicksReplay,
            ReadLane::TicksVariants,
        ],
        StratMode::Backtest => &[ReadLane::Tapes, ReadLane::TapesScope],
    };
    let retired = reads.cancel(lanes);
    if retired.contains(&ReadLane::FilterKpi) {
        tuner.seq = tuner.seq.wrapping_add(1);
        tuner.dirty = true;
    }
    if retired.contains(&ReadLane::FilterHistogram) {
        tuner.hist_seq = tuner.hist_seq.wrapping_add(1);
        tuner.hist_dirty = true;
        tuner.hist_loading = false;
    }
    if retired.contains(&ReadLane::Time) {
        time.seq = time.seq.wrapping_add(1);
        time.dirty = true;
    }
    let coin_base = retired.contains(&ReadLane::Coins);
    // Debounce fields also retain spent handles; those must not turn a settled axis dirty.
    let coin_timer =
        mode == StratMode::Coins && coins.kpi_task.take().is_some_and(|task| !task.is_ready());
    if coin_base {
        coins.seq = coins.seq.wrapping_add(1);
        lists.seq = lists.seq.wrapping_add(1);
    }
    if coin_base || retired.contains(&ReadLane::CoinKpi) || coin_timer {
        coins.kpi_seq = coins.kpi_seq.wrapping_add(1);
        coins.dirty = true;
    }
    if coin_base || retired.contains(&ReadLane::CoinPicked) {
        coins.picked_seq = coins.picked_seq.wrapping_add(1);
        coins.dirty = true;
    }
    if mode == StratMode::Backtest && !retired.is_empty() {
        ticks[TicksAxis::Backtest].dirty = true;
    }
    let tick_base = retired.contains(&ReadLane::Ticks) || retired.contains(&ReadLane::TicksReplay);
    let tick_timer =
        mode == StratMode::Ticks && ticks.var_task.take().is_some_and(|task| !task.is_ready());
    if tick_base {
        ticks.seq = ticks.seq.wrapping_add(1);
        ticks.tape_seq = ticks.tape_seq.wrapping_add(1);
        ticks.tape_reading = false;
        // A search waiting for the retired catch-up was asked for over rows the user left;
        // it is not started by whatever load lands after a return.
        ticks.pending_search = None;
    }
    if tick_base || retired.contains(&ReadLane::TicksVariants) || tick_timer {
        ticks.var_seq = ticks.var_seq.wrapping_add(1);
        ticks.dirty = true;
    }
}

// Explicit imports, never `use super::*`: the parent re-exports `gpui::*`, whose own `test`
// shadows the built-in attribute and makes `#[test]` expand recursively.
#[cfg(test)]
mod tests;
