//! Coins dock panel: the chart core's exchange coins with their 5m/15m ranges and signed 1h/24h
//! deltas, sortable by header; a row click opens the coin on the window's chart.
//!
//! Rows come from `MarketDataSource::openable_market_rows`, the same row build the Screener
//! uses narrowed to what the chart core itself can open, so the two tables cannot disagree about a
//! coin. Pure facts (followed core, state, sort, cells, footer) live in [`facts`].

mod facts;

use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::feed::ConnStatus;
use moon_core::market::ScreenerRow;
use moon_core::session::CoreId;
use moon_ui::{
    DockArea, MoonDataCell, MoonDataRow, MoonDataTable, MoonDataTableColumn, MoonDataTableState,
    MoonPalette, MoonTone, Panel, PanelEvent, PanelState, v_flex,
};
use rust_i18n::t;

use crate::Backend;
use crate::design;
use crate::panels::RenderGate;
use crate::panels::common::GateStep;
use crate::persistence::table_persist;
use crate::workspace::scope_marker::ScopeMarker;
use facts::{CellTone, CoinsState, Generation, Sort, SortKey};

/// Stable panel identity: the persistence key preset files refer to. Never translated.
pub(crate) const PANEL_NAME: &str = "Coins";

/// Stable across preset rebuilds, with separate dock and window preferences.
const TABLE_ID: &str = "coins-table";

/// Column base widths in px; together they fill the panel's 330 px minimum exactly.
fn column_width(key: SortKey) -> f32 {
    match key {
        SortKey::Coin => 78.0,
        SortKey::D5m => 60.0,
        SortKey::D15m => 63.0,
        SortKey::D1h => 64.0,
        SortKey::D24h => 65.0,
    }
}

/// The Coins dock panel.
pub struct CoinsPanel {
    backend: Entity<Backend>,
    group: String,
    focus: FocusHandle,
    dock: Option<WeakEntity<DockArea>>,
    table_state: Entity<MoonDataTableState>,
    /// Sorted rows of the last accepted scan, all stated for `loaded_for`'s core.
    rows: Rc<Vec<ScreenerRow>>,
    /// The generation the shown rows belong to; `None` before the first accepted scan.
    loaded_for: Option<Generation>,
    /// The generation a scan started now would carry.
    current: Option<Generation>,
    /// Bumped when the catalog or the workspace moves, so a scan started before is dropped.
    revision: u64,
    sort_id: String,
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
        let sort_id = table_persist::ctx_id(TABLE_ID, detached);
        let sort = Sort::restore(table_persist::saved_sort(backend.read(cx), &sort_id));
        let table_state = cx.new(|_| {
            let mut s = MoonDataTableState::new();
            s.set_sort(sort.key.key(), !sort.desc);
            s
        });
        // Core switches, connects and disconnects arrive with the backend's notify; the gate
        // keeps that at most a few times a second.
        cx.observe(&backend, |this, _, cx| this.tick(cx)).detach();
        let b = backend.read(cx);
        let (market_data, catalog, workspace) = (
            b.market_data_revision(),
            b.market_catalog_revision(),
            b.workspace_revision(),
        );
        // Market data moves many times a second; the gate turns that into one scan a second.
        cx.observe(&market_data, |this, _, cx| this.tick(cx))
            .detach();
        cx.observe(&catalog, |this, _, cx| this.bump_revision(cx))
            .detach();
        cx.observe(&workspace, |this, _, cx| this.bump_revision(cx))
            .detach();
        let mut this = Self {
            backend,
            group,
            focus: cx.focus_handle(),
            dock: None,
            table_state,
            rows: Rc::new(Vec::new()),
            loaded_for: None,
            current: None,
            revision: 0,
            sort_id,
            sort,
            gate: RenderGate::default(),
            scan: None,
            rescan_pending: false,
        };
        this.refresh(cx);
        this
    }

    /// The core this panel follows, `None` when the window has none.
    fn followed_core(&self, b: &Backend) -> Option<CoreId> {
        let main = b.main_chart_target_ref(&self.group).map(|(core, _)| core);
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
            self.loaded_for = None;
        }
        self.current = generation;
        self.request_scan(cx);
        cx.notify();
    }

    /// Scan now, or once the running scan finishes.
    fn request_scan(&mut self, cx: &mut Context<Self>) {
        if self.gate.defer_if_inactive() {
            return;
        }
        if self.scan.is_some() {
            self.rescan_pending = true;
            return;
        }
        let Some(generation) = self.current else {
            return;
        };
        let source = self.backend.read(cx).session.market_source();
        let sort = self.sort;
        self.scan = Some(cx.spawn(async move |this, cx| {
            let rows = cx
                .background_spawn(async move {
                    let mut rows = source.openable_market_rows(generation.core);
                    facts::sort_rows(&mut rows, sort);
                    rows
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.scan = None;
                // Checked against the live chart core, not the cached one: a switch inside the
                // repaint gate's floor must not let the old core's rows publish.
                this.current = this.current_generation(cx);
                if facts::accept_scan(this.current, generation) {
                    this.rows = Rc::new(rows);
                    this.loaded_for = Some(generation);
                    // A sort changed while the scan ran applies now rather than on the next scan.
                    if this.sort != sort {
                        this.resort();
                    }
                    cx.notify();
                }
                if std::mem::take(&mut this.rescan_pending) {
                    this.request_scan(cx);
                }
            });
        }));
    }

    /// Re-sort the shown rows by the current sort.
    fn resort(&mut self) {
        let mut rows = (*self.rows).clone();
        facts::sort_rows(&mut rows, self.sort);
        self.rows = Rc::new(rows);
    }

    /// Save the panel's first-click direction, which can differ from the table's default.
    fn header_clicked(&mut self, key: SortKey, cx: &mut Context<Self>) {
        self.sort = facts::next_sort(self.sort, key);
        let sort = self.sort;
        table_persist::set_sort(&self.backend, &self.sort_id, Some(sort.preference()), cx);
        self.table_state.update(cx, |s, cx| {
            s.set_sort(sort.key.key(), !sort.desc);
            cx.notify();
        });
        self.resort();
        cx.notify();
    }
}

