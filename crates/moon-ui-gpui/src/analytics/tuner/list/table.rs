//! The strategy comparison table: the list card (header + filter bar + virtual list),
//! one row per strategy group, and the sortable column header. The controls it renders
//! under — filters, sort state, column masks — live in the parent (`list`).

use crate::problem_report::covers;
use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    MOON_SCROLLBAR_TRACK, MoonButton, MoonButtonIconSlot, MoonButtonVariant, MoonPalette,
    MoonScrollbarVisibility, MoonSize, MoonVirtualList, h_flex, v_flex,
};
use rust_i18n::t;
use std::collections::HashSet;
use std::sync::Arc;

use super::super::super::AnalyticsView;
use super::super::auto_picks::{AutoClass, AutoEmpty, AutoFilter, cell_tip};
use super::super::columns::{MetricCol, TotalRule, strategy_metric_cell, untraded_metric_cell};
use super::super::ready::ReadyFilter;
use super::super::{
    AUTO_MIN_W, AUTO_W, COL_BIT_AUTO, COL_BIT_CORE, COL_BIT_KIND, COL_BIT_LASTEDIT, COL_BIT_READY,
    CORE_MIN_W, CORE_W, CORE_W_MAX, KIND_MIN_W, KIND_W, LASTEDIT_MIN_W, LASTEDIT_W, METRIC_COLS,
    READY_MIN_W, READY_W, SORT_AUTO, SORT_CORE, SORT_KIND, SORT_LASTEDIT, SORT_NAME, SORT_READY,
    STRAT_NAME_MIN_W, StratMode, metric_bit,
};
use super::{MAX_ROWS, StratTotals};
use crate::design;
use crate::design::{moon, moon_alpha};
use moon_core::db::analytics::GroupStat;

/// The "Tuning" cell, progress line and empty states ("Entry/Exit" only).
mod ready;
/// The lines of the strategies with no trade ("Backtest" only).
mod untraded;
#[cfg(test)]
use ready::{ready_cell_el, ready_cell_text, ready_computing_el, ready_empty_el};

/// Height of one strategy row, in base px.
///
/// ONE definition because two consumers must agree exactly: the virtual list declares it as its
/// item pitch, and the row draws itself at it. Two copies of the same three numbers agree only
/// until someone edits one of them, and a pitch that disagrees with the drawn height overlaps or
/// gaps every row on screen.
fn strat_row_h(cx: &App) -> f32 {
    design::fit_h_value(cx, 25.0, 14.0, 5.5)
}

/// Standard spacing between the strategy list's fixed columns, in base UI pixels.
const COLUMN_GAP: f32 = 8.0;

/// Share the fixed-column spacing between the header, rows and rendered geometry probe.
fn fixed_columns(cx: &App) -> Div {
    h_flex()
        // Its intrinsic width includes the full core label; only the name takes surplus.
        .flex_grow_0()
        .flex_shrink_1()
        .min_w_0()
        .gap(design::ui_px(cx, COLUMN_GAP))
        .items_center()
}

/// Apply one sizing policy to body identities, sortable headings and geometry probes.
fn column_width<T: Styled + FluentBuilder>(
    column: T,
    key: &str,
    width: Option<(f32, f32)>,
    cx: &App,
) -> T {
    match width {
        Some((width, min)) => column
            .w(design::font_w_px(cx, width))
            .min_w(design::font_w_px(cx, min))
            .when(key == SORT_CORE, |column| {
                column
                    .flex_basis(design::font_w_px(cx, width.min(CORE_W_MAX)))
                    .max_w(design::font_w_px(cx, width))
            })
            .flex_grow(if key == SORT_CORE { 1.0 } else { 0.0 })
            .flex_shrink_1(),
        None => column
            .flex_1()
            .flex_basis(design::font_w_px(cx, STRAT_NAME_MIN_W))
            .min_w_0(),
    }
}

/// Give the left-aligned date the same font-scaled gutter as numeric neighbours.
/// Right-aligned numeric cells already reserve this space inside their measured widths.
fn lastedit_spacing<T: Styled>(column: T, cx: &App) -> T {
    column.ml(design::font_w_px(cx, METRIC_COL_GUTTER))
}

