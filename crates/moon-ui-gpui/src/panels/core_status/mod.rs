//! Core Status panel: connection state and typed protocol-v4 resource telemetry
//! (`Event::KernelHealth`) for every core in scope.
//!
//! `CoreData::sys` holds the latest sample, and `sys_rev` marks when metric values or the decoded
//! endpoint changed. The warning engine publishes its completed 1 s samples through a dedicated
//! channel, so history and elapsed status time progress even without unrelated backend traffic.
//!
//! Like the Assets panel, it is scoped to a window group and can live in a dock
//! tab or a detached window. [`crate::persistence::table_persist`] stores separate column
//! widths, dragged column order, and a separate remembered mode choice for `:dock` and `:win`.
//! Servers is a card grid. Flat, Problems, Warnings and Updates are data tables.
//! This module owns data and lifecycle; [`servers_view`], [`table`], [`problems`], [`warnings`]
//! and [`updates_pane`] own the five presentations.

mod cache;
mod chart;
mod chart_follow;
mod columns_fit;
mod config_popup;
mod core_bar;
mod frame_cache;
mod health;
mod health_strip;
mod interactions;
mod ip_cell;
#[cfg(test)]
mod layout_fixture;
#[cfg(test)]
mod leak_fixture;
mod linux;
mod mode;
mod model;
mod open;
mod ordering;
mod panel;
mod presentation;
mod problems;
mod render;
mod restart;
mod same_line;
mod scope;
mod servers_view;
mod startup;
mod table;
#[cfg(test)]
mod tests;
mod time_offset;
mod uniform;
mod update_menu;
mod updates_list;
mod updates_pane;
mod version_mark;
mod warnings;

pub(crate) use interactions::problem_confirm_dialog;
pub(crate) use open::open_updates;
pub(crate) use ordering::{reported_server_addresses, server_display_name};
pub(crate) use presentation::connection_status_text;
pub(crate) use restart::confirm_core_restart;
pub(crate) use startup::{problem_diagnostic_text, startup_diagnostic_text};

mod block;

use crate::panels::instance::BlockCx;
use crate::panels::instance::PanelSubscription as _;
use moon_core::config::presets::ids::BlockKind;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    DockArea, MoonDataTableState, MoonInputEvent, MoonInputState, MoonPalette, h_flex, v_flex,
};

use crate::Backend;
use crate::controls::row_selection::RowSelection;
use crate::design;
use crate::workspace::scope_marker::{self, ScopeMarker};
use model::{CoreStatusRow, ServerKey, ServerStatusGroup};
use moon_core::session::CoreId;
use rust_i18n::t;

use mode::{ChartWindow, CoreStatusMode, mode_ctx_id, ordered_log_state};

/// Weak registrations let a report inspect active status panels only at the press.
#[derive(Default)]
struct StatusHosts(Vec<(WindowId, WeakEntity<CoreStatusView>)>);
impl Global for StatusHosts {}