/// One table column's definition.
fn column_def(key: SortKey) -> MoonDataTableColumn {
    let c = MoonDataTableColumn::new(
        key.key(),
        t!(key.title_key()).to_string(),
        column_width(key),
    )
    .sortable(true);
    // The short range headers carry their full name ("range 5m") on hover.
    match key {
        SortKey::Coin => c,
        SortKey::D5m => c.right().tooltip(t!("dock.coins.d5m_tip").to_string()),
        SortKey::D15m => c.right().tooltip(t!("dock.coins.d15m_tip").to_string()),
        _ => c.right(),
    }
}

/// One row's cells: ranges neutral, hour and day deltas toned by sign, a muted dash without history.
fn row_cells(row: &ScreenerRow) -> Vec<MoonDataCell> {
    SortKey::ALL
        .into_iter()
        .map(|key| {
            let (text, tone) = facts::cell(row, key);
            let cell = MoonDataCell::text(text);
            match tone {
                CellTone::Neutral => cell,
                CellTone::Positive => cell.tone(MoonTone::Positive),
                CellTone::Negative => cell.tone(MoonTone::Danger),
                CellTone::Muted => cell.tone(MoonTone::Muted),
            }
        })
        .collect()
}

impl EventEmitter<PanelEvent> for CoinsPanel {}

impl Focusable for CoinsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Panel for CoinsPanel {
    fn panel_name(&self) -> &'static str {
        PANEL_NAME
    }
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        crate::persistence::panel_meta::tab_label(self.panel_name())
    }
    /// Coalesces hidden-tab work into one scan when the panel becomes visible.
    fn set_active(&mut self, active: bool, _window: &mut Window, cx: &mut Context<Self>) {
        if self.gate.set_active(active) {
            self.refresh(cx);
        }
    }
    fn closable(&self, _cx: &App) -> bool {
        true
    }
    /// A header, tab controls and a drag handle like every ordinary panel.
    fn show_dock_header(&self, _cx: &App) -> bool {
        true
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
    fn on_added_to(
        &mut self,
        dock_area: WeakEntity<DockArea>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        self.dock = Some(dock_area);
    }
}