impl AnalyticsView {
    /// Render the list, including a distinct waiting state while tape filling delays readiness.
    ///
    /// Args:
    ///     p: Runtime palette used by the card and row renderer.
    ///     window: Analytics window used by retained controls and row actions.
    ///     cx: View context used to read state and build the virtual row factory.
    ///
    /// Returns:
    ///     The complete strategy-list card with retained vertical scroll state.
    pub(in crate::analytics::tuner) fn strat_list_card(
        &mut self,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Resolved once for the whole list and captured by value into the row factory: a
        // per-cell lookup would clone the theme tokens twice for every drawn row × column.
        let scale = design::font_scale(cx);
        // The numeric columns' content-measured widths, cached exactly like `core_w` below:
        // `strat_metric_w` documents the cache and its invalidation; this match is only its read.
        let metric_widths = cached_metric_widths(
            &mut self.strat_metric_w,
            self.strategy_data
                .data()
                .map(|data| data.strategies.as_slice()),
            cx,
        );
        // The core column's content-measured width, computed once here and handed to both the
        // header and every row so they cannot disagree within a frame. `strat_core_w` documents
        // the cache and how it is invalidated; this match is only its read.
        let core_w = match self.strat_core_w {
            Some((s, w)) if s == scale => w,
            _ => {
                let w = self
                    .strategy_data
                    .data()
                    .map(|d| core_col_w(&d.strategies, scale, cx))
                    .unwrap_or(CORE_W)
                    .max(core_col_w(self.untraded_source(), scale, cx));
                self.strat_core_w = Some((scale, w));
                w
            }
        };
        // The batch auto-pick follows the list: arm it before reading the rows it annotates.
        self.ensure_auto_picks(cx);
        // So does the readiness pass, on "Entry/Exit".
        self.ensure_ready_pass(cx);
        // And the strategies with no trade, on "Backtest".
        self.ensure_untraded(cx);
        // The filter bar creates the search input (needs &mut) — build it before the immutable
        // data read below.
        let filter_bar = self.strat_filter_bar(p, window, cx);
        // Clone the Arc out of the load state first: the memo below takes `&mut self`, so it
        // cannot run while a borrow into `strategy_data` is alive.
        let data = self
            .strategy_data
            .view(|d| d.strategies.is_empty() && self.untraded_source().is_empty())
            .map(Arc::clone);
        let (list, total, shown, pool): (AnyElement, usize, usize, super::ListCounts) = match data {
            Ok(d) => {
                // Filter + sort per the bar, memoized; count reflects the filtered set.
                let total = self.ensure_visible(&d.strategies).len();
                let pool = self
                    .strat_visible
                    .as_ref()
                    .map(|v| v.pool)
                    .unwrap_or_default();
                let shown = total.min(MAX_ROWS);
                // The strategies with no trade follow, and are no part of the counts.
                let lines = shown + self.untraded_lines();
                let empty_face = self.auto_picks.empty_face(self.auto_filter());
                let ready_face = self.ready.empty_face(self.ready_filter());
                if lines == 0
                    && self.strat_conditions.applied() > 0
                    && super::conditions_clear_restores_rows(
                        pool,
                        ready_face == Some(AutoEmpty::Computing)
                            || empty_face == Some(AutoEmpty::Computing),
                    )
                {
                    (self.conditions_empty(p, cx), 0, 0, pool)
                } else if lines == 0 && ready_face == Some(AutoEmpty::Computing) {
                    // The readiness pass has not answered yet: "none can be tuned" would be
                    // a guess. The rows appear as the pass counts them.
                    (
                        ready::ready_computing_el(self.ready.waiting_for_tape(), p, cx),
                        0,
                        0,
                        pool,
                    )
                } else if lines == 0 && ready_face == Some(AutoEmpty::NoFinding) {
                    (self.ready_empty_state(p, cx), 0, 0, pool)
                } else if lines == 0 && empty_face == Some(AutoEmpty::Computing) {
                    // The batch has not answered yet: "no strategy has a finding" would be a
                    // guess. The rows appear as soon as it lands; the progress line says how far.
                    (auto_computing_el(p, cx), 0, 0, pool)
                } else if lines == 0 && empty_face == Some(AutoEmpty::NoFinding) {
                    // The auto-pick filter emptied the list: name the settings that produced
                    // that answer and offer the one click that undoes it.
                    (self.auto_empty_state(p, cx), 0, 0, pool)
                } else if lines == 0 {
                    // Raw data exists but the filters/search matched nothing — say so instead
                    // of leaving a blank area.
                    let note = div()
                        .w_full()
                        .p(design::ui_px(cx, 18.0))
                        .font_family(design::ui_font())
                        .text_center()
                        .text_color(moon(p.text_muted))
                        .child(t!("analytics.strat.no_match").to_string());
                    (note.into_any_element(), 0, 0, pool)
                } else {
                    // The factory runs only for rows on screen, bounding the work triggered by
                    // `.hover()` notifications even though rows have no entity of their own.
                    let weak = cx.entity().downgrade();
                    let row_metric_widths = Arc::clone(&metric_widths);
                    (
                        MoonVirtualList::new(
                            "an-strat-rows",
                            lines,
                            strat_row_h(cx),
                            move |ix, _w, app| {
                                weak.upgrade()
                                    .and_then(|e| {
                                        // Rows AND their order are read from the view in one
                                        // go, so an index can never be applied to a group set
                                        // it was not computed against.
                                        let view = e.read(app);
                                        let all = &view.strategy_data.data()?.strategies;
                                        let mut traded =
                                            view.visible_indices().iter().take(MAX_ROWS);
                                        let of_untraded = ix.checked_sub(traded.len());
                                        if let Some(ix) = of_untraded {
                                            return view.untraded_line(
                                                &weak,
                                                ix,
                                                p,
                                                core_w,
                                                &row_metric_widths,
                                                app,
                                            );
                                        }
                                        let g = traded.nth(ix).and_then(|i| all.get(*i))?;
                                        Some(strategy_row(
                                            view,
                                            &weak,
                                            g,
                                            true,
                                            p,
                                            core_w,
                                            &row_metric_widths,
                                            app,
                                        ))
                                    })
                                    .unwrap_or_else(|| div().into_any_element())
                            },
                        )
                        .track_scroll(&self.strat_scroll)
                        .surface(false)
                        .border(false)
                        .radius(0.0)
                        .scrollbar_visibility(MoonScrollbarVisibility::Always)
                        .into_any_element(),
                        total,
                        shown,
                        pool,
                    )
                }
            }
            Err(crate::load_state::Note::Empty) if self.emu == Some(false) => (
                crate::panels::common::emulator_empty_action(
                    cx.listener(|this, _, _, cx| this.set_emu(Some(true), cx)),
                    cx,
                ),
                0,
                0,
                Default::default(),
            ),
            Err(note) => (
                super::super::super::note_el("an-strat-list-note", note, 18.0, p, cx),
                0,
                0,
                Default::default(),
            ),
        };

        let mode_btn = |id: &'static str, mode: StratMode, label: String| {
            let on = self.strat_mode == mode;
            MoonButton::new(id)
                .variant(if on {
                    MoonButtonVariant::Amber
                } else {
                    MoonButtonVariant::Soft
                })
                .selected(on)
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| this.set_strat_mode(mode, cx)))
                .render()
                .into_any_element()
        };

        let progress = self.auto_progress_el(p, pool, cx);
        let progress = progress.or_else(|| self.ready_progress_el(p, pool, cx));
        let selected = self.visible_target_count(self.read_core_ids());
        let counter = if selected > 1 {
            let text = t!("analytics.strat.selected_n", n = selected).to_string();
            Some((text.clone(), text, p.amber))
        } else if total > shown
            || self.auto_filter() != AutoFilter::All
            || self.ready_filter() != ReadyFilter::All
            || self.strat_conditions.applied() > 0
        {
            // Numeric conditions and the two column filters change only the shown half.
            Some((
                t!(
                    "analytics.strat.shown_compact",
                    shown = shown,
                    total = pool.total
                )
                .to_string(),
                t!("analytics.strat.shown", shown = shown, total = pool.total).to_string(),
                p.text_muted,
            ))
        } else {
            None
        };
        let toolbar = strat_toolbar(mode_btn, progress, counter, p, cx);
        // Only under drawn rows: every empty face above already says why there is nothing to
        // add up, and a row of zeros under it would contradict that sentence.
        let footer = match (&self.strat_visible, shown > 0) {
            (Some(visible), true) => Some(totals_row(
                self.strat_mode.drawn_cols(self.strat_cols()),
                &visible.totals,
                shown,
                p,
                core_w,
                &metric_widths,
                cx,
            )),
            _ => None,
        };
        // The header row stays OUTSIDE the virtual list so it cannot scroll away.
        strat_list_frame(
            p,
            toolbar,
            v_flex()
                .w_full()
                .flex_none()
                .child(filter_bar)
                .children(self.condition_chips(cx)),
            self.header_row(p, core_w, &metric_widths, cx),
            list,
            footer,
            cx,
        )
    }
}

