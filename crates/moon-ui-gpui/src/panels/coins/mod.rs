//! Coins dock panel: the chart core's markets with selectable Screener columns.
//!
//! The single-core Screener projection respects the core's Compact catalogue and its own
//! account. A row click always opens that member's market, even on a shared provider.

mod facts;

mod block;

use crate::panels::instance::BlockCx;
use crate::panels::instance::PanelSubscription as _;
use moon_core::config::presets::ids::BlockKind;
use std::collections::HashSet;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::feed::ConnStatus;
use moon_core::session::CoreId;
use moon_ui::{
    MoonDataCell, MoonDataRow, MoonDataTable, MoonDataTableColumn, MoonDataTableState, MoonPalette,
    Panel, PanelEvent, PanelState, v_flex,
};
use rust_i18n::t;

use crate::Backend;
use crate::design;
use crate::panels::RenderGate;
use crate::panels::common::GateStep;
use crate::persistence::table_persist;
use crate::screener::{ColumnChoice, OrderCountMemo, table};
use crate::workspace::scope_marker::ScopeMarker;
use facts::{CoinsState, Generation, Sort};

/// Stable panel identity: the persistence key preset files refer to. Never translated.
pub(crate) const PANEL_NAME: &str = "Coins";

/// Stable across preset rebuilds, with separate dock and window preferences.
const TABLE_ID: &str = "coins-table";

/// The Coins dock panel.
pub struct CoinsPanel {
    block: crate::persistence::table_persist::TableBinding,
    backend: Entity<Backend>,
    group: String,
    focus: FocusHandle,
    table_state: Entity<MoonDataTableState>,
    col_order_cache: Vec<SharedString>,
    /// The accepted publication and the display order shared by painting and clicks.
    rows: Rc<Vec<table::Entry>>,
    order: Rc<Vec<usize>>,
    order_counts: OrderCountMemo,
    visible: HashSet<String>,
    /// Rows stay visible across catalog updates for the same core.
    loaded_for: Option<CoreId>,
    /// The generation a scan started now would carry.
    current: Option<Generation>,
    /// Bumped when the catalog or the workspace moves, so a scan started before is dropped.
    revision: u64,
    table_id: String,
    sort: Sort,
    gate: RenderGate,
    scan: Option<Task<()>>,
    /// A rescan was asked for while one ran; it starts when that one finishes.
    rescan_pending: bool,
}

impl CoinsPanel {
    /// Restore the host's sort before the first scan so its rows and header arrow agree.
    pub fn new(
        backend: Entity<Backend>,
        group: String,
        detached: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::for_block(
            backend,
            BlockCx::first(BlockKind::Coins, &group),
            detached,
            cx,
        )
    }

