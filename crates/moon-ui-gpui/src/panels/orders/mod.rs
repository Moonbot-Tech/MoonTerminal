//! Orders panel: a full-width table of open orders across a group's cores.
//! The columns follow the original egui view and use `MoonPalette` styling:
//! Core · Side · Token · Size · Buy · Cur.P · TP.P · Fill · PnL · PnL% · PNL TP · SL · TS · Vstop ·
//! Strat (kind) · Name (strategy name).
//!
//! Side: pending `BUY` and `Short-S` entries use the negative tone; executed `SELL` and
//! `Short-B` exit legs use the info tone. Emulated orders add `(E)`.
//! SL/TS/Vstop display effective ON/OFF flags; ON is positive, while OFF is muted except
//! for SL, where it uses the danger tone.
//!
//! Responsibilities are split across this module for state, view, and lifecycle;
//! [`controls`] for field selectors and sort menus; and [`table`] for table columns and cells.

mod coin_filter;
mod controls;
mod origin;
mod persist;
mod render;
mod report;
mod sort;
mod strategy_mask;
mod table;
mod view;

#[cfg(test)]
mod tests;

pub(crate) use sort::executed;
mod block;

use crate::panels::instance::BlockCx;
use crate::panels::instance::PanelSubscription as _;
use moon_core::config::presets::ids::BlockKind;
use sort::{apply_main_lift, sort_or_reuse_entries};
pub(super) use table::{side_label, side_word};
use view::{
    ALL_COLUMNS_MASK, MainOnTop, OrdCol, OrderKind, OrderOrigin, OrdersViewState, PrimarySort,
};

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    DockArea, MoonButtonSize, MoonButtonVariant, MoonDataCell, MoonDataRow, MoonDataTable,
    MoonDataTableColumn, MoonDataTableState, MoonDropdown, MoonInput, MoonInputEvent,
    MoonInputState, MoonMenuItem, MoonPalette, MoonTone, Panel, PanelEvent, PanelInfo, PanelState,
    h_flex, v_flex,
};

use rust_i18n::t;

use crate::Backend;
use crate::design;
use crate::panels::{RenderGate, num};
use crate::workspace::scope_marker::{self, ScopeMarker};
use crate::workspace::{EffectiveCoreScope, RetainedCoreScope};
use moon_core::feed::OrderRow;
use moon_core::session::CoreId;
use moon_core::session::core_order::{CoreOrder, OrderedCores};
use moon_core::strategy_query::StrategyQuery;

/// One order-table row associated with its source core, ported from `OrderEntry`.
///
/// No quote asset is stored here; the token cell renders `OrderRow::coin`, which the feed resolved
/// with the core's own exchange rules.
/// Rows and their PnL sort keys are shared; sorting moves only core identity and `Arc` handles.
#[derive(Clone)]
pub(super) struct OrderEntry {
    pub(super) core: CoreId,
    pub(super) core_name: SharedString,
    pub(super) row: Arc<OrderRow>,
    pub(super) pnl: Option<f64>,
    pub(super) pnl_pct: Option<f64>,
    pub(super) pnl_tp: Option<f64>,
}

impl OrderEntry {
    /// Associate one shared row with its source and precompute every PnL comparator key once.
    fn new(core: CoreId, core_name: SharedString, row: Arc<OrderRow>) -> Self {
        Self {
            core,
            core_name,
            pnl: moon_core::feed::order_math::order_pnl(&row),
            pnl_pct: moon_core::feed::order_math::order_pnl_pct(&row),
            pnl_tp: moon_core::feed::order_math::order_pnl_at_tp(&row),
            row,
        }
    }
}

/// Complete identity of the cached Orders rows and their presentation-sensitive ordering.
#[derive(Clone, PartialEq, Eq)]
struct OrdersCacheKey {
    data_sig: u64,
    /// Scoped session-name signature, populated independently of the repaint gate.
    names_sig: u64,
    view: OrdersViewState,
    /// Canonically ordered effective scope; any Classic or Auto scope change changes the row set.
    scope_cores: Vec<CoreId>,
    current: Option<(CoreId, String)>,
    /// The coin filter's text; typing changes the row set.
    coin: String,
    /// The strategy mask's text; typing changes the row set.
    strategy_mask: String,
    /// Markets open in the group's Main stack; changes affect row highlighting and ordering.
    main_open: Vec<(CoreId, String)>,
}