/// Render the shared toolbar geometry used by the live card and its layout probe.
/// The progress occupies the flexible tail; only its caption yields width to the counter.
fn strat_toolbar(
    mode_btn: impl Fn(&'static str, StratMode, String) -> AnyElement,
    progress: Option<AnyElement>,
    counter: Option<(String, String, u32)>,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    let has_progress = progress.is_some();
    h_flex()
        .debug_selector(|| "an-strat-toolbar".to_string())
        .w_full()
        .flex_none()
        .px(design::ui_px(cx, 12.0))
        .py(design::ui_px(cx, 8.0))
        .items_center()
        .gap(design::ui_px(cx, 8.0))
        // Title, mode buttons and the trailing counter are all prose — no data value
        // sits in this row.
        .font_family(design::ui_font())
        .child(
            div()
                .flex_shrink_1()
                .min_w_0()
                .truncate()
                // Match the mode buttons' box so `items_center` aligns equal heights;
                // the explicit line height also contains the title glyph without a
                // low visual baseline.
                .h(design::micro_control_h(cx))
                .flex()
                .items_center()
                .text_size(design::t_title(cx))
                .line_height(design::line_px(cx, 18.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(t!("analytics.strat.title").to_string()),
        )
        // Order is deliberate and asserted by `theme_contract`: filter, then time,
        // then coin, then entry/exit, then backtest. Each id stays bound to its own mode — the
        // persisted per-axis column masks are keyed by mode, not by position.
        .child(mode_btn(
            "sm-filters",
            StratMode::Filters,
            t!("analytics.strat.mode_filter").to_string(),
        ))
        .child(mode_btn(
            "sm-time",
            StratMode::Time,
            t!("analytics.strat.mode_time").to_string(),
        ))
        .child(mode_btn(
            "sm-coins",
            StratMode::Coins,
            t!("analytics.strat.mode_coin").to_string(),
        ))
        .child(mode_btn(
            "sm-ticks",
            StratMode::Ticks,
            t!("analytics.strat.mode_ticks").to_string(),
        ))
        .child(mode_btn(
            "sm-backtest",
            StratMode::Backtest,
            t!("analytics.strat.mode_backtest").to_string(),
        ))
        .child(
            div()
                .flex_1()
                .min_w(design::ui_px(cx, 72.0))
                .children(progress),
        )
        .children({
            // In multi-select show the count (amber) so the user knows a bulk save
            // is armed; otherwise retain only the capped shown/total count.
            counter.map(|(text, tooltip, color)| {
                h_flex()
                    .id("an-strat-counter")
                    .flex_none()
                    .gap(design::ui_px(cx, 8.0))
                    .children(has_progress.then(|| design::vline(cx, 14.0, p.border)))
                    .debug_selector(|| "an-strat-counter".into())
                    .whitespace_nowrap()
                    .text_size(design::t_caption(cx))
                    .text_color(moon(color))
                    .tooltip(crate::panels::common::text_tooltip(tooltip))
                    .child(text)
            })
        })
        .into_any_element()
}

/// The strategy-list card's column: toolbar, filter bar, header, list, totals, with no status
/// slot.
///
/// The view and the layout probe both call this. A probe that draws the progress line in a
/// bare full-width box never sees the zero-width wrap that happens only inside this column.
///
/// Args:
///     p: Runtime palette for the card chrome.
///     toolbar: Title, mode buttons and the shown/total counter.
///     filter_bar: Search and the list filters.
///     header: The sortable column titles, kept outside the scroller.
///     list: The virtual rows, or the empty-state note that replaces them.
///     footer: The totals row, pinned under the scroller like the header above it; `None`
///         while the list shows an empty state.
///     cx: App, for sizing.
///
/// Returns:
///     The card (`an-strat-card`).
fn strat_list_frame(
    p: MoonPalette,
    toolbar: impl IntoElement,
    filter_bar: impl IntoElement,
    header: impl IntoElement,
    list: impl IntoElement,
    footer: Option<AnyElement>,
    cx: &App,
) -> AnyElement {
    v_flex()
        .debug_selector(|| "an-strat-card".to_string())
        .flex_1()
        .min_w_0()
        .h_full()
        .min_h_0()
        .rounded(design::ui_px(cx, 8.0))
        .bg(moon(p.panel))
        .border_1()
        .border_color(moon(p.border))
        // Facet skin: the strategy list is a card resting on the window.
        .when(design::is_facet(cx), |el| {
            design::facet_surface(el, moon_ui::MoonFacetKind::Card, cx)
        })
        .overflow_hidden()
        .child(toolbar)
        .child(filter_bar)
        .child(header)
        .child(div().w_full().flex_1().min_h_0().child(list))
        .children(footer)
        .into_any_element()
}

/// The totals row pinned under the strategy list (#1455): "Total (N)" in the name column and,
/// under each visible metric, the aggregate its [`TotalRule`] allows.
///
/// It sums EVERY row the list's filters admit, the ones past the [`MAX_ROWS`] draw cap
/// included; the label's tooltip says so, and says how many rows are drawn when the cap cuts.
/// It is not a selection and moves none: it has no click handler, and the tuning scope and the
/// right-hand card stay where they were.
///
/// The geometry is the row's: the same name/fixed-column split, the same widths and floors,
/// the same right padding for the scrollbar, so every figure stands under its column at any
/// width. A narrow host squeezes it exactly like the rows: cells truncate down to their floor
/// and carry the full value in a tooltip.
///
/// Args:
///     drawn: The columns drawn on this axis (`StratMode::drawn_cols`), the mask the rows'
///         `col_shown` reads — passed as the mask so a layout probe draws the very same row.
///     totals: The aggregate memoized with the row order.
///     shown: How many rows the list draws.
///     p: Active palette.
///     core_w: Shared measured core-column width.
///     metric_widths: Shared preferred widths of the numeric columns.
///     cx: App, for sizing.
///
/// Returns:
///     The footer row (`an-strat-totals`).
fn totals_row(
    drawn: u16,
    totals: &StratTotals,
    shown: usize,
    p: MoonPalette,
    core_w: f32,
    metric_widths: &[f32],
    cx: &App,
) -> AnyElement {
    let mut tip = t!("analytics.strat.total_tip", n = totals.rows).to_string();
    if totals.rows > shown {
        tip.push('\n');
        tip.push_str(&t!(
            "analytics.strat.total_tip_capped",
            shown = shown,
            n = totals.rows
        ));
    }
    let shows = |bit: u16| drawn & bit != 0;
    // Empty cells hold their column's place so the figures to their right stay aligned.
    let spacer = |w: f32, min: f32| {
        div()
            .w(design::font_w_px(cx, w))
            .min_w(design::font_w_px(cx, min))
            .flex_shrink_1()
    };
    h_flex()
        .debug_selector(|| "an-strat-totals".to_string())
        .w_full()
        .flex_none()
        .h(px(strat_row_h(cx)))
        .pl(design::ui_px(cx, 8.0))
        .pr(design::ui_px(cx, MOON_SCROLLBAR_TRACK) + design::ui_px(cx, 8.0))
        .gap(design::ui_px(cx, 8.0))
        .items_center()
        .justify_between()
        .when(!design::is_facet(cx), |el| el.bg(moon(p.table_head)))
        .border_t_1()
        .border_color(moon(p.border))
        // The label is the name column ITSELF, a plain text cell like the header's, not a
        // flex child inside an `h_flex` like a row's name. Nested that way, outside a virtual
        // list, the figures to its right stopped painting as soon as the card was wide enough to
        // fit them (seen live on the fixture at 2300 px; the layout bounds stayed correct).
        .child(
            column_width(
                div()
                    .id("an-strat-totals-label")
                    .debug_selector(|| "an-strat-totals-label".to_string())
                    .truncate()
                    .font_family(design::ui_font())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(moon(p.text))
                    .tooltip(crate::panels::common::text_tooltip(tip)),
                SORT_NAME,
                None,
                cx,
            )
            .child(t!("analytics.strat.total_n", n = totals.rows).to_string()),
        )
        .child(
            fixed_columns(cx)
                .children(shows(COL_BIT_KIND).then(|| spacer(KIND_W, KIND_MIN_W)))
                .children(
                    shows(COL_BIT_CORE)
                        .then(|| column_width(div(), SORT_CORE, Some((core_w, CORE_MIN_W)), cx)),
                )
                .children(
                    METRIC_COLS
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| shows(metric_bit(*i)))
                        .map(|(i, c)| totals_metric_cell(c, totals, p, metric_widths[i])),
                )
                .children(
                    shows(COL_BIT_LASTEDIT)
                        .then(|| lastedit_spacing(spacer(LASTEDIT_W, LASTEDIT_MIN_W), cx)),
                )
                .children(shows(COL_BIT_AUTO).then(|| spacer(AUTO_W, AUTO_MIN_W)))
                .children(shows(COL_BIT_READY).then(|| spacer(READY_W, READY_MIN_W))),
        )
        .into_any_element()
}

/// One totals cell, at the same measured width and with the same sign colouring and
/// truncation as [`strategy_metric_cell`] in the rows above; an empty cell keeps the width.
///
/// Args:
///     col: The metric column the cell sits under.
///     totals: The list's aggregate.
///     p: Active palette.
///     width: The column's measured width, in pixels.
///
/// Returns:
///     The cell (`an-strat-total-<column key>`).
fn totals_metric_cell(
    col: &MetricCol,
    totals: &StratTotals,
    p: MoonPalette,
    width: f32,
) -> Stateful<Div> {
    let key = col.key;
    let cell = div()
        .id(SharedString::from(format!("an-strat-total-{key}")))
        .debug_selector(move || format!("an-strat-total-{key}"))
        .w(px(width))
        .min_w_0()
        .flex_shrink_1()
        .truncate()
        .text_right();
    match totals.cell(col) {
        Some((text, signed)) => {
            let color = match signed {
                Some(value) => super::super::super::summary::sign_color(p, value),
                None => p.text_soft,
            };
            cell.text_color(moon(color))
                .tooltip(crate::panels::common::text_tooltip_value(text.clone()))
                .child(col.display(text))
        }
        None => cell,
    }
}

/// A comparison-table row; single-click selects, double-click opens its scoped report.
///
/// A free function taking a WEAK handle, not a method: `MoonVirtualList`'s row factory is
/// `'static` and outlives the render, so a strong `cx.entity()` capture would close
/// `AnalyticsView -> element -> closure -> AnalyticsView` and leak the window — the same cycle
/// `theme_contract::moon_tree_closures_hold_weak_view_handles` guards for `MoonTree`.
///
/// `core_w` and `metric_widths` are content measurements shared with the header so the two
/// geometries cannot drift.
///
/// Args:
///     view: Current Analytics state.
///     weak: Weak callback owner that avoids a retained-element cycle.
///     g: Strategy aggregate represented by the row.
///     has_trades: Whether the report has any of it; without, its figures are dashes and there is
///         no Report to open.
///     p: Active palette.
///     core_w: Shared measured core-column width.
///     metric_widths: Shared preferred widths of the formatted numeric values.
///     cx: Application context used for live gating and sizing.
///
/// Returns:
///     One virtualized strategy row.
fn strategy_row(
    view: &AnalyticsView,
    weak: &WeakEntity<AnalyticsView>,
    g: &GroupStat,
    has_trades: bool,
    p: MoonPalette,
    core_w: f32,
    metric_widths: &[f32],
    cx: &App,
) -> AnyElement {
    let metric_cell = if has_trades {
        strategy_metric_cell
    } else {
        untraded_metric_cell
    };
    // Anchor = amber; Ctrl- or Shift-selected extras = a lighter amber. The anchor drives the
    // right-hand scope (suggest/KPI/detail); extras are bulk-write addressees.
    let is_anchor = view.sel_strategy.as_ref().is_some_and(|(k, _)| *k == g.key);
    let is_extra = view.sel_extra.iter().any(|(k, _)| *k == g.key);
    let key = g.key.clone();
    // strategyid=0 = manual orders — a label instead of a bare "0" (both in the
    // row and in the selection: the tuner/dialog titles take the same one).
    let name = super::super::super::summary::strat_display(&g.name);
    let strategy_button = view.live_strategy_target(&key, cx).is_some().then(|| {
        let weak = weak.clone();
        let navigation_key = key.clone();
        div()
            .flex_none()
            .on_mouse_down(MouseButton::Left, |_, _, app| app.stop_propagation())
            .child(
                MoonButton::new(SharedString::from(format!("an-open-strategy-{}", g.key)))
                    .width(design::micro_control_h_value(cx))
                    .variant(MoonButtonVariant::Soft)
                    .size(MoonSize::Xs)
                    .leading_icon(MoonButtonIconSlot::new("icons/bot.svg").color(p.text_soft))
                    .tooltip(t!("toolbar.strategies").to_string())
                    .on_click(move |_, window, app| {
                        app.stop_propagation();
                        let navigation_key = navigation_key.clone();
                        let _ = weak.update(app, |this, cx| {
                            this.open_live_strategy(&navigation_key, window, cx);
                        });
                    })
                    .render(),
            )
    });
    // "Alive right now" indicator: ● green — present in a core and enabled,
    // ● muted — present but disabled, ○ outline — deleted from the cores.
    let alive_dot = g.alive.map(|a| {
        let dot = div()
            .flex_none()
            .w(design::ui_px(cx, 6.0))
            .h(design::ui_px(cx, 6.0))
            .rounded_full();
        match a {
            2 => dot.bg(moon(p.green)),
            1 => dot.bg(moon_alpha(p.text_muted, 0.8)),
            _ => dot.border_1().border_color(moon_alpha(p.text_muted, 0.6)),
        }
    });
    let core_text = core_label(g);
    // Cloned before the column consumes it: the context menu names the same core the row shows.
    let menu_core_name = core_text.clone();
    // The core stops at its content width; the name takes the rest of the available space.
    // The header uses the same two flex groups to keep every column aligned on resize.
    let mut row = h_flex()
        .id(SharedString::from(format!("an-strat-{}", g.key)))
        .debug_selector(|| format!("an-strat-row-{}", g.key))
        .w_full()
        .h(px(strat_row_h(cx)))
        .pl(design::ui_px(cx, 8.0))
        .pr(design::ui_px(cx, MOON_SCROLLBAR_TRACK) + design::ui_px(cx, 8.0))
        .gap(design::ui_px(cx, 8.0))
        .items_center()
        .justify_between()
        .cursor_pointer()
        .when(!design::is_facet(cx), |el| el.bg(moon(p.table_body)))
        .border_t_1()
        .border_color(moon_alpha(p.border, 0.6))
        .child(
            column_width(h_flex(), SORT_NAME, None, cx)
                .gap(design::ui_px(cx, 6.0))
                .items_center()
                .children(strategy_button)
                .children(alive_dot)
                // The basis gives the name a useful preference while both `min_w_0` calls let it
                // yield every remaining pixel to the fixed columns on a narrow host.
                .child({
                    // `strat_display` turns the manual-orders id "0" into a label. Every other
                    // string is the strategy name itself.
                    let name_el = div()
                        .id(SharedString::from(format!("an-strat-name-{}", g.key)))
                        .flex_1()
                        .min_w_0()
                        .truncate();
                    let name_el = if g.name == "0" {
                        name_el.tooltip(crate::panels::common::text_tooltip(name.clone()))
                    } else {
                        name_el.tooltip(crate::panels::common::text_tooltip_value(name.clone()))
                    };
                    covers::covered_whole(name_el.child(name.clone()))
                }),
        )
        .child(
            fixed_columns(cx)
                // Shrinkable, not rigid: the columns inside carry their own floors, so the
                // row squeezes them evenly and only overflows once every one is at its
                // floor — instead of sliding off the edge at full width.
                // Each identity/metric column renders only when its visibility bit is set
                // (column selector); the name column on the left is always shown.
                .children(view.col_shown(COL_BIT_KIND).then(|| {
                    div()
                        .w(design::font_w_px(cx, KIND_W))
                        .min_w(design::font_w_px(cx, KIND_MIN_W))
                        .flex_shrink_1()
                        .truncate()
                        .text_size(design::t_caption(cx))
                        .text_color(moon(p.text_muted))
                        .child(g.kind.clone())
                }))
                .children(view.col_shown(COL_BIT_CORE).then(|| {
                    column_width(div(), SORT_CORE, Some((core_w, CORE_MIN_W)), cx)
                        .truncate()
                        .text_color(moon(p.text_soft))
                        .child(covers::covered_if(g.cores_n <= 1, core_text))
                }))
                .children(
                    METRIC_COLS
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| view.col_shown(metric_bit(*i)))
                        .map(|(i, c)| metric_cell(c, g, p, metric_widths[i])),
                )
                .children(view.col_shown(COL_BIT_LASTEDIT).then(|| {
                    lastedit_spacing(div(), cx)
                        .w(design::font_w_px(cx, LASTEDIT_W))
                        .min_w(design::font_w_px(cx, LASTEDIT_MIN_W))
                        .flex_shrink_1()
                        .truncate()
                        .text_size(design::t_caption(cx))
                        .text_color(moon(p.text_muted))
                        .child(g.lastedit.clone())
                }))
                .children(
                    view.col_shown(COL_BIT_AUTO)
                        .then(|| auto_cell(view, g, p, cx)),
                )
                .children(
                    view.col_shown(COL_BIT_READY)
                        .then(|| ready::ready_cell(view, g, p, cx)),
                ),
        )
        .on_mouse_down(MouseButton::Right, {
            // Opening a menu must not move the selection: making the clicked row the anchor would
            // invalidate the tuner, reset the time grid and trigger a reload as a side effect. The
            // menu names its strategy explicitly instead.
            let weak = weak.clone();
            let (key, name, alive, trades) = (g.key.clone(), name.clone(), g.alive, g.n);
            let core_name = menu_core_name;
            move |ev: &MouseDownEvent, window, app| {
                app.stop_propagation();
                let (key, name, core_name) = (key.clone(), name.clone(), core_name.clone());
                let _ = weak.update(app, |this, cx| {
                    this.open_strategy_row_menu(
                        key,
                        name,
                        core_name,
                        alive,
                        trades,
                        ev.position,
                        window,
                        cx,
                    );
                });
            }
        })
        .on_click({
            let weak = weak.clone();
            move |ev: &ClickEvent, window, app| {
                // secondary() = Ctrl on Windows/Linux, ⌘ on macOS — the standard
                // multi-select modifier (mirrors the strategies tree in tree_moon.rs).
                // Shift takes precedence over it, as it does there. A keyboard-activated
                // click reports default modifiers, so it lands on the plain single-select —
                // which is the behaviour keyboard activation should have anyway.
                let m = ev.modifiers();
                let intent = super::row_click_intent(ev.click_count(), m.shift, m.secondary());
                let (key, name) = (key.clone(), name.clone());
                // The view may already be gone; a dropped window is not an error here.
                let _ = weak.update(app, |this, cx| match intent {
                    super::RowClick::OpenReport => {
                        this.select_for_report(&key, &name, cx);
                        if has_trades {
                            this.open_strategy_report(&key, name, window, cx);
                        }
                    }
                    super::RowClick::Range => this.select_range(key, name, cx),
                    super::RowClick::Multi => this.toggle_multi(key, name, cx),
                    super::RowClick::Single => this.select_single(key, name, cx),
                });
            }
        });
    // BLUE marks "this strategy traded the coin you clicked below" — an answer to a question,
    // not a selection, so it never overrides the amber the user chose. BOTH amber branches
    // therefore come first: an extra is a bulk-write addressee, and painting it blue would hide
    // a row that Save is about to write to. A range selection makes the overlap ordinary rather
    // than rare, since it can hold a whole block at once.
    let traded_picked = view.coins.picked_strats.contains(&g.key);
    if is_anchor {
        row = row
            .bg(moon_alpha(p.amber, 0.12))
            .border_color(moon_alpha(p.amber, 0.5));
    } else if is_extra {
        row = row
            .bg(moon_alpha(p.amber, 0.06))
            .border_color(moon_alpha(p.amber, 0.3));
    } else if traded_picked {
        row = row
            .bg(moon_alpha(p.blue, 0.16))
            .border_color(moon_alpha(p.blue, 0.45));
    } else {
        // Hover communicates that the whole line is clickable. Its notification redraws the
        // shared Analytics view, so virtualization and the cached index order bound that redraw
        // to the visible rows.
        row = row.hover(move |s| s.bg(moon_alpha(p.panel_high, 0.9)));
    }
    row.into_any_element()
}

impl AnalyticsView {
    /// Comparison-table header: clicking a title sorts (descending; a repeat click —
    /// ascending); a ▼/▲ arrow marks the active column. Columns respect the visibility
    /// selector; the strategy name is always shown. Content-derived widths are shared with the
    /// rows so the header stays on the exact same geometry.
    fn header_row(
        &self,
        p: MoonPalette,
        core_w: f32,
        metric_widths: &[f32],
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let scale = design::font_scale(cx);
        // One clickable sort header. `w = None` → flexible (the name column).
        let sortable = |id: SharedString,
                        title: String,
                        key: &'static str,
                        w: Option<(f32, f32)>,
                        right: bool,
                        tooltip: Option<String>| {
            let arrow = self.sort_arrow(key);
            let mut d = div()
                .id(id)
                .flex_none()
                .truncate()
                .cursor_pointer()
                .text_color(if arrow.is_empty() {
                    moon(p.text_soft)
                } else {
                    moon(p.amber)
                })
                .child(format!(
                    "{title}{}{arrow}",
                    if self.strat_conditions.marks(key) {
                        " ·"
                    } else {
                        ""
                    }
                ))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_sort(key, cx)));
            if right {
                d = d.text_right();
            }
            if key == SORT_LASTEDIT {
                d = lastedit_spacing(d, cx);
            }
            d = d.tooltip(crate::panels::common::text_tooltip(
                tooltip.unwrap_or(title),
            ));
            column_width(d, key, w, cx)
        };
        h_flex()
            .w_full()
            .flex_none()
            .h(design::fit_h_px(cx, 22.0, 12.0, 5.0))
            .pl(design::ui_px(cx, 8.0))
            .pr(design::ui_px(cx, MOON_SCROLLBAR_TRACK) + design::ui_px(cx, 8.0))
            .gap(design::ui_px(cx, 8.0))
            .items_center()
            .justify_between()
            .text_size(design::t_caption(cx))
            .text_color(moon(p.text_soft))
            .when(!design::is_facet(cx), |el| el.bg(moon(p.table_head)))
            .child(sortable(
                "an-hdr-name".into(),
                t!("analytics.col.strategy").to_string(),
                SORT_NAME,
                None,
                false,
                Some(t!("analytics.strat.hint").to_string()),
            ))
            // Keep this group content-sized, just as in the rows.
            .child(
                fixed_columns(cx)
                    .children(self.col_shown(COL_BIT_KIND).then(|| {
                        sortable(
                            "an-hdr-kind".into(),
                            t!("analytics.col.kind").to_string(),
                            SORT_KIND,
                            Some((KIND_W, KIND_MIN_W)),
                            false,
                            None,
                        )
                    }))
                    .children(self.col_shown(COL_BIT_CORE).then(|| {
                        sortable(
                            "an-hdr-core".into(),
                            t!("analytics.col.core").to_string(),
                            SORT_CORE,
                            Some((core_w, CORE_MIN_W)),
                            false,
                            None,
                        )
                    }))
                    .children(
                        METRIC_COLS
                            .iter()
                            .enumerate()
                            .filter(|(i, _)| self.col_shown(metric_bit(*i)))
                            .map(|(i, c)| {
                                sortable(
                                    c.key.into(),
                                    t!(c.key).to_string(),
                                    c.key,
                                    Some((metric_widths[i] / scale, 0.0)),
                                    true,
                                    super::super::columns::metric_header_tooltip(c.key),
                                )
                            }),
                    )
                    .children(self.col_shown(COL_BIT_LASTEDIT).then(|| {
                        sortable(
                            "an-hdr-le".into(),
                            t!("analytics.col.lastedit").to_string(),
                            SORT_LASTEDIT,
                            Some((LASTEDIT_W, LASTEDIT_MIN_W)),
                            false,
                            // Current-version LastEditDate. Order size, name, stop/start and
                            // cosmetics do not open a version, so the hover says what does.
                            Some(t!("analytics.col.lastedit_tip").to_string()),
                        )
                    }))
                    .children(self.col_shown(COL_BIT_AUTO).then(|| {
                        sortable(
                            "an-hdr-auto".into(),
                            t!("analytics.auto.col").to_string(),
                            SORT_AUTO,
                            Some((AUTO_W, AUTO_MIN_W)),
                            true,
                            Some(t!("analytics.auto.col_tip").to_string()),
                        )
                    }))
                    .children(self.col_shown(COL_BIT_READY).then(|| {
                        sortable(
                            "an-hdr-ready".into(),
                            t!("analytics.ready.col").to_string(),
                            SORT_READY,
                            Some((READY_W, READY_MIN_W)),
                            true,
                            Some(t!("analytics.ready.col_tip").to_string()),
                        )
                    })),
            )
    }

    /// The toolbar's auto-pick status: "K of M" with a thin bar while it
    /// runs, the finding count when done, an amber warning when the read failed.
    ///
    /// Args:
    ///     p: Active palette.
    ///     pool: Counts before the Auto filter.
    ///     cx: View context, for sizing.
    ///
    /// Returns:
    ///     The line, or `None` before the first batch.
    fn auto_progress_el(
        &self,
        p: MoonPalette,
        pool: super::ListCounts,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        if !self.strat_mode.shows_auto() {
            return None;
        }
        let (text, warn) = self.auto_picks.status(pool.found, pool.total)?;
        Some(progress_row(
            text,
            warn,
            self.auto_picks.fraction(),
            false,
            p,
            cx,
        ))
    }

    /// The list emptied by the auto-pick filter: what happened, under which settings, and the
    /// button that shows every strategy again.
    fn auto_empty_state(&self, p: MoonPalette, cx: &Context<Self>) -> AnyElement {
        auto_empty_el(
            self.coins.pick_cfg.min_trades,
            self.coins.pick_cfg.holdout_pct,
            cx.listener(|this, _, _, cx| {
                this.auto_picks.chosen = Some(AutoFilter::All);
                this.strat_visible = None;
                cx.notify();
            }),
            p,
            cx,
        )
    }
}