    /// Pick the scan scope before scheduling any work for a new scene panel.
    pub(crate) fn for_block(
        backend: Entity<Backend>,
        block: BlockCx,
        detached: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let group = block.group.clone();
        let table_id = block.table_id(TABLE_ID, detached);
        let visible = facts::visible_columns(table_persist::visible(backend.read(cx), &table_id));
        let sort = Sort::restore(
            table_persist::saved_sort(backend.read(cx), &table_id),
            &visible,
        );
        let table_state = cx.new(|_| {
            let mut s = MoonDataTableState::new();
            s.set_sort(sort.key, !sort.desc);
            s
        });
        // Core switches, connects and disconnects arrive with the backend's notify; the gate
        // keeps that at most a few times a second.
        cx.observe(&backend, |this, _, cx| this.tick(cx))
            .until_release(cx);
        let b = backend.read(cx);
        let (market_data, catalog, workspace) = (
            b.market_data_revision(),
            b.market_catalog_revision(),
            b.workspace_revision(),
        );
        // Market data moves many times a second; the gate turns that into one scan a second.
        cx.observe(&market_data, |this, _, cx| this.tick(cx))
            .until_release(cx);
        cx.observe(&catalog, |this, _, cx| this.bump_revision(cx))
            .until_release(cx);
        cx.observe(&workspace, |this, _, cx| this.bump_revision(cx))
            .until_release(cx);
        crate::persistence::table_persist::TableBinding::observe_writes(&block, || {
            cx.observe(&table_state, |this, state, cx| {
                if this.block.writes_block(this.backend.read(cx)) {
                    table_persist::persist(&this.backend, &this.table_id, &state, cx);
                    this.block.save_order(
                        &this.backend,
                        None,
                        &state,
                        &mut this.col_order_cache,
                        cx,
                    );
                }
            })
        });
        let mut this = Self {
            col_order_cache: Vec::new(),
            block: crate::persistence::table_persist::TableBinding::new(block, backend.read(cx)),
            backend,
            group,
            focus: cx.focus_handle(),
            table_state,
            rows: Rc::new(Vec::new()),
            order: Rc::new(Vec::new()),
            order_counts: OrderCountMemo::default(),
            visible,
            loaded_for: None,
            current: None,
            revision: 0,
            table_id,
            sort,
            gate: RenderGate::default(),
            scan: None,
            rescan_pending: false,
        };
        this.observe_block(cx);
        this.set_block(this.block.clone(), cx);
        this
    }

    /// The core this panel follows, `None` when the window has none.
    fn followed_core(&self, b: &Backend) -> Option<CoreId> {
        let main = b.main_chart_target_ref(&self.group).map(|(core, _)| core);
        let scope = self
            .block
            .scope(b, crate::workspace::RetainedCoreScope::All);
        if scope.is_auto_core() || self.block.entry(b).is_some() {
            return main
                .filter(|id| scope.contains(*id))
                .or_else(|| {
                    b.active_trade_core(&self.group)
                        .filter(|id| scope.contains(*id))
                })
                .or_else(|| scope.ids().first().copied());
        }
        facts::chart_core(
            main,
            main.is_some_and(|c| b.core_displayed_in_group(&self.group, c)),
            b.active_trade_core(&self.group),
        )
    }

    /// The generation a scan started now would carry.
    fn current_generation(&self, cx: &App) -> Option<Generation> {
        self.followed_core(self.backend.read(cx))
            .map(|core| Generation {
                core,
                revision: self.revision,
            })
    }

    /// A backend or market-data notify: rescan when the followed core changed, else once a second.
    fn tick(&mut self, cx: &mut Context<Self>) {
        let sig = self.current_generation(cx).map_or(0, |g| g.core + 1);
        if self.gate.step(sig, moon_chart::paint::now_unix_ms()) != GateStep::Idle {
            self.refresh(cx);
        }
    }

    /// The catalog or workspace moved: a running scan's result is stale.
    fn bump_revision(&mut self, cx: &mut Context<Self>) {
        self.revision = self.revision.wrapping_add(1);
        self.refresh(cx);
    }