impl OrdersCacheKey {
    /// Compare borrowed cache inputs without allocating an owned key on unchanged ticks.
    ///
    /// Args:
    ///     inputs: Every borrowed input the row cache depends on.
    ///
    /// Returns:
    ///     `true` when the stored rows still represent exactly these inputs.
    fn matches(&self, inputs: &OrdersInputs<'_>) -> bool {
        self.data_sig == inputs.signatures.0
            && self.names_sig == inputs.signatures.1
            && self.view == inputs.view
            && self.scope_cores == inputs.scope_ids
            && self
                .current
                .as_ref()
                .map(|(core, market)| (*core, market.as_str()))
                == inputs.current
            && self.coin == inputs.coin
            && self.strategy_mask == inputs.strategy_mask
            && self.main_open == inputs.main_open
    }
}

/// Collect retained rows without a previous publication to share.
#[cfg(test)]
fn collect_scoped<'a>(
    cores: impl Iterator<Item = (CoreId, &'a str, &'a [OrderRow])>,
    keep: impl Fn(CoreId, &OrderRow) -> bool,
) -> Vec<OrderEntry> {
    collect_scoped_shared(
        cores,
        keep,
        &HashMap::new(),
        &HashMap::new(),
        &HashMap::new(),
    )
}

/// Share entries and their calculated keys, comparing row contents only after a core update.
fn collect_scoped_shared<'a>(
    cores: impl Iterator<Item = (CoreId, &'a str, &'a [OrderRow])>,
    mut keep: impl FnMut(CoreId, &OrderRow) -> bool,
    previous: &HashMap<(CoreId, u64), &OrderEntry>,
    revisions: &HashMap<CoreId, u64>,
    previous_revisions: &HashMap<CoreId, u64>,
) -> Vec<OrderEntry> {
    let mut entries = Vec::with_capacity(previous.len());
    for (core, name, rows) in cores {
        let name = SharedString::from(name.to_owned());
        let unchanged_core = revisions
            .get(&core)
            .is_some_and(|revision| previous_revisions.get(&core) == Some(revision));
        for row in rows {
            if !keep(core, row) {
                continue;
            }
            let old = previous
                .get(&(core, row.uid))
                .filter(|old| unchanged_core || order_rows_equal(&old.row, row));
            let entry = match old {
                Some(&old) => OrderEntry {
                    core_name: name.clone(),
                    ..old.clone()
                },
                None => OrderEntry::new(core, name.clone(), Arc::new(row.clone())),
            };
            entries.push(entry);
        }
    }
    entries
}

/// Compare every order field so a changed core clones only rows that actually changed.
fn order_rows_equal(left: &OrderRow, right: &OrderRow) -> bool {
    left.market == right.market
        && left.market_display == right.market_display
        && left.coin == right.coin
        && left.quote == right.quote
        && left.is_short == right.is_short
        && left.size == right.size
        && left.remaining_size == right.remaining_size
        && left.sl_on == right.sl_on
        && left.ts_on == right.ts_on
        && left.vstop_on == right.vstop_on
        && left.sl_fixed == right.sl_fixed
        && left.ts_fixed_pct == right.ts_fixed_pct
        && left.vstop_fixed == right.vstop_fixed
        && left.vstop_level == right.vstop_level
        && left.vstop_vol == right.vstop_vol
        && left.buy_price == right.buy_price
        && left.sell_price == right.sell_price
        && left.create_time_ms == right.create_time_ms
        && left.sell_create_time_ms == right.sell_create_time_ms
        && left.entry_fill_time_ms == right.entry_fill_time_ms
        && left.price == right.price
        && left.fill_pct == right.fill_pct
        && left.strat == right.strat
        && left.strat_name == right.strat_name
        && left.strat_id == right.strat_id
        && left.status == right.status
        && left.uid == right.uid
        && left.emulator == right.emulator
        && left.job_is_done == right.job_is_done
        && left.pending == right.pending
        && left.filled == right.filled
        && left.stop_loss == right.stop_loss
        && left.trailing == right.trailing
        && left.take_profit == right.take_profit
        && left.vstop == right.vstop
        && left.pending_cond == right.pending_cond
        && left.liq == right.liq
        && left.panic_sell == right.panic_sell
        && left.immune_for_clicks == right.immune_for_clicks
        && left.is_moon_shot == right.is_moon_shot
        && left.corridor_price_down == right.corridor_price_down
        && left.corridor_price_up == right.corridor_price_up
        && left.buy_trace == right.buy_trace
        && left.sell_trace == right.sell_trace
}

/// Mark only the first base-order row for each Main-open core/market pair.
fn main_highlights(
    entries: &[OrderEntry],
    main_open: &[(CoreId, String)],
) -> HashSet<(CoreId, u64)> {
    let mut open: HashSet<_> = main_open
        .iter()
        .map(|(core, market)| (*core, market.as_str()))
        .collect();
    let mut highlights = HashSet::new();
    for entry in entries {
        let pair = (entry.core, entry.row.market.as_str());
        if open.remove(&pair) {
            highlights.insert((entry.core, entry.row.uid));
        }
    }
    highlights
}