/// Shared toolbar progress bar and a single-line caption with the full text on hover.
pub(in crate::analytics::tuner) fn progress_row(
    text: String,
    warn: bool,
    fraction: Option<f32>,
    readiness: bool,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    let bar = fraction.map(|f| {
        div()
            .flex_none()
            .w(design::ui_px(cx, 56.0))
            .h(design::ui_px(cx, 3.0))
            .rounded(design::ui_px(cx, 2.0))
            .bg(moon(p.border))
            .overflow_hidden()
            .child(
                div()
                    .h_full()
                    .w(relative(f.clamp(0.0, 1.0)))
                    .bg(moon(p.blue)),
            )
    });
    h_flex()
        .id(if readiness {
            "an-ready-progress"
        } else {
            "an-auto-progress"
        })
        .debug_selector(move || {
            if readiness {
                "an-ready-progress"
            } else {
                "an-auto-progress"
            }
            .to_string()
        })
        .w_full()
        .min_w_0()
        .flex_1()
        .justify_end()
        .overflow_hidden()
        .gap(design::ui_px(cx, 6.0))
        .items_center()
        .font_family(design::ui_font())
        .text_size(design::t_caption(cx))
        .text_color(moon(if warn { p.amber } else { p.text_muted }))
        .children(bar)
        .child(
            div()
                .debug_selector(move || {
                    if readiness {
                        "an-ready-progress-txt"
                    } else {
                        "an-auto-progress-txt"
                    }
                    .to_string()
                })
                .flex_shrink_1()
                .min_w_0()
                .truncate()
                .id(if readiness {
                    "an-ready-progress-tip"
                } else {
                    "an-auto-progress-tip"
                })
                .tooltip(crate::panels::common::text_tooltip(text.clone()))
                .child(text),
        )
        .into_any_element()
}