impl Render for CoinsPanel {
    /// Resolve the live core before displaying any cached rows or pending scan.
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let b = self.backend.read(cx);
        // The live chart core, so a switch shows its own state at once rather than the cached one.
        let live = self.current_generation(cx);
        let core = live.map(|g| g.core);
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
        let exchange = core
            .and_then(|c| {
                b.session
                    .core_venues()
                    .get(&c)
                    .map(crate::controls::venue_label)
            })
            .unwrap_or_default();
        let state = facts::state(
            core_name.as_deref(),
            connected,
            self.loaded_for.is_some() && self.loaded_for == live,
        );
        let backend = self.backend.clone();
        let group = self.group.clone();
        let rows = self.rows.clone();
        let (count_text, exchange_text) = facts::footer(rows.len(), &exchange);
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
                message(t!("dock.coins.offline", core = name).to_string(), p, cx).into_any_element()
            }
            CoinsState::Rows => {
                let click_rows = rows.clone();
                crate::panels::common::data_table_host(
                    "coins-table-host",
                    rows.is_empty(),
                    t!("dock.coins.loading").to_string(),
                    p,
                    cx,
                    MoonDataTable::new(TABLE_ID, rows.len(), move |ix, _w, _app| {
                        match rows.get(ix) {
                            Some(row) => {
                                MoonDataRow::new(row_cells(row)).selected(facts::is_chart_row(
                                    row,
                                    chart.as_ref().map(|(c, m)| (*c, m.as_str())),
                                ))
                            }
                            None => MoonDataRow::new(SortKey::ALL.map(|_| MoonDataCell::text(""))),
                        }
                    })
                    .columns(SortKey::ALL.map(column_def))
                    .state(&self.table_state)
                    .style(design::table_style(p))
                    // The only highlight is the chart coin, keyed by (core, market) on the row;
                    // the table's own selection is a line index that would mark another coin after
                    // a re-sort, so the table owns none.
                    .controlled_row_selection(true)
                    .on_select_row(move |ix, _w, app| {
                        let Some(row) = click_rows.get(ix) else {
                            return;
                        };
                        let target = facts::click_target(row);
                        let group = group.clone();
                        backend.update(app, |b, bcx| {
                            route_click(b, &group, target, || bcx.notify());
                        });
                    })
                    .on_sort(move |key, _ascending, _w, app| {
                        if let Some(key) = SortKey::from_key(key) {
                            view.update(app, |this, cx| this.header_clicked(key, cx));
                        }
                    }),
                )
                .into_any_element()
            }
        };
        v_flex().size_full().min_h(px(0.0)).child(body).child(
            crate::panels::common::panel_band(cx)
                .font_family(design::ui_font())
                .text_size(design::t_body(cx))
                .text_color(rgb(p.text_muted))
                .when(matches!(state, CoinsState::Rows), |band| {
                    band.child(div().flex_none().child(count_text))
                        .child(div().flex_none().child("·"))
                        .child(
                            div()
                                .id("coins-footer-exchange")
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .debug_selector(|| "coins-footer-exchange".into())
                                .tooltip({
                                    let tip = exchange_text.clone();
                                    move |_window, cx| {
                                        cx.new(|_| moon_ui::MoonTooltipView::new(tip.clone()))
                                            .into()
                                    }
                                })
                                .child(exchange_text),
                        )
                }),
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

/// Keep the recovery path short at dock width and offer the full visibility instructions on hover.
fn no_core_message(marker: ScopeMarker, p: MoonPalette, cx: &App) -> impl IntoElement {
    let hidden = marker.hides_everything();
    let (title, path) = facts::no_core_text(hidden);
    let content = v_flex()
        .id("coins-no-core")
        .gap_1()
        .when(hidden, |el| {
            el.tooltip(|_, cx| {
                cx.new(|_| {
                    moon_ui::MoonTooltipView::new(t!("workspace.scope.all_hidden_hint").to_string())
                })
                .into()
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
            div()
                .debug_selector(|| "coins-no-core-path".into())
                .text_size(design::t_caption(cx))
                .child(path),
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