    /// Re-read the followed core; a switch clears the shown rows before the new scan returns.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let generation = self.current_generation(cx);
        if generation.map(|g| g.core) != self.current.map(|g| g.core) {
            self.rows = Rc::new(Vec::new());
            self.order = Rc::new(Vec::new());
            self.loaded_for = None;
        }
        self.current = generation;
        self.request_scan(cx);
        cx.notify();
    }

    /// Scan now, or once the running scan finishes.
    fn request_scan(&mut self, cx: &mut Context<Self>) {
        if self.block.preview_covered() || self.gate.defer_if_inactive() {
            return;
        }
        if self.scan.is_some() {
            self.rescan_pending = true;
            return;
        }
        let Some(generation) = self.current else {
            return;
        };
        let b = self.backend.read(cx);
        let source = b.session.market_source();
        let core = generation.core;
        let name = b
            .session
            .sessions()
            .iter()
            .find(|s| s.id == core)
            .map_or_else(|| core.to_string(), |s| s.name.clone());
        let venue = b
            .session
            .core_venues()
            .get(&core)
            .map(crate::screener::entry_venue)
            .unwrap_or_default();
        let store = b.session.store();
        self.order_counts
            .update_fleet_epoch(store.time_offset_epoch());
        let counts = store.core(core).map(|data| {
            self.order_counts
                .counts(core, data.orders_table_rev, &data.orders)
        });
        let detailed = facts::needs_member_rows(&self.visible);
        let sort = self.sort;
        self.scan = Some(cx.spawn(async move |this, cx| {
            let (rows, order) = cx
                .background_spawn(async move {
                    let markets = if detailed {
                        // Only a provider with a catalog may supply member rows, as in
                        // `openable_market_rows`.
                        source
                            .catalog_revision(core)
                            .map_or_else(Vec::new, |revision| {
                                let rows = source.screener_rows(revision.0, &[core]);
                                if source.catalog_revision(core) == Some(revision) {
                                    rows
                                } else {
                                    Vec::new()
                                }
                            })
                    } else {
                        source
                            .openable_market_rows(core)
                            .into_iter()
                            .map(Into::into)
                            .collect()
                    };
                    let name = SharedString::from(name);
                    let rows: Vec<_> = markets
                        .into_iter()
                        .map(|mut row| {
                            row.orders = counts
                                .as_ref()
                                .and_then(|c| c.get(&row.market))
                                .copied()
                                .unwrap_or_default();
                            table::Entry::single(row, name.clone(), venue.clone())
                        })
                        .collect();
                    let order = facts::sorted_indices(&rows, sort);
                    (rows, order)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.scan = None;
                // Checked against the live chart core, not the cached one: a switch inside the
                // repaint gate's floor must not let the old core's rows publish.
                this.current = this.current_generation(cx);
                if facts::accept_scan(this.current, generation) {
                    // A header click during the scan applies to the new rows before publication.
                    this.order = Rc::new(if this.sort == sort {
                        order
                    } else {
                        facts::sorted_indices(&rows, this.sort)
                    });
                    this.rows = Rc::new(rows);
                    this.loaded_for = Some(generation.core);
                    cx.notify();
                }
                if std::mem::take(&mut this.rescan_pending) {
                    this.request_scan(cx);
                }
            });
        }));
    }

    /// Rebuild the index without persisting an inherited sort correction from the scene.
    fn apply_sort(&mut self, sort: Sort, cx: &mut Context<Self>) {
        self.sort = sort;
        if !self.block.is_preview() {
            table_persist::set_sort(&self.backend, &self.table_id, Some(sort.preference()), cx);
        }
        self.table_state.update(cx, |s, cx| {
            s.set_sort(sort.key, !sort.desc);
            cx.notify();
        });
        self.order = Rc::new(facts::sorted_indices(&self.rows, sort));
        cx.notify();
    }

    /// Keep a visible sort indicator and persist the selected set outside the preset payload.
    fn choose_columns(&mut self, choice: ColumnChoice, cx: &mut Context<Self>) {
        let had_member_rows = facts::needs_member_rows(&self.visible);
        facts::choose_columns(&mut self.visible, choice);
        let keys = self.columns().map(|c| c.0.to_string()).collect();
        self.block
            .set_visible(&self.backend, None, &self.table_id, keys, cx);
        self.reconcile_columns(had_member_rows, matches!(choice, ColumnChoice::Default), cx);
    }

    /// Local and inherited visibility changes need the same sort fallback and scan inputs.
    fn reconcile_columns(
        &mut self,
        had_member_rows: bool,
        reset_sort: bool,
        cx: &mut Context<Self>,
    ) {
        if reset_sort || !self.visible.contains(self.sort.key) {
            self.apply_sort(Sort::restore(None, &self.visible), cx);
        }
        if !had_member_rows && facts::needs_member_rows(&self.visible) {
            // Market-only rows cannot supply the newly visible account or listing data.
            self.loaded_for = None;
            self.bump_revision(cx);
        } else {
            cx.notify();
        }
    }

    /// Header, row cells and persisted keys must agree on canonical order.
    fn columns(&self) -> impl Iterator<Item = &'static table::ColDef> + '_ {
        facts::columns().filter(|col| self.visible.contains(col.0))
    }

    /// The Screener's chooser without its window-specific grouping and selection options.
    fn columns_menu(&self, cx: &Context<Self>) -> moon_ui::MoonDropdown {
        let view = cx.entity();
        crate::screener::columns_menu(
            "coins-columns",
            facts::columns(),
            &self.visible,
            [],
            move |choice, _, app| view.update(app, |this, cx| this.choose_columns(choice, cx)),
            None,
            cx,
        )
    }
}