/// The auto-pick-filtered list while the batch is still computing: one muted sentence instead
/// of the "no findings" empty state, which would be a guess until the batch lands.
///
/// Args:
///     p: Active palette.
///     cx: App, for sizing.
///
/// Returns:
///     The centred note (`an-auto-computing`).
pub(in crate::analytics::tuner) fn auto_computing_el(p: MoonPalette, cx: &App) -> AnyElement {
    div()
        .id("an-auto-computing")
        .debug_selector(|| "an-auto-computing".to_string())
        .w_full()
        .p(design::ui_px(cx, 18.0))
        .font_family(design::ui_font())
        .text_center()
        .text_color(moon(p.text_muted))
        .child(t!("analytics.auto.computing").to_string())
        .into_any_element()
}

/// The auto-pick filter's empty state, as a free function so a layout probe can draw it.
///
/// Args:
///     min_trades: The card's minimum-trades setting, named in the sentence.
///     holdout_pct: The card's fresh share, named in the sentence.
///     on_reset: The "Show every strategy" click.
///     p: Active palette.
///     cx: App, for sizing.
///
/// Returns:
///     A centred title, one sentence and the reset button.
pub(in crate::analytics::tuner) fn auto_empty_el(
    min_trades: u32,
    holdout_pct: u32,
    on_reset: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    v_flex()
        .id("an-auto-empty")
        .debug_selector(|| "an-auto-empty".to_string())
        .w_full()
        .p(design::ui_px(cx, 18.0))
        .gap(design::ui_px(cx, 8.0))
        .items_center()
        .font_family(design::ui_font())
        .text_center()
        .child(
            div()
                .debug_selector(|| "an-auto-empty-title".to_string())
                .w_full()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(moon(p.text))
                .child(t!("analytics.auto.empty_title").to_string()),
        )
        .child(
            div()
                .debug_selector(|| "an-auto-empty-body".to_string())
                .w_full()
                .text_size(design::t_caption(cx))
                .text_color(moon(p.text_muted))
                .child(
                    t!(
                        "analytics.auto.empty_body",
                        min = min_trades,
                        pct = holdout_pct
                    )
                    .to_string(),
                ),
        )
        .child(
            div()
                .debug_selector(|| "an-auto-empty-reset".to_string())
                .child(
                    MoonButton::new("an-auto-empty-reset")
                        .variant(MoonButtonVariant::Amber)
                        .label(t!("analytics.auto.show_all").to_string())
                        .on_click(on_reset)
                        .render(),
                ),
        )
        .into_any_element()
}