/// Group-scoped Core Status panel for a dock tab or detached window.
pub struct CoreStatusView {
    block: crate::persistence::table_persist::TableBinding,
    pub(super) backend: Entity<Backend>,
    /// Window group whose cores define this panel's scope, matching the Assets panel.
    group: String,
    /// Retained Classic multi-select core filter; an empty set means every group core. Auto mode
    /// pins its effective workspace scope without using or mutating this selection.
    pub(super) sel_cores: HashSet<CoreId>,
    /// `core_update_rev()` last consumed by the immediate update-transition observer.
    last_update_rev: u64,
    /// `core_update_history_rev()` last consumed alongside the phase revision: a completed
    /// attempt can append history without changing any phase.
    last_history_rev: u64,
    /// Defers sampled table snapshots while hidden, preserving one activation catch-up.
    sample_gate: crate::panels::RenderGate,
    /// The language last consumed alongside the revisions: rows hold translated text, and after a
    /// language change they would read in the old one until the next sample.
    last_locale: String,
    /// Whether any server currently has a warning; drives the dock-tab badge.
    has_warn: bool,
    /// Whether this instance is a detached window (vs a dock tab). A window, and an Auto tab, render
    /// the chart (see [`Self::chart_visible`]).
    detached: bool,
    /// Selected chart X-axis span in the detached window (or an Auto tab's chart).
    chart_window: ChartWindow,
    /// What the bottom chart follows: a picked core, else a server's aggregate. Moved by server
    /// and core clicks and by the Auto rail; see [`chart_follow`].
    chart: chart_follow::ChartFollow,
    cached_rows: Rc<Vec<CoreStatusRow>>,
    cached_groups: Rc<Vec<ServerStatusGroup>>,
    /// Episode start times, Unix milliseconds, from the scoped warnings list.
    ///
    /// The health strip counts those inside 24 hours. An episode that is still open but started
    /// earlier stays in the list and does not count. The list is capped at `WARN_LIST_LIMIT`.
    /// Rebuilt only in [`Self::rebuild_cache`].
    cached_alarm_starts: Rc<Vec<i64>>,
    /// The Warnings list itself, with resolved names. Rebuilt from live state and the last completed
    /// background read, never from SQLite during `render`.
    alarms: warnings::AlarmsList,
    /// Persisted warning snapshots keyed by store revision and effective scope.
    warn_reads: cache::WarnReadCache,
    /// Current persisted read; replacement cancels the old foreground wait and sequence-gates its result.
    warn_read_task: Option<Task<()>>,
    /// Row scroll of the Warnings list, shared by the table and its always-visible scrollbar.
    warn_scroll: moon_ui::MoonVirtualListScrollHandle,
    /// Revision of the row/group snapshot, advanced only by cache rebuilds.
    rows_generation: u64,
    /// Sorted rows for the current revision and sort; headings are always rebuilt.
    flat_cache: std::cell::RefCell<cache::FlatViewCache>,
    /// Every other projection `render` draws, memoized per snapshot generation and view state:
    /// GPUI re-renders this whole view on each row hover and scroll tick of any list inside it.
    frame: std::cell::RefCell<frame_cache::FrameCache>,
    /// Whether server addresses are hidden behind the toolbar mask.
    ///
    /// Panel-wide rather than per-server, and it starts FALSE: this view exists to show addresses,
    /// so masking is a deliberate act before sharing a screen, not the resting state. The toolbar
    /// IP button owns it, so a fleet of servers costs one click instead of one each.
    /// Transient — never persisted, so a fresh panel always comes up showing addresses.
    ip_masked: bool,
    /// Health chip narrowing the Flat rows. Transient. A mode change clears it, including a
    /// re-select of the mode that is already showing.
    health_filter: Option<health::HealthFilter>,
    /// Toolbar search field. Its change event writes [`Self::search_query`].
    search_input: Entity<MoonInputState>,
    /// Trimmed, lowercased toolbar search. Empty matches every core.
    search_query: String,
    /// Server whose name is being renamed inline, if any.
    editing: Option<ServerKey>,
    /// Input state backing the inline rename field while [`Self::editing`] is set.
    edit_input: Option<Entity<MoonInputState>>,
    /// Active flat-table sort as `(column key, ascending)`, or `None` for the default
    /// attention-first order.
    flat_sort: Option<(String, bool)>,
    /// Active Problems sort as `(column key, ascending)`, or `None` for newest confirmation
    /// first. `None` is not written on open. A header click persists through the same
    /// `table_sorts` map Flat uses, under this table's own context id.
    problems_sort: Option<(String, bool)>,
    /// Whether the exchange logos have finished decoding off-thread.
    ///
    /// The Flat view's exchange headings gate on this: drawing before the prewarm lands would make
    /// the first frame block on an SVG decode.
    exchange_logos_ready: bool,
    /// Presentation the mode strip is on. Restored from and written back to `layout.toml` under
    /// [`mode_ctx_id`], so this panel reopens in the mode the user last selected.
    mode: CoreStatusMode,
    table_state: Entity<MoonDataTableState>,
    /// Last order observed for each table on this panel, keyed by its context id.
    ///
    /// A resize or a click notifies the same observer as a drag. Docked core-status tables in
    /// different groups share one `:dock` id, so writing on those other notifications would
    /// replace a drag another open panel just saved.
    order_seen: HashMap<String, Vec<SharedString>>,
    /// Column state for the Warnings list table (separate widths from the flat telemetry table).
    warn_table_state: Entity<MoonDataTableState>,
    /// Column state for the Updates list table (separate widths from every other table/tree here,
    /// the same way `warn_table_state` never folds into the Flat table's own state).
    updates_table_state: Entity<MoonDataTableState>,
    /// Column state for the Problems list table, independent for the same reason the two above
    /// are: it is its own grid, and folding it in would reset a hidden one.
    problems_table_state: Entity<MoonDataTableState>,
    /// Whether the alert-axis toggle popover (the gear beside the mode control) is open.
    warn_cfg_open: bool,
    /// Distinct scoped cores needing attention, cached for the dock's per-frame suffix.
    attention: usize,
    /// Last measured width of the Flat table, in pixels. `0` until the first frame measures it.
    ///
    /// `0` means "not measured yet". The column drop treats that as level 0, so the first frame
    /// does not flash a stripped table. [`render`] writes it from a measuring canvas and only
    /// when it moves by more than half a pixel.
    flat_measured_w: f32,
    /// The Flat column the last frame drew as the filler ([`table::fill_target`]), or `None`
    /// before the Flat table was drawn. [`Self::forget_fill_width`] keeps it free of a retained
    /// width.
    flat_fill: Option<&'static str>,
    /// Last measured Servers grid width. `0` means not measured yet, and cards keep the design minimum.
    servers_measured_w: f32,
    /// Last measured toolbar width. `0` means not measured yet, and the mode strip keeps full labels.
    toolbar_measured_w: f32,
    /// Context-qualified column-width persistence ID (`core-status-table:dock` or `:win`).
    widths_id: String,
    /// Scope marker for the health strip and empty-state text, rebuilt alongside `cached_rows` /
    /// `cached_groups`.
    ///
    /// Unlike Assets, this panel has no group-less variant to fall back on — every instance is
    /// scoped to a window group, so this is never `Option`.
    cached_scope_marker: ScopeMarker,
    /// Which CORE ROWS the user has selected, in either presentation.
    ///
    /// NOT [`Self::sel_cores`], which is the retained Classic core FILTER deciding what this
    /// panel SHOWS. This is the transient on-screen selection a bulk action addresses, and it is
    /// keyed by [`CoreId`] rather than by a line index because the flat table draws exchange
    /// headings as lines of their own and both presentations re-sort under the user.
    /// Pruned against the visible rows on every cache rebuild (`cache::rebuild_cache`).
    core_selection: RowSelection<CoreId>,
    /// Core the three Problems actions are narrowed to, or `None` for the panel's whole scope.
    ///
    /// Written by the row click, which resolves its index against the list it was drawn from while
    /// that list is still the one on screen. Held as a CORE for the same reason: the finding list
    /// is rebuilt from live core data on every repaint, so a stored index outlives the row it
    /// named — one finding appearing or clearing above it re-points it at a different core, and
    /// the reset it narrows cannot be undone.
    problems_picked: Option<CoreId>,
    dock: Option<WeakEntity<DockArea>>,
    focus: FocusHandle,
}

