//! The trades beside the chart: one row a trade, with what it made as the strategy stands and as V1
//! side by side ([`super::rows`]), and over them what decides which trades there are and the way
//! from one to the next.

use crate::problem_report::covers;
use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_strategy_ops::fields::strat_kind_name;
use moon_ui::{
    MoonButton, MoonButtonIconSlot, MoonButtonVariant, MoonCheckbox, MoonPalette,
    MoonScrollbarVisibility, MoonSize, MoonVirtualList, h_flex, v_flex,
};
use rust_i18n::t;

use super::super::super::axis::TicksAxis;
use super::super::card::{length_text, moment, moment_second};
use super::super::inks::Side;
use super::super::words::refusal;
use super::rows::Row;
use super::trades::{Ran, Trade, kinds_above};
use super::{PaneState, result};
use crate::analytics::AnalyticsView;
use crate::analytics::summary::sign_color;
use crate::design::{self, moon, moon_alpha};
use crate::trade_window::ticker::span_ms;

/// Width of the list, font-scaled px: the same whichever columns it has, so that no switch over it
/// moves the chart.
pub(in super::super) const LIST_W: f32 = 316.0;

/// The height of a row.
const ROW_H: f32 = 20.0;

/// The widths of the date and of a result, font-scaled px.
const DATE_W: f32 = 58.0;
const RESULT_W: f32 = 48.0;

/// The width kept for "12 of 345", font-scaled px.
const PLACE_W: f32 = 62.0;

/// How pale the results of a side that is off the chart are, and the head of one that was not run
/// here yet.
const HIDDEN_ALPHA: f32 = 0.45;

impl PaneState {
    /// The sides that have a column.
    fn columns(&self) -> impl Iterator<Item = Side> + use<> {
        let hides_real = self.hides_real;
        Side::ALL
            .into_iter()
            .filter(move |&side| side != Side::Real || !hides_real)
    }

    fn is_pale(&self, side: Side) -> bool {
        self.hidden.contains(&side) || side.column().is_some_and(|column| !self.is_told[column])
    }
}

impl AnalyticsView {
    /// The buttons from trade to trade, with the place of the one in focus.
    pub(super) fn trade_steps(&self, p: MoonPalette, cx: &Context<Self>) -> AnyElement {
        let pane = &self.ticks[TicksAxis::Backtest].tapes.pane;
        let of = pane.rows.len();
        let step = |id: &'static str, icon: &'static str, tip: &str, step: isize| {
            MoonButton::new(id)
                .size(MoonSize::Xs)
                .variant(MoonButtonVariant::Soft)
                .leading_icon(MoonButtonIconSlot::new(icon).color(p.text_soft))
                .tooltip(t!(tip).to_string())
                .disabled(of == 0)
                .on_click(cx.listener(move |this, _, window, cx| {
                    // The arrow keys go on from where the button was pressed.
                    if let Some(keys) = &this.ticks[TicksAxis::Backtest].tapes.pane.keys {
                        window.focus(keys, cx);
                    }
                    this.step_trade(step, cx);
                }))
                .render()
        };
        let place = pane.focused_row().map_or(of.to_string(), |at| {
            t!("backtest_chart.place", n = at + 1, m = of).to_string()
        });
        h_flex()
            .flex_none()
            .items_center()
            .gap(design::ui_px(cx, 4.0))
            .child(step(
                "an-tapes-prev",
                "icons/chevron-left.svg",
                "backtest_chart.prev",
                -1,
            ))
            .child(
                div()
                    // As wide with a trade in focus as without: the buttons stay where they are.
                    .min_w(design::font_w_px(cx, PLACE_W))
                    .text_center()
                    .font_family(design::mono())
                    .text_color(moon(p.text_soft))
                    .child(place),
            )
            .child(step(
                "an-tapes-next",
                "icons/chevron-right.svg",
                "backtest_chart.next",
                1,
            ))
            .into_any_element()
    }