/// The "Auto" cell of one strategy row: a chip for a finding, muted text otherwise, the
/// card's verdict sentence on hover.
///
/// Args:
///     view: Current Analytics state, holding the batch.
///     g: The row's strategy.
///     p: Active palette.
///     cx: App, for sizing.
///
/// Returns:
///     The fixed-width cell.
fn auto_cell(view: &AnalyticsView, g: &GroupStat, p: MoonPalette, cx: &App) -> AnyElement {
    let pick = view.auto_picks.picks.get(&g.key);
    let class = match pick {
        Some(pick) => AutoClass::of(pick),
        None => view.auto_picks.view_missing(),
    };
    auto_cell_el(
        SharedString::from(format!("an-auto-{}", g.key)),
        class,
        pick.map(|pick| cell_tip(pick, view.auto_picks.holdout_pct)),
        p,
        cx,
    )
}

/// The cell's text for a class, and whether it is drawn as a chip (a finding).
///
/// Returns:
///     `None` for an unread row, which stays empty.
pub(in crate::analytics::tuner) fn auto_cell_text(class: AutoClass) -> Option<(String, bool)> {
    Some(match class {
        // Confirmed or not, a finding reads as its list and size; only the chip's colour
        // (`auto_cell_el`) tells the two apart.
        AutoClass::Useful { n, white: true } | AutoClass::Noise { n, white: true } => {
            (t!("analytics.auto.chip_wl", n = n).to_string(), true)
        }
        AutoClass::Useful { n, white: false } | AutoClass::Noise { n, white: false } => {
            (t!("analytics.auto.chip_bl", n = n).to_string(), true)
        }
        AutoClass::Nothing => ("\u{2014}".to_string(), false),
        AutoClass::Few => (t!("analytics.auto.chip_few").to_string(), false),
        AutoClass::Pending => ("\u{2026}".to_string(), false),
        AutoClass::Unread => return None,
    })
}