/// Keep compact captions on the narrow dock, with the Screener's exact labels on hover.
fn column_def(def: &table::ColDef) -> MoonDataTableColumn {
    let title = SharedString::from(def.1);
    let compact = match def.0 {
        "coin" => t!("dock.coins.coin").to_string(),
        "d3h" => t!("dock.coins.d3h").to_string(),
        "d24h" => t!("dock.coins.d24h").to_string(),
        _ => return table::table_column(def, title),
    };
    table::table_column(def, compact.into()).tooltip(title)
}

impl EventEmitter<PanelEvent> for CoinsPanel {}

impl Focusable for CoinsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Panel for CoinsPanel {
    /// Keep a weak view for the scene without changing the dock's ownership.
    fn on_added_to(
        &mut self,
        dock: gpui::WeakEntity<moon_ui::DockArea>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        crate::panels::instance::live::attached(&self.block.name, &dock, cx);
    }

    fn panel_name(&self) -> &'static str {
        PANEL_NAME
    }
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        crate::persistence::panel_meta::tab_label(self.panel_name())
    }
    /// Coalesces hidden-tab work into one scan when the panel becomes visible.
    /// Cancel even the first scan if a scene starts on another tab.
    fn set_active(&mut self, active: bool, _window: &mut Window, cx: &mut Context<Self>) {
        crate::panels::instance::live::set_active(active, cx);
        if self.block.is_preview() && !active {
            self.scan = None;
            self.rescan_pending = false;
            self.gate.set_active(false);
            self.gate.defer_if_inactive();
            return;
        }
        if self.gate.set_active(active) {
            self.refresh(cx);
        }
    }
    fn closable(&self, _cx: &App) -> bool {
        true
    }
    /// Respect the title choice of this instance when it stands alone.
    fn show_dock_header(&self, cx: &App) -> bool {
        self.block.dock_header(self.backend.read(cx))
    }
    fn detachable(&self, _cx: &App) -> bool {
        true
    }
    fn title(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        crate::persistence::panel_meta::panel_title(self.panel_name())
    }
    fn dump(&self, _cx: &App) -> PanelState {
        crate::persistence::dock_persist::panel_state_with_group(PANEL_NAME, &self.group)
    }
}