impl crate::controls::CoreComboHost for CoreStatusView {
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
        self.rebuild_cache(cx);
        cx.notify();
    }
}

impl CoreStatusView {
    /// Borrow the Classic picker without broadcasting or changing its selection.
    pub(crate) fn editor_selection(&self) -> &std::collections::HashSet<u64> {
        &self.sel_cores
    }

    /// Keep a bare panel on its original storage keys.
    fn new(
        backend: Entity<Backend>,
        group: String,
        detached: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::for_block(
            backend,
            BlockCx::first(BlockKind::CoreStatus, &group),
            detached,
            window,
            cx,
        )
    }

    /// Construct a group-scoped Core Status panel and its table/tree state.
    ///
    /// Args:
    ///     backend: Shared terminal backend.
    ///     block: Window group and instance that define the core scope.
    ///     detached: Whether widths and presentation mode use the detached-window persistence keys.
    ///     window: Host window used to build the toolbar search field.
    ///     cx: View context used for observers and child entities.
    ///
    /// Returns:
    ///     A panel restored to its saved presentation, or Flat when no usable mode was stored.
    pub(crate) fn for_block(
        backend: Entity<Backend>,
        block: BlockCx,
        detached: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        crate::shell::editor::gate::on_begin(
            &block,
            &backend,
            window.window_handle(),
            cx,
            |this, _| {
                this.warn_cfg_open = false;
                this.editing = None;
            },
        );
        let weak = cx.weak_entity();
        let hosts = cx.default_global::<StatusHosts>();
        hosts.0.retain(|(_, panel)| panel.upgrade().is_some());
        hosts.0.push((window.window_handle().window_id(), weak));
        let core_status_revision = backend.read(cx).core_status_revision.clone();
        cx.observe(&core_status_revision, |this, _, cx| {
            let _stall =
                crate::diag::stall::span(crate::diag::stall::StallKind::Observe, "core-status");
            this.refresh_sample(cx);
        })
        .until_release(cx);

        // Update transitions remain immediate. Other status, history, and age changes are read
        // from the dedicated sample above, independent of general backend notifications.
        cx.observe(&backend, |this, backend, cx| {
            this.take_updates_request(cx);
            let update_rev = backend.read(cx).session.core_update_rev();
            let history_rev = backend.read(cx).session.core_update_history_rev();
            let locale = rust_i18n::locale();
            let update_changed = update_rev != this.last_update_rev
                || history_rev != this.last_history_rev
                || this.last_locale.as_str() != &*locale;
            if !update_changed {
                return;
            }
            this.last_update_rev = update_rev;
            this.last_history_rev = history_rev;
            this.last_locale = locale.to_string();
            this.refresh_sample(cx);
        })
        .until_release(cx);

        let display_time_revision = backend.read(cx).display_time_revision.clone();
        cx.observe(&display_time_revision, |this, _revision, cx| {
            this.refresh_sample(cx);
        })
        .until_release(cx);
        let workspace_revision = backend.read(cx).workspace_revision();
        cx.observe(&workspace_revision, |this, _revision, cx| {
            this.refresh_sample(cx);
        })
        .until_release(cx);
        let core_filter_revision = backend.read(cx).core_filter_revision();
        cx.observe(&core_filter_revision, |this, _revision, cx| {
            this.adopt_broadcast_core_filter(cx)
        })
        .until_release(cx);

        // Off-thread, like every other exchange-logo call site: `prewarm` decodes the shipped SVGs
        // and would block the first frame if it ran on the render thread.
        cx.spawn(async move |view, cx| {
            cx.background_spawn(async { crate::media::exchange_logos::prewarm() })
                .await;
            cx.update(|cx| {
                let _ = view.update(cx, |this, cx| {
                    this.exchange_logos_ready = true;
                    cx.notify();
                });
            });
        })
        .detach();

        let widths_id = block.table_id("core-status-table", detached);
        let flat_sort = ordering::restore_flat_sort(crate::persistence::table_persist::saved_sort(
            backend.read(cx),
            &widths_id,
        ));
        // Restore only: writing the resolved code back here would insert an entry for every context
        // on first launch and arm a layout flush merely by opening the panel.
        let mode = if moon_core::config::presets::ids::is_copy(&block.name) {
            crate::persistence::table_persist::core_status_mode(
                backend.read(cx),
                &block.table_id("core-status-mode", detached),
            )
        } else {
            crate::persistence::table_persist::core_status_mode(
                backend.read(cx),
                &mode_ctx_id(detached),
            )
        }
        .map_or_else(CoreStatusMode::default, CoreStatusMode::from_code);
        let saved_widths = crate::persistence::table_persist::saved(backend.read(cx), &widths_id);
        let saved_order = crate::persistence::table_persist::restored_order(
            backend.read(cx),
            &widths_id,
            table::order_keys(),
        );
        let flat_order_seen = saved_order.clone();
        let table_state = cx.new(|_| {
            let mut s = MoonDataTableState::new();
            s.column_widths = saved_widths;
            s.column_order = saved_order;
            if let Some((key, ascending)) = &flat_sort {
                s.set_sort(key.clone(), *ascending);
            }
            s
        });
        crate::persistence::table_persist::TableBinding::observe_writes(&block, || {
            cx.observe(&table_state, |this, state, cx| {
                // The removal notifies again and this observer persists on that pass, so the filler's
                // transient width never reaches the saved layout.
                if this.forget_fill_width(&state, cx) {
                    return;
                }
                crate::persistence::table_persist::persist(
                    &this.backend,
                    &this.widths_id,
                    &state,
                    cx,
                );
                let id = this.widths_id.clone();
                if this.block.save_order(
                    &this.backend,
                    Some(&this.sel_cores),
                    &state,
                    this.order_seen.entry(id.clone()).or_default(),
                    cx,
                ) {
                    return;
                }
                crate::persistence::table_persist::persist_order(
                    &this.backend,
                    &id,
                    &state,
                    this.order_seen.entry(id.clone()).or_default(),
                    cx,
                );
            })
        });
        let warn_table_state = ordered_log_state(
            cx,
            &backend,
            &block,
            "core-status-warnings",
            detached,
            warnings::ORDER_KEYS,
            None,
        );
        let problems_sort_id = block.table_id("core-status-problems", detached);
        let problems_sort = problems::restore_problems_sort(
            crate::persistence::table_persist::saved_sort(backend.read(cx), &problems_sort_id),
        );
        // The arrow shows the saved choice, or newest-confirmation-first when nothing was saved.
        // The default is not written here: opening the panel must not arm a layout flush.
        let problems_arrow = problems::shown_sort(problems_sort.as_ref());
        let problems_table_state = ordered_log_state(
            cx,
            &backend,
            &block,
            "core-status-problems",
            detached,
            problems::ORDER_KEYS,
            Some((&problems_arrow.0, problems_arrow.1)),
        );
        let updates_table_state = ordered_log_state(
            cx,
            &backend,
            &block,
            "core-status-updates",
            detached,
            updates_list::ORDER_KEYS,
            None,
        );
        let mut order_seen = HashMap::new();
        order_seen.insert(widths_id.clone(), flat_order_seen);
        order_seen.insert(
            block.table_id("core-status-warnings", detached),
            warn_table_state.read(cx).column_order.clone(),
        );
        order_seen.insert(
            block.table_id("core-status-problems", detached),
            problems_table_state.read(cx).column_order.clone(),
        );
        order_seen.insert(
            block.table_id("core-status-updates", detached),
            updates_table_state.read(cx).column_order.clone(),
        );
        let search_input = cx.new(|cx| MoonInputState::new(window, cx));
        cx.subscribe(&search_input, |this, state, event: &MoonInputEvent, cx| {
            if matches!(event, MoonInputEvent::Change) {
                this.set_search(state.read(cx).value().to_string(), cx);
            }
        })
        .detach();
        let focus = cx.focus_handle();

        let group = block.group.clone();
        let mut this = Self {
            block: crate::persistence::table_persist::TableBinding::new(block, backend.read(cx)),
            backend,
            group,
            sel_cores: HashSet::new(),
            core_selection: RowSelection::default(),
            problems_picked: None,
            last_update_rev: 0,
            last_history_rev: 0,
            sample_gate: crate::panels::RenderGate::default(),
            last_locale: rust_i18n::locale().to_string(),
            has_warn: false,
            detached,
            chart_window: ChartWindow::default(),
            chart: chart_follow::ChartFollow::default(),
            cached_rows: Rc::new(Vec::new()),
            rows_generation: 0,
            flat_cache: std::cell::RefCell::new(cache::FlatViewCache::default()),
            frame: std::cell::RefCell::new(frame_cache::FrameCache::default()),
            cached_groups: Rc::new(Vec::new()),
            cached_alarm_starts: Rc::new(Vec::new()),
            alarms: warnings::AlarmsList::default(),
            warn_reads: cache::WarnReadCache::default(),
            warn_read_task: None,
            warn_scroll: moon_ui::MoonVirtualListScrollHandle::new(),
            ip_masked: false,
            health_filter: None,
            search_input,
            search_query: String::new(),
            editing: None,
            edit_input: None,
            flat_sort,
            problems_sort,
            exchange_logos_ready: false,
            mode,
            table_state,
            order_seen,
            warn_table_state,
            problems_table_state,
            updates_table_state,
            warn_cfg_open: false,
            attention: 0,
            flat_measured_w: 0.0,
            flat_fill: None,
            servers_measured_w: 0.0,
            toolbar_measured_w: 0.0,
            widths_id,
            // Placeholder: no preset, nothing configured — reads as "nothing hidden" until the
            // `rebuild_cache` call below fills it in from the real membership boundary.
            cached_scope_marker: ScopeMarker::new(None, 0, 0),
            dock: None,
            focus,
        };
        this.observe_block(cx);
        this.set_block(this.block.clone(), cx);
        this.take_updates_request(cx);
        this
    }