/// The "Auto" cell, as a free function so a layout probe can draw every class.
///
/// Args:
///     id: Element id; the text box carries `"{id}-txt"` as its debug selector.
///     class: What the batch says for the strategy.
///     tip: Hover text, when the batch holds a pick.
///     p: Active palette.
///     cx: App, for sizing.
///
/// Returns:
///     The fixed-width, right-aligned cell.
pub(in crate::analytics::tuner) fn auto_cell_el(
    id: SharedString,
    class: AutoClass,
    tip: Option<String>,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    let mut cell = h_flex()
        .id(id.clone())
        .debug_selector(|| format!("{id}-cell"))
        .w(design::font_w_px(cx, AUTO_W))
        .min_w(design::font_w_px(cx, AUTO_MIN_W))
        .flex_shrink_1()
        .justify_end()
        .text_size(design::t_caption(cx));
    if let Some((text, chip)) = auto_cell_text(class) {
        let (bg, alpha, fg) = match class {
            AutoClass::Useful { .. } => (p.green, 0.16, p.green_text),
            AutoClass::Noise { .. } => (p.text_muted, 0.14, p.text_soft),
            _ => (p.text_muted, 0.0, p.text_muted),
        };
        let mut el = div()
            .min_w_0()
            .flex_shrink_1()
            .truncate()
            .debug_selector(|| format!("{id}-txt"))
            .text_color(moon(fg))
            .child(text.clone());
        if chip {
            el = el
                .px(design::ui_px(cx, 5.0))
                .rounded(design::ui_px(cx, 3.0))
                .bg(moon_alpha(bg, alpha));
        }
        cell = cell.child(covers::covered_if(chip, el));
        if tip.is_none() {
            cell = cell.tooltip(crate::panels::common::text_tooltip_value(text));
        }
    }
    match tip {
        Some(tip) => cell
            .tooltip(crate::panels::common::text_tooltip(tip))
            .into_any_element(),
        None => cell.into_any_element(),
    }
}