/// Cache and repaint work requested by an Orders backend observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ObserveAction {
    /// Replace the cached rows and repaint.
    Rebuild,
    /// Reuse the cached rows and repaint time-sensitive cells.
    Repaint,
    /// Leave both the row cache and the paint request unchanged.
    Skip,
}

/// Rebuild changed inputs while keeping periodic time-sensitive repaints independent of the cache.
fn orders_observe_action(changed: bool, due: bool) -> ObserveAction {
    if changed {
        ObserveAction::Rebuild
    } else if due {
        ObserveAction::Repaint
    } else {
        ObserveAction::Skip
    }
}

/// Borrow every row-cache input so unchanged observations allocate no owned cache key.
struct OrdersInputs<'a> {
    signatures: (u64, u64),
    view: OrdersViewState,
    scope_ids: &'a [CoreId],
    current: Option<(CoreId, &'a str)>,
    coin: &'a str,
    /// The strategy mask's trimmed text.
    strategy_mask: &'a str,
    main_open: &'a [(CoreId, String)],
}

impl OrdersInputs<'_> {
    fn into_key(self) -> OrdersCacheKey {
        OrdersCacheKey {
            data_sig: self.signatures.0,
            names_sig: self.signatures.1,
            view: self.view,
            scope_cores: self.scope_ids.to_vec(),
            current: self.current.map(|(core, market)| (core, market.to_owned())),
            coin: self.coin.to_owned(),
            strategy_mask: self.strategy_mask.to_owned(),
            main_open: self.main_open.to_vec(),
        }
    }
}

/// Decide observer work and own the replacement identity only for changed row inputs.
fn orders_observe_step(
    stored: Option<&OrdersCacheKey>,
    inputs: OrdersInputs<'_>,
    due: bool,
) -> (ObserveAction, Option<OrdersCacheKey>) {
    let changed = stored.is_none_or(|stored| !stored.matches(&inputs));
    let action = orders_observe_action(changed, due);
    let key = changed.then(|| inputs.into_key());
    (action, key)
}

/// Count filtered kinds, then reuse the old permutation or sort changed keys/row membership.
fn prepare_entries(
    mut entries: Vec<OrderEntry>,
    view: &OrdersViewState,
    stop_overlay: &HashMap<(CoreId, u64, u8), (bool, Instant)>,
    previous: &[OrderEntry],
    previous_signature: Option<u64>,
) -> (Vec<OrderEntry>, usize, usize, u64) {
    entries.retain(|entry| report::kind_allows(view.kind, &entry.row));
    let count_real = entries.iter().filter(|entry| !entry.row.emulator).count();
    let count_emu = entries.len() - count_real;
    let signature = sort_or_reuse_entries(
        &mut entries,
        previous,
        previous_signature,
        view,
        stop_overlay,
    );
    (entries, count_real, count_emu, signature)
}