    /// Only the first live Status panel can consume an Updates request and reveal its tab.
    fn take_updates_request(&mut self, cx: &mut Context<Self>) {
        if self.block.is_preview() || moon_core::config::presets::ids::is_copy(&self.block.name) {
            return;
        }
        let group = self.group.clone();
        let mut requested_mode = self.mode;
        let uid = self.backend.update(cx, |backend, _| {
            let mine = backend.core_status_updates_request.is_some_and(|uid| {
                backend
                    .config
                    .servers
                    .iter()
                    .any(|server| server.uid == uid && server.group == group)
            });
            open::apply_updates_request(
                &mut backend.core_status_updates_request,
                &mut requested_mode,
                mine,
            )
        });
        let Some(uid) = uid else {
            return;
        };
        self.set_mode(requested_mode, cx);
        let selected = {
            let backend = self.backend.read(cx);
            let updates = self.frame_updates(backend);
            open::updates_row_for_core(
                updates.live_rows.iter().map(|row| row.id),
                updates.history.iter().map(|record| record.core),
                uid,
            )
        };
        self.updates_table_state
            .update(cx, |state, cx| state.select_row(selected, cx));
        cx.notify();

        // Construction drains before `Panel::on_added_to` supplies the dock, so resolve it deferred.
        let view = cx.entity().downgrade();
        let backend = self.backend.clone();
        cx.defer(move |app| {
            let Some(view) = view.upgrade() else {
                return;
            };
            let dock = view.read(app).dock.clone().and_then(|dock| dock.upgrade());
            let Some(dock) = dock else {
                return;
            };
            let Some(handle) = backend.read(app).group_windows.get(&group).copied() else {
                return;
            };
            let _ = handle.update(app, |_, window, app| {
                window.activate_window();
                dock.update(app, |dock, cx| {
                    dock.activate_panel_by_name("CoreStatus", window, cx);
                });
            });
        });
    }

