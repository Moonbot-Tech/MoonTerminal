//! Calendar "Year" mode: every year at once, with active years as 12-month grids and historical
//! no-trade years as compact rows (current year on top, future months greyed out). Click a month →
//! "Month" mode. Prev/Next navigation does nothing in this mode.

use std::collections::HashMap;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{MoonPalette, MoonScrollableElement, h_flex, v_flex};
use rust_i18n::t;

use super::super::AnalyticsView;
use super::super::summary::{fmt_signed, fmt_signed_unit, sign_color};
use super::{date_of, now_ym, split_i18n, ym};
use crate::design;
use crate::design::{moon, moon_alpha};
use moon_core::db::analytics::DayCell;

impl AnalyticsView {
    /// Render the complete Calendar history as expanded or compact year rows.
    ///
    /// Args:
    ///     days: Loaded daily Calendar cells across the historical range.
    ///     p: Active MoonUI palette.
    ///     cx: Analytics view context.
    ///
    /// Returns:
    ///     Scrollable Year-mode content.
    pub(super) fn calendar_year(
        &self,
        days: &[DayCell],
        p: MoonPalette,
        cx: &Context<Self>,
    ) -> AnyElement {
        // Fold the whole history's daily series into monthly aggregates.
        let mut agg: HashMap<(i32, u32), (f64, i64)> = HashMap::new();
        let mut min_year = i32::MAX;
        for d in days {
            let dt = date_of(d.start, self.bound_zone());
            let (year, month) = ym(dt);
            min_year = min_year.min(year);
            let e = agg.entry((year, month)).or_insert((0.0, 0));
            e.0 += d.totals.profit;
            e.1 += d.totals.trades;
        }
        let (cy, cm) = now_ym(self.bound_zone());
        if min_year == i32::MAX {
            min_year = cy;
        }

        // Years top to bottom: the current one first, then back into the past.
        let mut list = v_flex().w_full().gap(design::ui_px(cx, 18.0));
        for y in (min_year..=cy).rev() {
            if should_collapse_year(y, cy, &agg) {
                list = list.child(collapsed_year_row(y, p, cx));
            } else {
                list = list.child(self.year_block(y, cy, cm, &agg, p, cx));
            }
        }
        div()
            .flex_1()
            .w_full()
            .min_h(px(0.0))
            .p(design::ui_px(cx, 10.0))
            .child(
                div()
                    .id("an-cal-scroll")
                    .size_full()
                    .child(list)
                    .overflow_y_scrollbar(),
            )
            .into_any_element()
    }

    /// Render one year row and its twelve month cells.
    ///
    /// Args:
    ///     y: Rendered year.
    ///     cy: Current selected-zone year.
    ///     cm: Current selected-zone month.
    ///     agg: Month aggregates keyed by year and month.
    ///     p: Active MoonUI palette.
    ///     cx: Analytics view context.
    ///
    /// Returns:
    ///     One complete year block.
    fn year_block(
        &self,
        y: i32,
        cy: i32,
        cm: u32,
        agg: &HashMap<(i32, u32), (f64, i64)>,
        p: MoonPalette,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let months = split_i18n(t!("analytics.heat.months").to_string());
        let year_total: f64 = (1..=12).filter_map(|m| agg.get(&(y, m))).map(|a| a.0).sum();
        // 1 year = 1 row of all 12 months (no wrapping; the cells stretch).
        let mut grid = h_flex().w_full().gap(design::ui_px(cx, 8.0));
        for m in 1..=12u32 {
            let future = y > cy || (y == cy && m > cm);
            let (profit, trades) = agg.get(&(y, m)).copied().unwrap_or((0.0, 0));
            let name = months
                .get((m as usize).saturating_sub(1))
                .cloned()
                .unwrap_or_default();
            grid = grid.child(self.year_month_cell(y, m, name, profit, trades, future, p, cx));
        }
        v_flex()
            .flex_none()
            .w_full()
            .gap(design::ui_px(cx, 6.0))
            .child(
                h_flex()
                    .gap(design::ui_px(cx, 8.0))
                    .items_center()
                    .child(
                        div()
                            .text_size(design::t_title(cx))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(y.to_string()),
                    )
                    .child(
                        div()
                            .text_size(design::t_body(cx))
                            .text_color(moon(sign_color(p, year_total)))
                            .child(crate::analytics::covered_pnl(fmt_signed_unit(year_total))),
                    ),
            )
            .child(grid)
    }

