//! The page with its chart large: the same cards in another arrangement ([`super::super::super::layout`]).
//! The strategies with "Count" and the comparison stay above; the coins become a narrow column with
//! the two results alone, and the chart takes everything beside it down to the window's edge. The
//! fields of the parameters are folded away, their head with the search stays.
//!
//! What the cards hold is not touched by the change: the chart is the same view in another place, and
//! what the other view folds for itself ([`BigChart`]) leaves the folds of the ordinary one alone.

use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{MoonButton, MoonButtonIconSlot, MoonButtonVariant, MoonPalette, MoonSize, h_flex};
use rust_i18n::t;

use super::super::super::shared::collapse_caret;
use super::super::super::{StratMode, layout};
use super::super::axis::TicksAxis;
use super::rows::bare_width;
use crate::analytics::AnalyticsView;
use crate::design::{self, moon};

/// The width of the coins beside the large chart, font-scaled px, and the most of the page they take.
const COINS_W: f32 = 408.0;
const COINS_SHARE: f32 = 0.33;

/// The view with the large chart and what is folded in it.
#[derive(Default)]
pub(in crate::analytics::tuner) struct BigChart {
    on: bool,
    /// The comparison card shows its two main rows until it is unfolded here.
    is_kpi_open: bool,
    are_coins_folded: bool,
    /// Where the lists that both views draw stood when this one came: it has more room for them, and
    /// would leave the ordinary one at another place.
    left_at: [Option<Point<Pixels>>; 2],
    /// Where the strategies stood when the page gave way to another of the tuner, which draws the same
    /// list.
    strategies_at: Option<Point<Pixels>>,
}

impl AnalyticsView {
    fn big(&mut self) -> &mut BigChart {
        &mut self.ticks[TicksAxis::Backtest].tapes.big
    }

    /// Whether the page on screen is the one with the large chart.
    pub(in crate::analytics) fn has_big_chart(&self) -> bool {
        let state = &self.ticks[TicksAxis::Backtest];
        self.strat_mode == StratMode::Backtest
            && state.tapes.big.on
            && state.trade.open
            && !self.is_managing()
    }

    /// Give the chart the page, or the page its ordinary view.
    pub(super) fn toggle_big_chart(&mut self, cx: &mut Context<Self>) {
        if self.is_managing() {
            // The chart is asked for in place of the sets; it may be large under them already.
            self.close_manage(cx);
            if self.has_big_chart() {
                return;
            }
        }
        let narrow = layout::is_narrow(self.tuner_host_width, cx);
        let coins = &self.ticks[TicksAxis::Backtest].tapes.tree.scroll;
        let lists = [coins, &self.strat_scroll].map(|list| list.0.borrow().base_handle.clone());
        let big = self.big();
        big.on = !big.on;
        if big.on {
            // In one column the coins would stand between the strategies and the chart.
            big.are_coins_folded = narrow;
            big.left_at = lists.map(|list| Some(list.offset()));
        } else {
            for (list, at) in lists.iter().zip(std::mem::take(&mut big.left_at)) {
                if let Some(at) = at {
                    list.set_offset(at);
                }
            }
        }
        self.hold_chart(cx);
        cx.notify();
    }

    /// The chart goes to another place of another size: it keeps looking at what it does.
    pub(super) fn hold_chart(&self, cx: &mut Context<Self>) {
        if let Some(view) = &self.ticks[TicksAxis::Backtest].tapes.pane.view {
            view.update(cx, |view, cx| view.hold_shown(cx));
        }
    }

    /// Another page of the tuner is about to be shown. Strategies scrolled on one stay where they were
    /// put: this view no longer brings them back to where it found them.
    pub(in crate::analytics::tuner) fn turn_from_big_chart(&mut self, to: StratMode) {
        let at = self.strat_scroll.0.borrow().base_handle.offset();
        let here = self.strat_mode;
        let big = self.big();
        if here == StratMode::Backtest {
            big.strategies_at = Some(at);
        } else if to == StratMode::Backtest && big.strategies_at.take() != Some(at) {
            big.left_at[1] = None;
        }
    }

    /// The page became a page of one column, or of two again: the coins fold for it as they do when
    /// the view is turned on.
    pub(in crate::analytics::tuner) fn refold_big_coins(&mut self, narrow: bool) {
        self.big().are_coins_folded = narrow;
    }

    /// Whether the comparison card shows its two main rows alone.
    pub(in crate::analytics::tuner) fn is_kpi_folded(&self) -> bool {
        if self.has_big_chart() {
            !self.ticks[TicksAxis::Backtest].tapes.big.is_kpi_open
        } else {
            self.kpi_collapsed
        }
    }