/// Panel displaying open orders for one core group.
pub struct OrdersPanel {
    block: crate::persistence::table_persist::TableBinding,
    pub(super) backend: Entity<Backend>,
    pub(super) group: String,
    pub(super) view: OrdersViewState,
    /// Retained Classic multi-select core filter; an empty set means every group core. Auto mode
    /// pins its effective workspace scope without using or mutating this selection.
    pub(super) sel_cores: HashSet<CoreId>,
    /// The toolbar's coin filter field.
    pub(super) coin_input: Entity<MoonInputState>,
    /// Trimmed mirror of [`Self::coin_input`], so a rebuild from the backend observer (which has
    /// no input to read) filters by it. Persisted with the view's other filters.
    pub(super) coin_query: String,
    /// The toolbar's strategy-name mask field, beside the coin field.
    pub(super) strategy_mask_input: Entity<MoonInputState>,
    /// Trimmed mirror of [`Self::strategy_mask_input`] for the backend observer, which has no input
    /// to read. Persisted with the view's other filters; empty keeps every row.
    pub(super) strategy_mask: String,
    /// [`Self::strategy_mask`] parsed once per edit, so a rebuild never re-parses it per row.
    strategy_query: StrategyQuery,
    /// Repaint gate for frequent order and market-driven price/PnL updates.
    ///
    /// `RenderGate` accepts a signature change or new one-second bucket subject to a 250 ms floor,
    /// reducing idle UI work while still refreshing time-sensitive values.
    gate: RenderGate,
    cache_key: Option<OrdersCacheKey>,
    cached_entries: Rc<Vec<OrderEntry>>,
    #[cfg(test)]
    cache_builds: usize,
    /// Task numbers and rejection reasons from the same publication as the visible rows.
    cached_hidden: report::Hidden,
    /// Comparator order before Main-on-top presentation lifting, used by the next revision.
    cached_base_entries: Rc<Vec<OrderEntry>>,
    /// Active comparator signature of `cached_base_entries`, reused by the next revision.
    cached_sort_signature: Option<u64>,
    /// Per-core order publication revisions backing `cached_entries`.
    order_revisions: HashMap<CoreId, u64>,
    /// Retained table state containing column order and widths.
    ///
    /// Owning it here allows initialization from `docks.json` and persistence after header drag
    /// reordering instead of leaving it in anonymous window `use_keyed_state` storage.
    table_state: Entity<MoonDataTableState>,
    /// Row scroll position. The panel owns it because the table's own copy lives in window state that
    /// is dropped while another dock tab is drawn, and the list would come back at its top.
    row_scroll: moon_ui::MoonVirtualListScrollHandle,
    /// Last persisted column-order list, preventing selection or resize notifications from dumping
    /// the dock unless that list actually changed.
    col_order_cache: Vec<SharedString>,
    /// Retain the dock payload separately so an entry never overwrites it.
    dock_order: Vec<SharedString>,
    dock_columns: u32,
    dock_kind: OrderKind,
    /// Context-qualified column-storage ID: `orders-table:dock` or `orders-table:win`.
    /// [`Self::mark_table_detached`] switches detached windows to `:win`, keeping widths per mode.
    widths_id: String,
    /// `(core, uid)` of the first base-sorted order for each Main-open `(core, market)` pair.
    /// Exactly these rows are highlighted, one per pair. Rebuilt by [`Self::rebuild_cache`].
    highlight: Rc<HashSet<(CoreId, u64)>>,
    /// Optimistic SL/TS/Vstop rendering keyed by `(core, uid, stop_tag)`.
    ///
    /// A click immediately stores the target flag and timestamp instead of waiting for rows to be
    /// rebuilt from order events. Each render removes entries aged three seconds or more before
    /// building the cell snapshot, so stale overrides cannot be rendered again. Without an
    /// intervening render, expired map entries can remain allocated longer. Feed rows normally
    /// converge on the next tick because the feed keeps a matching override.
    pub(super) stop_overlay: std::collections::HashMap<(CoreId, u64, u8), (bool, Instant)>,
    /// Real and emulated orders in the filtered table, including rows below the fold.
    count_real: usize,
    count_emu: usize,
    dock: Option<WeakEntity<DockArea>>,
    focus: FocusHandle,
}

impl crate::controls::CoreComboHost for OrdersPanel {
    /// Auto owns the effective scope and leaves the retained Classic selection untouched.
    fn core_selection_pinned(&self, cx: &App) -> bool {
        self.effective_scope(self.backend.read(cx))
            .is_workspace_owned()
    }

    /// Return the retained Classic core filter for shared picker edits.
    fn core_selection_mut(&mut self) -> &mut HashSet<CoreId> {
        &mut self.sel_cores
    }

    /// Rebuild the cached rows against the new filter and repaint.
    fn after_core_selection_change(&mut self, cx: &mut Context<Self>) {
        self.block
            .save_selection(&self.backend, &mut self.sel_cores, cx);
        let backend = self.backend.clone();
        self.rebuild_cache(backend.read(cx));
        cx.notify();
    }
}

impl OrdersPanel {
    /// Build a group-scoped Orders panel and subscribe it to data and workspace revisions.
    ///
    /// Args:
    ///     backend: Shared terminal state and workspace authority.
    ///     group: Window group whose cores supply order rows.
    ///     window: Owning window, which the coin and strategy-mask fields are created in.
    ///     cx: Panel context used to create table state and subscriptions.
    ///
    /// Returns:
    ///     Initialized panel with an effective-scope row cache.
    pub fn new(
        backend: Entity<Backend>,
        group: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let block = BlockCx::first(BlockKind::Orders, &group);
        let mut this = Self::without_cached_rows(backend, block.clone(), window, cx);
        this.set_block(block, cx);
        this
    }