    /// The switches of which trades there are: the real ones, and those of other types than the
    /// one chosen above.
    pub(super) fn trade_switches(&self, cx: &Context<Self>) -> AnyElement {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let switch = |id: &'static str, label: String, on: bool, set: fn(&mut PaneState, bool)| {
            let page = cx.entity().downgrade();
            MoonCheckbox::new(id)
                .size(MoonSize::Xs)
                .label(label)
                .checked(on)
                .on_change(move |on: &bool, _, app| {
                    let on = *on;
                    let _ = page.update(app, |this, cx| {
                        set(&mut this.ticks[TicksAxis::Backtest].tapes.pane, on);
                        this.draw_tape_trades(cx);
                    });
                })
        };
        let kinds = kinds_above(tapes);
        let only = match (kinds.first(), kinds.len()) {
            (None, _) => None,
            (Some(&kind), 1) => {
                Some(t!("backtest_deals.only_kind", kind = strat_kind_name(kind)).to_string())
            }
            _ => Some(t!("backtest_deals.only_kinds").to_string()),
        };
        h_flex()
            .flex_wrap()
            .items_center()
            .gap_x(design::ui_px(cx, 12.0))
            .gap_y(design::ui_px(cx, 4.0))
            .child(switch(
                "an-tapes-real-shown",
                t!("backtest_chart.real").to_string(),
                !tapes.pane.hides_real,
                |pane, on| pane.hides_real = !on,
            ))
            .children(only.map(|label| {
                switch(
                    "an-tapes-only-kinds",
                    label,
                    !tapes.pane.any_kind,
                    |pane, on| pane.any_kind = !on,
                )
            }))
            .into_any_element()
    }

    /// The list.
    pub(super) fn trades_list(&self, p: MoonPalette, cx: &Context<Self>) -> AnyElement {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let pane = &tapes.pane;
        let row_h = f32::from(design::fit_h_px(cx, ROW_H, 12.0, 4.0));
        let list = if pane.rows.is_empty() {
            let text = if pane.filtered > 0 {
                t!("backtest_deals.filtered", n = pane.filtered)
            } else if tapes.marked {
                t!("backtest_chart.list_empty")
            } else {
                t!("analytics.backtest.real_reading")
            };
            div()
                .p(design::ui_px(cx, 8.0))
                .text_color(moon(p.text_muted))
                .child(text.to_string())
                .into_any_element()
        } else {
            let page = cx.entity().downgrade();
            let row = move |at: usize, _: &mut Window, app: &mut App| {
                let row = page.upgrade().and_then(|view| {
                    let pane = &view.read(app).ticks[TicksAxis::Backtest].tapes.pane;
                    let row = *pane.rows.get(at)?;
                    Some(trade_row(pane, row, at, row_h, &page, p, app))
                });
                row.unwrap_or_else(|| div().into_any_element())
            };
            MoonVirtualList::new("an-tapes-trades", pane.rows.len(), row_h, row)
                .track_scroll(&pane.scroll)
                .surface(false)
                .border(false)
                .radius(0.0)
                .scrollbar_visibility(MoonScrollbarVisibility::Hover)
                .into_any_element()
        };
        v_flex()
            .flex_none()
            .w(design::font_w_px(cx, LIST_W))
            .h_full()
            .border_l_1()
            .border_color(moon(p.border))
            .bg(moon(p.panel))
            .font_family(design::ui_font())
            .text_size(design::t_caption(cx))
            .child(
                v_flex()
                    .w_full()
                    .flex_none()
                    .px(design::ui_px(cx, 8.0))
                    .py(design::ui_px(cx, 4.0))
                    .gap(design::ui_px(cx, 4.0))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .text_color(moon(p.text_soft))
                            .child(t!("backtest_deals.title").to_string())
                            .child(self.trade_steps(p, cx)),
                    )
                    .child(self.trade_switches(cx)),
            )
            .child(columns_head(pane, p, cx))
            .child(div().w_full().flex_1().min_h_0().child(list))
            .into_any_element()
    }
}

/// The box a row and the columns' head share.
fn line(cx: &App) -> Div {
    h_flex()
        .w_full()
        .items_center()
        .px(design::ui_px(cx, 8.0))
        .gap(design::ui_px(cx, 5.0))
}

/// The heads of the columns, each result's under the mark of its side.
fn columns_head(pane: &PaneState, p: MoonPalette, cx: &App) -> AnyElement {
    let heads = pane.columns().map(|side| {
        h_flex()
            .flex_none()
            .w(design::font_w_px(cx, RESULT_W))
            .items_center()
            .justify_end()
            .when(pane.is_pale(side), |el| el.opacity(HIDDEN_ALPHA))
            .gap(design::ui_px(cx, 3.0))
            .child(side.mark(p, cx))
            .child(div().min_w_0().truncate().child(side.name()))
    });
    line(cx)
        .flex_none()
        .py(design::ui_px(cx, 3.0))
        .border_y_1()
        .border_color(moon(p.border))
        .text_color(moon(p.text_muted))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(t!("analytics.col.strategy").to_string()),
        )
        .child(
            div()
                .flex_none()
                .w(design::font_w_px(cx, DATE_W))
                .truncate()
                .child(t!("backtest_deals.date").to_string()),
        )
        .children(heads)
        .into_any_element()
}

/// A trade of a row in words.
fn told(trade: &Trade) -> String {
    format!(
        "{} · {} · {} · {} → {} · {}",
        trade.side.name(),
        result(trade),
        crate::panels::common::side_word(trade.is_short),
        moment_second(trade.entry.0),
        moment_second(trade.exit.0),
        length_text(span_ms(trade.span())),
    )
}