    /// Reconstruct a dock tab from `docks.json` using the `:dock` width context.
    pub fn restored_group(
        backend: Entity<Backend>,
        group: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new(backend, group, false, window, cx)
    }

    /// Build detached-window content, framed by `DetachedWindow`, using the `:win` width context.
    pub fn detached_group(
        backend: Entity<Backend>,
        group: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new(backend, group, true, window, cx)
    }

    /// Return whether this host draws the bottom CPU/memory/ping chart.
    ///
    /// A window always draws it. An Auto group dock tab draws it too, because Auto refuses
    /// detached windows and the tab is the only place the chart could appear — the same split the
    /// Assets panel uses for its wallets. The tab keeps its own `:dock` widths and mode: only the
    /// chart is added, so `detached` stays false and the window's memory is never shared.
    ///
    /// Args:
    ///     b: Backend snapshot holding the group's workspace mode.
    ///
    /// Returns:
    ///     `true` when the chart belongs at the bottom of this host.
    pub(super) fn chart_visible(&self, b: &Backend) -> bool {
        self.detached
            || b.workspace_mode(&self.group) == moon_core::config::WorkspaceMode::AutoTrading
    }

    /// Drop a retained width the Flat filler picked up, so it keeps taking the leftover.
    ///
    /// Why the filler must not keep one is on [`table::strip_fill_width`]. Removing it on the
    /// state change itself — never while rendering — keeps the saved layout untouched by a
    /// paint. The filler is the one the LAST frame drew; a hide or a move that changes it is
    /// caught on the next state change, which the first pointer move of any drag is.
    ///
    /// Args:
    ///     state: The Flat table state that just changed.
    ///     cx: View context used to update that state.
    ///
    /// Returns:
    ///     Whether a width was removed; the removal notifies the state again.
    fn forget_fill_width(
        &self,
        state: &Entity<MoonDataTableState>,
        cx: &mut Context<Self>,
    ) -> bool {
        let fill = self.flat_fill;
        if !fill.is_some_and(|fill| state.read(cx).column_widths.contains_key(fill)) {
            return false;
        }
        state.update(cx, |state, cx| {
            if table::strip_fill_width(&mut state.column_widths, fill) {
                cx.notify();
            }
        });
        true
    }