    pub(in crate::analytics::tuner) fn toggle_kpi(&mut self, cx: &mut Context<Self>) {
        if self.has_big_chart() {
            let big = self.big();
            big.is_kpi_open = !big.is_kpi_open;
            cx.notify();
        } else {
            self.toggle_kpi_collapsed(cx);
        }
    }

    /// Whether the coins are folded, in the view the page has or will have when it is back on screen.
    pub(in crate::analytics::tuner) fn are_tapes_folded(&self) -> bool {
        let big = &self.ticks[TicksAxis::Backtest].tapes.big;
        if self.is_managing() {
            false
        } else if big.on {
            big.are_coins_folded
        } else {
            self.tuner_bottom_collapsed[3]
        }
    }

    pub(in crate::analytics::tuner) fn fold_tapes(&mut self, folded: bool) {
        if self.big().on {
            self.big().are_coins_folded = folded;
        } else {
            self.tuner_bottom_collapsed[3] = folded;
        }
    }

    /// The width the coins are laid at.
    pub(in crate::analytics::tuner) fn tapes_width(&self, cx: &App) -> Pixels {
        if self.is_managing() {
            return self.manage_tapes_width(cx);
        }
        let host = self.tuner_host_width;
        if !self.has_big_chart() {
            return layout::left_width(host, !self.side_collapsed, cx);
        }
        let whole = layout::inner_width(host, cx);
        if layout::is_narrow(host, cx) {
            return whole;
        }
        let share = whole * COINS_SHARE;
        design::font_w_px(cx, COINS_W)
            .min(share)
            .max(bare_width(cx))
    }

    /// The width the chart is laid at, the trades beside it included.
    pub(super) fn pane_width(&self, cx: &App) -> Pixels {
        let host = self.tuner_host_width;
        let is_beside = self.has_big_chart() || self.is_managing();
        if !is_beside || layout::is_narrow(host, cx) {
            return self.tapes_width(cx);
        }
        layout::inner_width(host, cx) - self.tapes_width(cx) - layout::gap(cx)
    }

    /// The button on the chart's header. The chart is a view of its own, so it asks the page how it
    /// stands every time it is drawn.
    pub(super) fn big_chart_tool(&self, cx: &Context<Self>) -> Rc<dyn Fn(&App) -> AnyElement> {
        let page = cx.entity().downgrade();
        Rc::new(move |app| {
            let is_on = (page.upgrade()).is_some_and(|page| page.read(app).has_big_chart());
            big_chart_button(is_on, page.clone(), app)
        })
    }

    /// What stands in place of the fields: that they are folded, and the way back to them.
    pub(in crate::analytics::tuner::ticks) fn folded_fields(
        &self,
        p: MoonPalette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let tip = t!("backtest_big.fields_tip").to_string();
        h_flex()
            .id("an-tapes-fields-folded")
            .debug_selector(|| "an-tapes-fields-folded".into())
            .w_full()
            .items_center()
            .gap(design::ui_px(cx, 6.0))
            .px(design::ui_px(cx, 12.0))
            .py(design::ui_px(cx, 4.0))
            .border_t_1()
            .border_color(moon(p.border))
            .when(design::is_facet(cx), |el| {
                design::facet_top_rule(el, design::facet_ink(p, design::FACET_PANEL_RULE))
            })
            .font_family(design::ui_font())
            .text_size(design::t_caption(cx))
            .text_color(moon(p.text_muted))
            .cursor_pointer()
            .hover(move |el| el.text_color(moon(p.text)))
            .tooltip(crate::panels::common::text_tooltip(tip.clone()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(t!("backtest_big.fields").to_string()),
            )
            .child(collapse_caret(
                "an-tapes-fields-caret",
                true,
                tip.clone(),
                tip,
                p,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_big_chart(cx);
                }),
            ))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_big_chart(cx)))
            .into_any_element()
    }
}

/// The button that gives the chart the page and takes it back.
pub(super) fn big_chart_button(
    is_on: bool,
    page: WeakEntity<AnalyticsView>,
    cx: &App,
) -> AnyElement {
    let p = MoonPalette::active(cx);
    let (icon, tip) = if is_on {
        ("icons/minimize.svg", "backtest_big.off_tip")
    } else {
        ("icons/maximize.svg", "backtest_big.on_tip")
    };
    MoonButton::new("an-tapes-big")
        .size(MoonSize::Xs)
        .variant(MoonButtonVariant::Soft)
        .selected(is_on)
        .leading_icon(MoonButtonIconSlot::new(icon).color(p.text_soft))
        .tooltip(t!(tip).to_string())
        .on_click(move |_, _, app| {
            let _ = page.update(app, |this, cx| this.toggle_big_chart(cx));
        })
        .render()
        .into_any_element()
}