impl Render for CoinsPanel {
    /// Resolve the live core before displaying any cached rows or pending scan.
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let b = self.backend.read(cx);
        // The live chart core, so a switch shows its own state at once rather than the cached one.
        let core = self.followed_core(b);
        let chart = b
            .main_chart_target_ref(&self.group)
            .map(|(core, market)| (core, market.to_string()));
        let connected = core.is_some_and(|c| {
            b.session
                .store()
                .core(c)
                .is_some_and(|d| d.status == ConnStatus::Ready)
        });
        let core_name = core.map(|c| {
            b.session
                .sessions()
                .iter()
                .find(|s| s.id == c)
                .map_or_else(|| c.to_string(), |s| s.name.clone())
        });
        let venue = core.and_then(|c| b.session.core_venues().get(&c));
        let private_exchange = venue.is_some_and(crate::problem_report::covers::private_venue);
        let exchange = venue.map(crate::controls::venue_label).unwrap_or_default();
        let state = facts::state(core_name.as_deref(), connected, self.loaded_for == core);
        let backend = self.backend.clone();
        let group = self.group.clone();
        let rows = self.rows.clone();
        let (count_text, exchange_text) = facts::footer(rows.len(), &exchange);
        let has_rows = !rows.is_empty();
        let missing = if !has_rows {
            self.block.missing(
                b,
                &self
                    .block
                    .scope(b, crate::workspace::RetainedCoreScope::All),
            )
        } else {
            None
        };
        let view = cx.entity();
        let body = match &state {
            CoinsState::NoCore => {
                let scope = b.group_workspace_scope(&self.group);
                let marker = ScopeMarker::new(
                    Some(b.workspace_mode(&self.group)),
                    scope.membership_shown(),
                    scope.membership_total(),
                );
                no_core_message(marker, p, cx).into_any_element()
            }
            CoinsState::Loading => {
                message(t!("dock.coins.loading").to_string(), p, cx).into_any_element()
            }
            CoinsState::Offline(name) => {
                let label = t!("dock.coins.offline", core = name).to_string();
                use crate::problem_report::covers::{Alias, Kind, covered_span, covered_whole};
                let text = match (core, label.find(name.as_str())) {
                    (Some(id), Some(start)) => covered_span(
                        Kind::Name(Alias::Core(id)),
                        label,
                        start..start + name.len(),
                    ),
                    _ => covered_whole(label),
                };
                message(text, p, cx).into_any_element()
            }
            CoinsState::Rows => {
                let click_rows = rows.clone();
                let order = self.order.clone();
                let click_order = order.clone();
                let columns: Rc<Vec<_>> = Rc::new(self.columns().collect());
                let row_columns = columns.clone();
                // Exchange captions without logos: this panel loads none.
                let style = table::RowStyle::new(cx, false);
                crate::panels::common::whole_rows::host(
                    "coins-table-host",
                    rows.is_empty(),
                    t!("screener.empty_no_data").to_string(),
                    p,
                    (&self.backend, &self.block),
                    None,
                    MoonDataTable::new(TABLE_ID, order.len(), move |ix, _w, _app| {
                        let row = match order.get(ix).and_then(|i| rows.get(*i)) {
                            Some(entry) => table::coins_row(entry, &row_columns, &style).selected(
                                facts::is_chart_row(
                                    &entry.row,
                                    chart.as_ref().map(|(c, m)| (*c, m.as_str())),
                                ),
                            ),
                            None => {
                                MoonDataRow::new(row_columns.iter().map(|_| MoonDataCell::text("")))
                            }
                        };
                        #[cfg(test)]
                        let row = crate::panels::common::whole_rows::observe(ix, row);
                        row
                    })
                    .columns(columns.iter().map(|def| column_def(def)))
                    .state(&self.table_state)
                    .style(design::table_style(p))
                    // The only highlight is the chart coin, keyed by (core, market) on the row;
                    // the table's own selection is a line index that would mark another coin after
                    // a re-sort, so the table owns none.
                    .controlled_row_selection(true)
                    .on_select_row(move |ix, _w, app| {
                        let Some(entry) = click_order.get(ix).and_then(|i| click_rows.get(*i))
                        else {
                            return;
                        };
                        let target = facts::click_target(&entry.row);
                        let group = group.clone();
                        backend.update(app, |b, bcx| {
                            route_click(b, &group, target, || bcx.notify());
                        });
                    })
                    .on_sort(move |key, _ascending, _w, app| {
                        view.update(app, |this, cx| {
                            let key: &str = key;
                            if let Some(col) = facts::columns().find(|c| c.0 == key)
                                && this.visible.contains(col.0)
                            {
                                this.apply_sort(facts::next_sort(this.sort, col), cx);
                            }
                        });
                    }),
                )
                .into_any_element()
            }
        };
        v_flex()
            .id(self.block.element_id("coins-panel"))
            .size_full()
            .min_h(px(0.0))
            .child(body)
            .child(
                crate::panels::common::panel_band(cx)
                    .font_family(design::ui_font())
                    .text_size(design::t_body(cx))
                    .text_color(rgb(p.text_muted))
                    .when(self.block.filters_visible(b), |band| {
                        band.child(div().flex_none().child(self.columns_menu(cx)))
                    })
                    .when_some(missing.clone(), |band, reason| {
                        band.child(crate::panels::common::whole_rows::figure(
                            div().flex_none().child(reason),
                        ))
                    })
                    .when(
                        missing.is_none() && matches!(state, CoinsState::Rows),
                        |band| {
                            band.child(crate::panels::common::whole_rows::figure(
                                div()
                                    .flex_none()
                                    .debug_selector(|| "coins-total-count".into())
                                    .child(count_text),
                            ))
                            .child(div().flex_none().child("·"))
                            .child(
                                div()
                                    .id("coins-footer-exchange")
                                    .min_w(px(0.0))
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .debug_selector(|| "coins-footer-exchange".into())
                                    .tooltip(crate::panels::common::text_tooltip_value(
                                        exchange_text.clone(),
                                    ))
                                    .child(crate::problem_report::covers::covered_if(
                                        private_exchange,
                                        exchange_text,
                                    )),
                            )
                        },
                    ),
            )
    }
}