    #[allow(clippy::too_many_arguments)]
    fn year_month_cell(
        &self,
        y: i32,
        m: u32,
        name: String,
        profit: f64,
        trades: i64,
        future: bool,
        p: MoonPalette,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let h = design::ui_px(cx, 118.0);
        let pad = design::ui_px(cx, 10.0);
        let r = design::ui_px(cx, 8.0);
        // A month whose only rows were funding counts no trades yet moved money, and the year
        // total above still carries that money — so emptiness follows the figures, not the count.
        let empty = future || (trades == 0 && profit == 0.0);
        let bg = if future { moon(p.shell) } else { moon(p.panel) };
        let border = if empty || crate::problem_report::covers::active() {
            moon_alpha(p.border, 0.35)
        } else {
            moon_alpha(sign_color(p, profit), 0.5)
        };
        // No wrapping — flex_1 cells squeeze down to fit 12 in a row.
        let mut cell = v_flex()
            .id(("ym", (y as u64) * 100 + m as u64))
            .flex_1()
            .min_w_0()
            .h(h)
            .overflow_hidden()
            .p(pad)
            .rounded(r)
            .bg(bg)
            .border_1()
            .border_color(border)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.cal_goto_month(y, m, cx)))
            .child(
                div()
                    .text_size(design::t_body(cx))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(moon(if empty { p.text_muted } else { p.text }))
                    .child(name),
            );
        if empty {
            cell = cell.child(div().flex_1()).child(
                div()
                    .text_size(design::t_title(cx))
                    .text_color(moon(p.text_muted))
                    .child("—"),
            );
        } else {
            cell = cell
                .child(div().flex_1())
                .child(crate::analytics::covered_figure(
                    div()
                        .text_size(design::t_title(cx))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(moon(sign_color(p, profit)))
                        .child(fmt_signed(profit)),
                ))
                .child(
                    div()
                        .text_size(design::t_caption(cx))
                        .text_color(moon(p.text_muted))
                        .child(t!("analytics.heat.trades_full", n = trades).to_string()),
                );
        }
        cell
    }
}

/// Return whether a historical year has no activity in any of its twelve months.
///
/// The current year always retains its month grid, while any year with at least one trade OR a
/// non-zero profit also remains expanded regardless of its position at the edge of the fetched
/// history. Emptiness follows the same rule as `year_month_cell` and `DayCell::has_activity`: a
/// funding-only year moved real money with zero trades and must keep showing its total.
///
/// Args:
///     year: Candidate year.
///     current_year: Current selected-zone year.
///     aggregates: Month aggregates keyed by year and month.
///
/// Returns:
///     `true` only for a non-current year whose twelve months carry neither trades nor profit.
fn should_collapse_year(
    year: i32,
    current_year: i32,
    aggregates: &HashMap<(i32, u32), (f64, i64)>,
) -> bool {
    year != current_year
        && (1..=12).all(|month| {
            aggregates
                .get(&(year, month))
                .is_none_or(|(profit, trades)| *trades == 0 && *profit == 0.0)
        })
}

/// Render one compact historical year row whose months contain no trades.
///
/// Args:
///     year: Historical year represented by the row.
///     p: Active MoonUI palette.
///     cx: Analytics view context.
///
/// Returns:
///     A single presentation row with the year and localized no-trades wording.
fn collapsed_year_row(year: i32, p: MoonPalette, cx: &App) -> impl IntoElement {
    h_flex()
        .flex_none()
        .w_full()
        .min_h(design::ui_px(cx, 44.0))
        .items_center()
        .gap(design::ui_px(cx, 8.0))
        .px(design::ui_px(cx, 10.0))
        .rounded(design::ui_px(cx, 8.0))
        .bg(moon(p.panel))
        .border_1()
        .border_color(moon_alpha(p.border, 0.35))
        // Facet skin: a folded year is a card resting on the window.
        .when(design::is_facet(cx), |el| {
            design::facet_surface(el, moon_ui::MoonFacetKind::Card, cx)
        })
        .child(
            div()
                .text_size(design::t_title(cx))
                .font_weight(FontWeight::SEMIBOLD)
                .child(year.to_string()),
        )
        .child(
            div()
                .text_size(design::t_body(cx))
                .text_color(moon(p.text_muted))
                .child(t!("strat.version_no_trades").to_string()),
        )
}