/// The core cell's text: the localized "Cores: N" aggregate when the group spans several
/// cores, otherwise the raw core (server) name.
///
/// A named function because [`core_col_w`] sizes the column to what the rows will draw:
/// derived in two places, the two could disagree and the column would truncate the very
/// label it was sized for.
fn core_label(g: &GroupStat) -> String {
    if g.cores_n > 1 {
        t!("report.cores_n", n = g.cores_n).to_string()
    } else {
        g.core.clone()
    }
}

/// Content width of the core column, in font-scaled BASE px (the callers wrap it in
/// `font_w_px`): the widest single-core label the list can draw, measured in the font the
/// cell renders with (the window root's mono family at body size), with a [`CORE_W`] floor.
/// [`column_width`] caps only the flex basis at [`CORE_W_MAX`], so wide rows can fit long
/// labels while narrow rows can still squeeze them beside the metrics.
///
/// Content-measured because the single-core label is a free-form server name: any fixed
/// width either truncates it on a wide window or wastes the row on a narrow one. Measured
/// over ALL groups rather than the filtered view, so the column does not jump as the user
/// types in the search box. Only DISTINCT names are measured — hundreds of groups share a
/// handful of cores, and each measurement pays an uncached glyph layout per character (the
/// cost note on `strips::FittedCells`); the caller additionally caches the result per data
/// load. Multi-core rows draw the "Cores: N" aggregate instead of a name — at most ~12
/// characters in every locale it stays under the `CORE_W` floor, so it is not measured,
/// which also keeps the cached width independent of the active locale.
fn core_col_w(groups: &[GroupStat], scale: f32, cx: &App) -> f32 {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut w = 0.0f32;
    for g in groups {
        // Measure `core_label` (the row's actual text), not raw `g.core`, so the width tracks the
        // label formula; dedup on the raw name, which keys that label 1:1.
        if g.cores_n <= 1 && seen.insert(g.core.as_str()) {
            w = w.max(design::mono_body_text_width(
                cx,
                &core_label(g),
                FontWeight::NORMAL.0,
            ));
        }
    }
    // The measurement returns font-scaled px, but the cell width goes through `font_w_px`,
    // which scales again — divide back to base units (this also makes the cached value hold
    // across Font-slider moves). Ceil so a fractional shortfall cannot ellipsize the widest
    // name the column was sized for.
    (w / scale).ceil().max(CORE_W)
}

/// Font-scaled gutter added to every numeric column so neighbouring figures never touch.
const METRIC_COL_GUTTER: f32 = 12.0;

/// Reuse measured values until data, font scale or translated headings change.
fn cached_metric_widths(
    cache: &mut Option<crate::analytics::StratMetricWidths>,
    groups: Option<&[GroupStat]>,
    cx: &App,
) -> Arc<[f32]> {
    if covers::active() {
        return metric_col_widths(&[], cx).into();
    }
    let scale = design::font_scale(cx);
    let locale = rust_i18n::locale();
    if let Some(cached) = cache
        && cached.scale == scale
        && cached.locale == *locale
    {
        return cached.widths.clone();
    }
    let widths: Arc<[f32]> = groups
        .map(|groups| metric_col_widths(groups, cx))
        .unwrap_or_else(|| vec![0.0; METRIC_COLS.len()])
        .into();
    *cache = Some(crate::analytics::StratMetricWidths {
        scale,
        locale: locale.to_string(),
        widths: widths.clone(),
    });
    widths
}

/// Fixed pixel widths of the strategy table's numeric columns.
///
/// Each width is the wider of the widest exact string the corresponding body cell currently
/// renders and the column's own heading with a condition marker and sort arrow, plus
/// [`METRIC_COL_GUTTER`]. Reserving both decorations keeps an active filter visible without
/// resizing columns as conditions are edited. The
/// measurement covers the complete loaded result rather than the filtered slice, so searching or
/// changing the row cap cannot make the numeric cluster jump.
///
/// The totals row's cells are measured too, through [`super::totals::widest_totals`]: a sum over
/// hundreds of rows is wider than any one of them, and the footer is the figure the user opens
/// the tab for — it must not be the one cell that ellipsizes on a wide window.
fn metric_col_widths(groups: &[GroupStat], cx: &App) -> Vec<f32> {
    let mut widest = vec![(0usize, String::new()); METRIC_COLS.len()];
    let bounds = super::totals::widest_totals(groups);
    for (group, is_bound) in groups
        .iter()
        .map(|g| (g, false))
        .chain(bounds.iter().map(|g| (g, true)))
    {
        for (index, column) in METRIC_COLS.iter().enumerate() {
            if is_bound && column.total == TotalRule::Blank {
                continue;
            }
            let text = (column.text)(group);
            let chars = text.chars().count();
            if chars > widest[index].0 {
                widest[index] = (chars, text);
            }
        }
    }
    let gutter = f32::from(design::font_w_px(cx, METRIC_COL_GUTTER));
    widest
        .into_iter()
        .zip(METRIC_COLS.iter())
        .map(|((_, text), column)| {
            let value_w = design::mono_body_text_width(cx, &text, FontWeight::NORMAL.0);
            // A column may be filtered and sorted at once; neither decoration may be clipped.
            let heading = format!("{} · \u{25BC}", t!(column.key));
            let heading_w = design::mono_body_text_width(cx, &heading, FontWeight::NORMAL.0);
            (value_w.max(heading_w) + gutter).ceil()
        })
        .collect()
}

#[cfg(test)]
mod tests;