    /// Install identity before any observer or cache can consult the first table.
    /// Register the weak window association too, for panels restored from disk.
    fn without_cached_rows(
        backend: Entity<Backend>,
        block: BlockCx,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        report::register(window, cx);
        let coin_input = cx.new(|cx| MoonInputState::new(window, cx));
        cx.subscribe(
            &coin_input,
            |this: &mut Self, input, ev: &MoonInputEvent, cx| {
                if matches!(ev, MoonInputEvent::Change) {
                    this.coin_query = input.read(cx).value().trim().to_string();
                    let backend = this.backend.clone();
                    this.rebuild_cache(backend.read(cx));
                    cx.notify();
                    let view = cx.entity();
                    cx.defer(move |app| Self::persist(&view, app));
                }
            },
        )
        .detach();
        let strategy_mask_input = cx.new(|cx| MoonInputState::new(window, cx));
        cx.subscribe(
            &strategy_mask_input,
            |this: &mut Self, input, ev: &MoonInputEvent, cx| {
                if matches!(ev, MoonInputEvent::Change) {
                    this.set_strategy_mask(input.read(cx).value().to_string());
                    let backend = this.backend.clone();
                    this.rebuild_cache(backend.read(cx));
                    cx.notify();
                    let view = cx.entity();
                    cx.defer(move |app| Self::persist(&view, app));
                }
            },
        )
        .detach();
        // Repaint after a backend drain only when the represented cache key changed or the refresh
        // gate admits its periodic update.
        cx.observe(&backend, |this, backend, cx| {
            let _stall = crate::diag::stall::span(crate::diag::stall::StallKind::Observe, "orders");
            crate::diag::bump(&crate::diag::ORDERS_OBS_FIRE);
            let now = moon_chart::paint::now_unix_ms();
            let b = backend.read(cx);
            let (scope, signatures, current) = this.resolve_inputs(b);
            let due = this.gate.should_notify(signatures.0, now);
            if this.gate.defer_if_inactive() {
                return;
            }
            let (action, key) = orders_observe_step(
                this.cache_key.as_ref(),
                this.cache_inputs(b, &scope, signatures, current),
                due,
            );
            if let Some(key) = key {
                this.rebuild_cache_with(b, &scope, key);
            }
            if action != ObserveAction::Skip {
                crate::diag::bump(&crate::diag::ORDERS_OBS_NOTIFY);
                cx.notify();
            }
        })
        .until_release(cx);
        let workspace_revision = backend.read(cx).workspace_revision();
        cx.observe(&workspace_revision, |this, _revision, cx| {
            let backend = this.backend.clone();
            this.rebuild_cache(backend.read(cx));
            cx.notify();
        })
        .until_release(cx);
        let core_filter_revision = backend.read(cx).core_filter_revision();
        cx.observe(&core_filter_revision, |this, _revision, cx| {
            if this.adopt_broadcast_core_filter(cx)
                && !this
                    .effective_scope(this.backend.read(cx))
                    .is_workspace_owned()
            {
                let backend = this.backend.clone();
                this.rebuild_cache(backend.read(cx));
                cx.notify();
            }
        })
        .until_release(cx);
        // Column reordering and resizing mutate `table_state` and emit `notify`. Observe those
        // changes and dump the dock to `docks.json` only when `column_order` changes. The dump reads
        // this panel, so defer it until after the current borrow, as in `mutate`.
        let group = block.group.clone();
        let widths_id = block.table_id("orders-table", false);
        let saved_widths = crate::persistence::table_persist::saved(backend.read(cx), &widths_id);
        let initial_order = backend
            .read(cx)
            .dock_states
            .get(&group)
            .and_then(|stored| stored.hidden.get(&block.name))
            .map(|orders| persist::column_order_from_info(&orders.info))
            .unwrap_or_default();
        let table_state = cx.new(|_| {
            let mut s = MoonDataTableState::new();
            s.column_widths = saved_widths;
            s.column_order = initial_order.clone();
            s
        });
        crate::persistence::table_persist::TableBinding::observe_writes(&block, || {
            cx.observe(&table_state, |this, state, cx| {
                // A column resize mutates `table_state`; persist widths through the shared storage.
                crate::persistence::table_persist::persist(
                    &this.backend,
                    &this.widths_id,
                    &state,
                    cx,
                );
                if this.block.save_order(
                    &this.backend,
                    Some(&this.sel_cores),
                    &state,
                    &mut this.col_order_cache,
                    cx,
                ) {
                    return;
                }
                if this.widths_id.ends_with(":win") {
                    crate::persistence::table_persist::persist_order(
                        &this.backend,
                        &this.widths_id,
                        &state,
                        &mut this.col_order_cache,
                        cx,
                    );
                } else if state.read(cx).column_order != this.col_order_cache {
                    this.col_order_cache = state.read(cx).column_order.clone();
                    this.dock_order.clone_from(&this.col_order_cache);
                    // Copy and entry-owned drags have already returned through save_order.
                    let keys: Vec<_> = this
                        .col_order_cache
                        .iter()
                        .map(ToString::to_string)
                        .collect();
                    this.backend.update(cx, |b, app| {
                        if b.workspace_mode(&this.group)
                            == moon_core::config::WorkspaceMode::AutoTrading
                        {
                            crate::shell::presets::sections::columns::store_order(
                                &mut b.dock_states,
                                &this.group,
                                &keys,
                            );
                            b.dock_dirty = true;
                        }
                        app.emit(crate::persistence::table_persist::PresetColumns {
                            group: this.group.clone(),
                            orders: keys,
                            report: false,
                            orders_visibility: false,
                            report_visibility: false,
                        });
                    });
                    let view = cx.entity();
                    cx.defer(move |app| Self::persist(&view, app));
                }
            })
        });
        Self::observe_preset_columns(&backend, cx);
        // The first settings load precedes the dock's activity callback. Build covered rows
        // only on reveal, using the latest settings and feed together.
        let mut gate = RenderGate::default();
        if block.preview_covered() {
            gate.set_active(false);
        }
        let this = Self {
            block: crate::persistence::table_persist::TableBinding::new(block, backend.read(cx)),
            backend,
            group,
            view: OrdersViewState::default(),
            sel_cores: HashSet::new(),
            coin_input,
            coin_query: String::new(),
            strategy_mask_input,
            strategy_mask: String::new(),
            strategy_query: StrategyQuery::default(),
            gate,
            cache_key: None,
            cached_entries: Rc::new(Vec::new()),
            #[cfg(test)]
            cache_builds: 0,
            cached_hidden: Default::default(),
            cached_base_entries: Rc::new(Vec::new()),
            cached_sort_signature: None,
            order_revisions: HashMap::new(),
            table_state,
            row_scroll: moon_ui::MoonVirtualListScrollHandle::new(),
            widths_id,
            dock_order: initial_order.clone(),
            dock_columns: OrdersViewState::default().columns,
            dock_kind: OrdersViewState::default().kind,
            col_order_cache: initial_order,
            highlight: Rc::new(HashSet::new()),
            stop_overlay: std::collections::HashMap::new(),
            count_real: 0,
            count_emu: 0,
            dock: None,
            focus: cx.focus_handle(),
        };
        this.observe_block(cx);
        this
    }