/// Where a Coins row click opens its coin: the backend's Main-chart routing.
pub(super) trait OpenOnMain {
    /// Queue the coin on the group's Main chart; false when the group may not act on its core.
    fn open_on_main(&mut self, group: &str, target: (CoreId, String)) -> bool;
}

impl OpenOnMain for Backend {
    fn open_on_main(&mut self, group: &str, target: (CoreId, String)) -> bool {
        self.open_on_main_if_authorized(Some(group), target, false)
    }
}

/// Route a row click to the Main chart and wake ChartTabs as the Screener does: routing alone
/// only stores the request, and its observer drains it on the backend's notify.
///
/// Args:
///     backend: The routing backend.
///     group: The panel's workspace group.
///     target: The clicked row's core and market.
///     notify: Wakes the backend's observers; called only when the click was routed.
///
/// Returns:
///     Whether the click was routed.
pub(super) fn route_click(
    backend: &mut impl OpenOnMain,
    group: &str,
    target: (CoreId, String),
    notify: impl FnOnce(),
) -> bool {
    let routed = backend.open_on_main(group, target);
    if routed {
        notify();
    }
    routed
}

/// Keep the full path visible, wrapping between the page and its control in a narrow dock.
fn no_core_message(marker: ScopeMarker, p: MoonPalette, cx: &App) -> impl IntoElement {
    let hidden = marker.hides_everything();
    let (title, page, action) = facts::no_core_text(hidden);
    let content = v_flex()
        .id("coins-no-core")
        .gap_1()
        .when(hidden, |el| {
            el.tooltip(move |window, cx| {
                crate::panels::common::text_tooltip(
                    t!("workspace.scope.all_hidden_hint").to_string(),
                )(window, cx)
            })
        })
        .child(
            div()
                .debug_selector(|| "coins-no-core-title".into())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(p.text))
                .child(title),
        )
        .child(
            moon_ui::h_flex()
                .flex_wrap()
                .gap_x_1()
                .text_size(design::t_caption(cx))
                .child(
                    div()
                        .debug_selector(|| "coins-no-core-page".into())
                        .child(page),
                )
                .child(
                    div()
                        .debug_selector(|| "coins-no-core-path".into())
                        .child(action),
                ),
        );
    message(content, p, cx)
}

/// Show the current status in place of the table.
fn message(text: impl IntoElement, p: MoonPalette, cx: &App) -> impl IntoElement {
    div()
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .p_2()
        .font_family(design::ui_font())
        .text_size(design::t_body(cx))
        .text_color(rgb(p.text_muted))
        .child(text)
}

#[cfg(test)]
mod tests;
