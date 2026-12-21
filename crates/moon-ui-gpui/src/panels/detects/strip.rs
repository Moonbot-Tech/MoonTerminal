//! One-line strip mode of the Detects panel («DetectsStrip»): the same admitted detects as the
//! card feed, as coin names, newest on the left.
//!
//! Each name carries the card's left mark in the card's own colour ([`super::crowd::rail_color`]:
//! the server colour, the theme accent for a crowd detect), a crowd detect says «толпа», and a
//! detect younger than [`FRESH_MS`] is highlighted. The panel's one-second prune timer repaints
//! while the strip holds anything, so a highlight expires without another event. A click opens
//! the coin exactly as a card click does.

use std::collections::VecDeque;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::session::CoreId;
use moon_ui::{MoonPalette, MoonTooltipView, h_flex, rgba_from};
use rust_i18n::t;

use super::{DetectItem, DetectsPanel};
use crate::design;

/// Alpha of the accent wash behind a new detect.
pub(super) const FRESH_WASH: f32 = 0.22;

/// How long a new detect stays highlighted.
pub(super) const FRESH_MS: f64 = 2_000.0;

/// The strip's own order of the admitted cards: newest birth first, ties kept in feed order.
pub(super) fn order(items: &VecDeque<DetectItem>, admitted: &[usize]) -> Vec<usize> {
    let mut out = admitted.to_vec();
    out.sort_by(|&a, &b| items[b].born_ms.total_cmp(&items[a].born_ms));
    out
}

/// Whether a detect born at `born_ms` is still highlighted at `now_ms`.
pub(super) fn is_fresh(born_ms: f64, now_ms: f64) -> bool {
    now_ms - born_ms < FRESH_MS
}

/// What a click on a strip item does.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum StripClick {
    /// Open the market on the core that reported it (selecting that core first if foreign).
    Core(CoreId, String),
    /// A crowd detect has no core: raise the same coin picker a crowd card raises.
    Crowd(String),
}

/// The click a strip item answers with — the same one its card answers with.
pub(super) fn click(it: &DetectItem) -> StripClick {
    match it.core() {
        Some(core) => StripClick::Core(core, it.market.clone()),
        None => StripClick::Crowd(it.base.clone()),
    }
}

/// Render the strip: one scrolling line of coin names, or the empty sentence.
pub(super) fn render(
    panel: &mut DetectsPanel,
    indices: &[usize],
    now_ms: f64,
    cx: &mut Context<DetectsPanel>,
) -> AnyElement {
    let p = MoonPalette::active(cx);
    let base = h_flex()
        .id("detects-strip")
        .size_full()
        .min_h(px(0.0))
        .items_start()
        .font_family(design::ui_font())
        .text_size(design::t_body(cx))
        .when(!design::is_facet(cx), |this| this.bg(rgb(p.table_body)));
    if indices.is_empty() {
        return base
            .px_2()
            .py_1()
            .child(
                div()
                    .id("detects-strip-empty")
                    .debug_selector(|| "detects-strip-empty".into())
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .text_color(rgb(p.text_muted))
                    .tooltip(|_window, cx| {
                        cx.new(|_| MoonTooltipView::new(t!("dock.detects_strip.empty").to_string()))
                            .into()
                    })
                    .child(t!("dock.detects_strip.empty").to_string()),
            )
            .into_any_element();
    }
    let mut row = h_flex()
        .id("detects-strip-row")
        .w_full()
        .flex_none()
        .gap_1p5()
        .px_2()
        .py_1()
        .overflow_x_scroll();
    for index in order(&panel.items, indices) {
        let it = &panel.items[index];
        let mark = super::crowd::rail_color(it, p);
        let fresh = is_fresh(it.born_ms, now_ms);
        let action = click(it);
        let crowd = matches!(action, StripClick::Crowd(_));
        let item = h_flex()
            .id(SharedString::from(format!("strip:{}", it.key())))
            .flex_none()
            .items_center()
            .gap_1()
            .pr_1p5()
            .rounded_sm()
            .cursor_pointer()
            // An accent wash, not a surface token: Light paints panel_high and the strip ground
            // the same white, so only a tint of the accent reads as «new» in every theme.
            .when(fresh, |d| d.bg(rgba_from(p.accent, FRESH_WASH)))
            .child(div().w(px(3.0)).h(px(14.0)).flex_none().bg(rgb(mark)))
            .child(
                div()
                    .font_family(design::mono())
                    .text_color(rgb(p.text))
                    .whitespace_nowrap()
                    .child(it.base.clone()),
            )
            .when(crowd, |d| {
                d.child(
                    div()
                        // Body-text ink: the accent as text misses the contrast floor in Light; the
                        // accent stays on the mark.
                        .text_color(rgb(p.text_soft))
                        .whitespace_nowrap()
                        .child(t!("dock.detects_strip.crowd").to_string()),
                )
            })
            .on_click(
                cx.listener(move |this, event: &ClickEvent, window, cx| match &action {
                    StripClick::Core(core, market) => this.open(*core, market.clone(), cx),
                    StripClick::Crowd(coin) => this.open_crowd(coin, event.position(), window, cx),
                }),
            );
        row = row.child(item);
    }
    base.child(row).into_any_element()
}