    /// Store the strategy mask's text and its parsed query together, so they cannot drift.
    ///
    /// The text is trimmed like the coin filter's, so a stray space neither changes the cache key
    /// nor persists. The caller rebuilds and persists; this only records the filter.
    ///
    /// Args:
    ///     text: The field's raw text.
    pub(super) fn set_strategy_mask(&mut self, text: String) {
        let text = text.trim();
        self.strategy_query = StrategyQuery::parse(text);
        self.strategy_mask = text.to_string();
    }

    /// Return the `(core, market)` targeted by the group's Main chart for current-market filtering.
    fn current_market<'a>(&self, b: &'a Backend) -> Option<(CoreId, &'a str)> {
        b.main_chart_target_ref(&self.group)
    }

    /// Share effective scope, signatures, and the validated target between both rebuild paths.
    fn resolve_inputs<'a>(
        &self,
        b: &'a Backend,
    ) -> (EffectiveCoreScope, (u64, u64), Option<(CoreId, &'a str)>) {
        let scope = self.effective_scope(b);
        let signatures = sort::orders_signatures(b, &scope);
        let current = self
            .view
            .only_current_market
            .then(|| self.current_market(b))
            .flatten();
        (scope, signatures, current)
    }

    fn cache_inputs<'a>(
        &'a self,
        b: &'a Backend,
        scope: &'a EffectiveCoreScope,
        signatures: (u64, u64),
        current: Option<(CoreId, &'a str)>,
    ) -> OrdersInputs<'a> {
        OrdersInputs {
            signatures,
            view: self.view,
            scope_ids: scope.ids(),
            current,
            coin: &self.coin_query,
            strategy_mask: &self.strategy_mask,
            main_open: b.main_open_markets(&self.group),
        }
    }

    /// Resolve the rows and actions owned by the current Classic or Auto core scope.
    ///
    /// Args:
    ///     b: Backend snapshot containing workspace authority and live group membership.
    ///
    /// Returns:
    ///     Canonically ordered effective core scope without mutating `sel_cores`.
    pub(super) fn effective_scope(&self, b: &Backend) -> EffectiveCoreScope {
        let retained: Vec<CoreId> = self.sel_cores.iter().copied().collect();
        let retained = if retained.is_empty() {
            RetainedCoreScope::All
        } else {
            RetainedCoreScope::Explicit(&retained)
        };
        self.block.scope(b, retained)
    }

    /// Build this panel's scope marker.
    ///
    /// Args:
    ///     b: Backend snapshot providing the display preset for this group.
    ///     scope: Already-resolved effective core scope; callers that already hold one (`render`
    ///         does) pass it instead of paying to re-resolve it here.
    ///
    /// Returns:
    ///     A marker built from the membership boundary's own counts. This panel is always
    ///     group-owned, so its preset is always resolved and the marker is never `Option`, unlike
    ///     `panels/assets/mod.rs::scope_marker`'s global-window `None` arm.
    pub(super) fn scope_marker(&self, b: &Backend, scope: &EffectiveCoreScope) -> ScopeMarker {
        ScopeMarker::new(
            b.display_preset(crate::workspace::DisplayOwner::Group(&self.group)),
            scope.membership_shown(),
            scope.membership_total(),
        )
    }

    /// Return the group's cores in canonical order for the source selector.
    ///
    /// Built on render so an open panel immediately reflects sort-mode changes.
    pub(super) fn group_cores(&self, b: &Backend) -> OrderedCores {
        CoreOrder::new(&b.config).from_sessions(b.session.sessions(), |s| {
            s.group == self.group && b.core_displayed_in_group(&self.group, s.id)
        })
    }

    /// Toggle the retained Classic selected-core filter.
    ///
    /// `None` represents the All item and clears the explicit selection back to the empty-means-all
    /// form. `Some(id)` toggles one core. The selection is not persisted and resets to all. Auto
    /// owns and pins the effective scope, so this method does nothing in that mode.
    ///
    /// Args:
    ///     id: Core to toggle, or `None` for the All row.
    ///     cx: Panel context used to rebuild cached rows and request a repaint.
    ///
    /// Returns:
    ///     Nothing; Classic updates the retained filter and rows, while Auto changes neither.
    pub(super) fn toggle_core(&mut self, id: Option<CoreId>, cx: &mut Context<Self>) {
        if self
            .effective_scope(self.backend.read(cx))
            .is_workspace_owned()
        {
            return;
        }
        if !crate::controls::toggle_core_selection(&mut self.sel_cores, id) {
            return;
        }
        self.block
            .save_selection(&self.backend, &mut self.sel_cores, cx);
        let backend = self.backend.clone();
        self.rebuild_cache(backend.read(cx));
        cx.notify();
    }

    /// Toggle every still-available core from one exchange section in the Classic filter.
    ///
    /// Empty means All before the click, so the first exchange selection becomes explicit. A
    /// fully selected exchange is removed without changing selections from other exchanges.
    /// Rendered ids that left this panel's group are ignored. Auto leaves the retained Classic
    /// selection and cached rows unchanged.
    ///
    /// Args:
    ///     exchange_cores: Core ids captured from one rendered exchange section.
    ///     cx: Panel context used to rebuild cached rows and request a repaint.
    ///
    /// Returns:
    ///     Nothing; a Classic change rebuilds once, while stale-only and Auto-owned calls are
    ///     no-ops.
    pub(super) fn toggle_exchange_cores(
        &mut self,
        exchange_cores: Vec<CoreId>,
        cx: &mut Context<Self>,
    ) {
        if self
            .effective_scope(self.backend.read(cx))
            .is_workspace_owned()
        {
            return;
        }
        let available = self
            .group_cores(self.backend.read(cx))
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        if crate::controls::toggle_exchange_cores(&mut self.sel_cores, &available, exchange_cores) {
            self.block
                .save_selection(&self.backend, &mut self.sel_cores, cx);
            let backend = self.backend.clone();
            self.rebuild_cache(backend.read(cx));
            cx.notify();
        }
    }

    /// Handle a Core-cell click under the current workspace authority.
    ///
    /// Classic sets the retained filter to the clicked core, or clears it when that core is already
    /// the sole selection. Auto ignores the shortcut because only the Shell rail owns selection.
    ///
    /// Args:
    ///     id: Core identity from the clicked order row.
    ///     cx: Panel context used to update the owning authority and visible cache.
    ///
    /// Returns:
    ///     Nothing.
    pub(super) fn filter_to_core(&mut self, id: CoreId, cx: &mut Context<Self>) {
        if self
            .effective_scope(self.backend.read(cx))
            .is_workspace_owned()
        {
            return;
        }
        self.sel_cores = crate::controls::next_core_filter(&self.sel_cores, &[id], false);
        self.block
            .save_selection(&self.backend, &mut self.sel_cores, cx);
        let backend = self.backend.clone();
        self.rebuild_cache(backend.read(cx));
        cx.notify();
    }

    /// Replace the retained Classic filter with the one the Profit Monitor broadcast.
    ///
    /// `apply_core_broadcast` owns the three-way rule — release, ignore, or take the intersection —
    /// so every adopting panel answers a cross-group broadcast the same way. The retained filter is
    /// written even while Auto owns the scope: it is dormant there, and leaving it stale would make
    /// the panel contradict the monitor the moment the user switches back to Classic. Only the
    /// rebuild is skipped, because Auto's effective scope cannot have changed.
    ///
    /// Args:
    ///     cx: Panel context used to read the broadcast.
    ///
    /// Returns:
    ///     Whether the retained Classic filter changed.
    fn adopt_broadcast_core_filter(&mut self, cx: &App) -> bool {
        if self.block.entry(self.backend.read(cx)).is_some() {
            return false;
        }
        let b = self.backend.read(cx);
        let broadcast = b.core_filter();
        // Nothing published and nothing retained is the whole life of a terminal where the feature
        // is never used, and every panel construction passes through here: leave before paying for
        // the group's core list.
        if broadcast.is_empty() && self.sel_cores.is_empty() {
            return false;
        }
        let available = self.group_cores(b).into_iter().map(|(id, _)| id);
        crate::controls::apply_core_broadcast(&mut self.sel_cores, broadcast, available)
    }

    /// Collect, filter, and base-sort rows.
    ///
    /// Return the filtered rows, their real/emulated split and the sort signature.
    fn build_entries(
        &self,
        b: &Backend,
        scope: &EffectiveCoreScope,
        view: &OrdersViewState,
        current: &Option<(CoreId, String)>,
        revisions: &HashMap<CoreId, u64>,
        hidden: &mut report::Hidden,
    ) -> (Vec<OrderEntry>, usize, usize, u64) {
        let store = b.session.store();
        let cores = b
            .session
            .sessions()
            .iter()
            .filter(|session| session.group == self.group && scope.ids().contains(&session.id))
            .filter_map(|session| {
                let data = store.core(session.id)?;
                Some((session.id, session.name.as_str(), data.orders.as_slice()))
            });
        // Apply the effective Classic or Auto core scope, the current-market, coin, strategy-mask
        // and origin filters before the order-kind filter, so the footer counts what the table
        // shows.
        let previous: HashMap<_, _> = self
            .cached_entries
            .iter()
            .map(|entry| ((entry.core, entry.row.uid), entry))
            .collect();
        let filters = report::Filters::new(
            self,
            scope,
            view,
            current.as_ref().map(|(id, m)| (*id, m.as_str())),
        );
        let entries = collect_scoped_shared(
            cores,
            |core, row| filters.admit(core, row, view.kind, hidden),
            &previous,
            revisions,
            &self.order_revisions,
        );
        prepare_entries(
            entries,
            view,
            &self.stop_overlay,
            &self.cached_base_entries,
            self.cached_sort_signature,
        )
    }

    /// Resolve cache inputs once for explicit UI rebuilds, preserving all existing callers.
    pub(super) fn rebuild_cache(&mut self, b: &Backend) {
        if self.gate.defer_if_inactive() {
            return;
        }
        let (scope, signatures, current) = self.resolve_inputs(b);
        let key = self.cache_inputs(b, &scope, signatures, current).into_key();
        self.rebuild_cache_with(b, &scope, key);
    }

    /// Rebuild rows using the observer's resolved scope and owned key without resolving again.
    fn rebuild_cache_with(&mut self, b: &Backend, scope: &EffectiveCoreScope, key: OrdersCacheKey) {
        #[cfg(test)]
        {
            self.cache_builds += 1;
        }
        let order_revisions = {
            let store = b.session.store();
            b.session
                .sessions()
                .iter()
                .filter_map(|session| {
                    store
                        .core(session.id)
                        .map(|data| (session.id, data.orders_table_rev))
                })
                .collect()
        };
        // Build the primary plus newest/oldest base order and the real/emulated footer counts.
        let mut hidden = report::Hidden::default();
        let (mut entries, count_real, count_emu, sort_signature) = self.build_entries(
            b,
            scope,
            &key.view,
            &key.current,
            &order_revisions,
            &mut hidden,
        );
        self.cached_hidden = hidden;
        self.count_real = count_real;
        self.count_emu = count_emu;
        self.cached_sort_signature = Some(sort_signature);
        self.cached_base_entries = Rc::new(entries.clone());
        self.order_revisions = order_revisions;
        // Highlight the first row in base order for each Main-open `(core, market)` pair, not every
        // order for that market.
        let highlight = main_highlights(&entries, &key.main_open);
        // Stably lift Main-associated rows over the base order, preserving order within each group,
        // unless an explicit header sort is active.
        apply_main_lift(&mut entries, &key.view, &highlight, &key.main_open);
        self.highlight = Rc::new(highlight);
        self.cached_entries = Rc::new(entries);
        self.cache_key = Some(key);
    }

    /// Return the retained table state used by the detached window's automatic-width reset button.
    pub(crate) fn table_state(&self) -> Entity<MoonDataTableState> {
        self.table_state.clone()
    }

    /// Switch a newly created detached panel to the `:win` column-storage context.
    ///
    /// Called immediately after construction by the detached-window path. It reloads widths and
    /// visible columns for that mode so docked and detached views keep independent settings.
    pub(crate) fn mark_table_detached(&mut self, cx: &mut Context<Self>) {
        self.widths_id = self.block.table_id("orders-table", true);
        self.set_block(self.block.clone(), cx);
    }
}