/// Why a row has no trade of a side, in words.
fn missed(ran: &Ran) -> String {
    match ran {
        Ran::Whole => t!("analytics.backtest.row.idle"),
        Ran::Unselected => t!("backtest_facts.unselected"),
        Ran::NoV1 => t!("analytics.ticks.kpi.v1_none"),
        Ran::Uncounted => t!("backtest_facts.uncounted"),
        Ran::Unlisted => t!("analytics.backtest.row.unlisted"),
        Ran::Refused(cause) => return refusal(cause),
    }
    .to_string()
}

/// One row. A dash says that the strategy was run there and did not enter; where it was not, the
/// place is empty and the tooltip says why. A click on a result brings that very trade into focus, a click beside them the one
/// [`Row::pick`] names.
fn trade_row(
    pane: &PaneState,
    row: Row,
    at: usize,
    row_h: f32,
    page: &WeakEntity<AnalyticsView>,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    // Only a matching row needs the full lookup, which keeps the first match if IDs repeat.
    let focused = row
        .trades()
        .find(|&of| Some(pane.trades[of].id) == pane.focus_on && pane.focused() == Some(of));
    let is_focus = focused.is_some();
    let first = row.trades().next().map(|of| &pane.trades[of]);
    let ran = |side: Side| match side.column() {
        // Of one strategy on one tape, whichever of its trades tells it.
        Some(column) => first.map_or(Ran::Uncounted, |trade| trade.ran[column].clone()),
        None => Ran::Whole,
    };
    let tip: Vec<String> = (pane.columns())
        .map(|side| match row.of(side) {
            Some(of) => told(&pane.trades[of]),
            None => format!("{} · {}", side.name(), missed(&ran(side))),
        })
        .collect();
    let name = first
        .map(|trade| trade.strategy.clone())
        .unwrap_or_default();
    let tip = format!("{name}\n{}", tip.join("\n"));
    let results = pane.columns().map(|side| {
        let cell = div()
            .id(("an-tapes-result", at * Side::ALL.len() + side as usize))
            .flex_none()
            .w(design::font_w_px(cx, RESULT_W))
            .h_full()
            .flex()
            .items_center()
            .justify_end()
            .font_family(design::mono())
            .when(pane.is_pale(side), |el| el.opacity(HIDDEN_ALPHA));
        let Some(of) = row.of(side) else {
            let was_run = ran(side) == Ran::Whole;
            return cell
                .text_color(moon(p.text_muted))
                .when(was_run, |el| el.child("—"));
        };
        let trade = &pane.trades[of];
        let color = if trade.is_open {
            p.text_muted
        } else {
            sign_color(p, trade.value)
        };
        let page = page.clone();
        cell.text_color(moon(color))
            // Under the figure and not behind it: green and red are read on the row's own ground.
            .border_b_2()
            .border_color(moon_alpha(
                p.accent,
                if Some(of) == focused { 1.0 } else { 0.0 },
            ))
            .hover(move |el| el.border_color(moon_alpha(p.accent, 0.6)))
            .child(if trade.is_open {
                result(trade).into_any_element()
            } else {
                crate::analytics::covered_pnl(result(trade))
            })
            .on_click(move |_, _, app| {
                app.stop_propagation();
                let _ = page.update(app, |this, cx| this.focus_trade(of, cx));
            })
    });
    let page = page.clone();
    line(cx)
        .id(("an-tapes-trade", at))
        .h(px(row_h))
        .border_b_1()
        .border_color(moon_alpha(p.border, 0.5))
        .cursor_pointer()
        .when(is_focus, |el| el.bg(moon_alpha(p.accent, 0.18)))
        .when(!is_focus, |el| el.hover(move |s| s.bg(moon(p.table_hover))))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(moon(p.text))
                .child(covers::covered_whole(name)),
        )
        .child(
            div()
                .flex_none()
                .w(design::font_w_px(cx, DATE_W))
                .truncate()
                .text_color(moon(p.text_muted))
                .child(moment(row.at_ms)),
        )
        .children(results)
        .tooltip(crate::panels::common::text_tooltip(tip))
        .on_click(move |_, _, app| {
            let _ = page.update(app, |this, cx| {
                let pane = &this.ticks[TicksAxis::Backtest].tapes.pane;
                let row = pane.rows.get(at);
                // A row whose every side is off the chart is brought back with the click.
                let pick = row.and_then(|row| {
                    row.pick(pane.focused_side(), &pane.hidden)
                        .or(row.trades().next())
                });
                if let Some(of) = pick {
                    this.focus_trade(of, cx);
                }
            });
        })
        .into_any_element()
}