    /// Return the table state used by the detached window's auto-width reset button.
    pub fn table_state(&self) -> Entity<MoonDataTableState> {
        self.table_state.clone()
    }

    /// Use the same scoped, expanded rows as the visible presentation.
    pub(crate) fn report_cores(b: &Backend, windows: &[WindowId], cx: &App) -> Vec<CoreId> {
        let mut ids = Vec::new();
        if let Some(hosts) = cx.try_global::<StatusHosts>() {
            for (host, panel) in &hosts.0 {
                if windows.contains(host)
                    && let Some(view) = panel.upgrade()
                {
                    let panel = view.read(cx);
                    if panel.sample_gate.is_active() && std::ptr::eq(panel.backend.read(cx), b) {
                        match panel.mode {
                            CoreStatusMode::Problems => {
                                ids.extend(panel.frame_problems(b).rows.iter().map(|row| row.core))
                            }
                            CoreStatusMode::Warnings => ids
                                .extend(panel.alarms.episodes.iter().filter_map(|row| row.core_id)),
                            _ => ids.extend(panel.visible_cores(cx)),
                        }
                    }
                }
            }
        }
        ids
    }

    /// Let FireTest observe completed row snapshots without forcing a rebuild or repaint.
    pub(crate) fn firetest_rows_generation(&self) -> u64 {
        self.rows_generation
    }
}
