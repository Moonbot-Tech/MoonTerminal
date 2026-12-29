//! Reserve the dock title and controls before fitting optional market facts.

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::config::BookKind;
use moon_core::util::fmt;
use moon_ui::{MoonButton, MoonButtonIconSlot, MoonButtonVariant, MoonPalette, MoonSize, h_flex};
use rust_i18n::t;

use super::{BooksViewModel, ExchangeBooksPanel, pointer::Areas, view};
use crate::{design, panels::common::text_tooltip};

const GAP: f32 = 6.;

/// The icon describes the displayed book, even when it follows the chart's own setting.
pub(super) fn switch(style: &Entity<Option<BookKind>>, kind: BookKind) -> Div {
    let (icon, label, next) = match kind {
        BookKind::Ladder => (
            "icons/menu.svg",
            t!("exchange_books.ladder"),
            BookKind::Bars,
        ),
        BookKind::Bars => (
            "icons/sort-descending.svg",
            t!("exchange_books.depth"),
            BookKind::Ladder,
        ),
    };
    let style = style.clone();
    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .debug_selector(|| "books-switch".into())
        .child(
            MoonButton::new("book-style")
                .leading_icon(MoonButtonIconSlot::new(icon))
                .size(MoonSize::Xs)
                .variant(MoonButtonVariant::Ghost)
                .tooltip(label.to_string())
                .on_click(move |_, _, cx| ExchangeBooksPanel::select_kind(&style, Some(next), cx)),
        )
}

/// Market facts that fit beside the fixed controls on the single header row.
pub(super) struct Header {
    pub pair: bool,
    pub order: Option<String>,
    order_width: f32,
    pub tip: String,
}

impl Header {
    /// Keep the market ahead of the order amount, shortening the amount before dropping it.
    pub fn measure(model: &BooksViewModel, width: f32, detached: bool, cx: &App) -> Self {
        let width = width.max(1.);
        let measure = |s: &str, step, weight, mono| {
            design::ui_text_width_zoomed(cx, s, design::BODY_TEXT + step, weight, mono).ceil()
        };
        let full = t!("exchange_books.order", size = view::order_size(model.size)).to_string();
        let short = t!(
            "exchange_books.order",
            size = model
                .size
                .map(|s| fmt::compact(s, 8))
                .unwrap_or_else(|| "—".into())
        )
        .to_string();
        let known = !model.pair.is_empty();
        let pair_w = measure(&model.pair, -3., 600., true);
        let separator = measure("·", -4., 400., true) + 2. * GAP;
        // The dock renders a 10px MoonText on the font-delta channel. Its host
        // never shrinks, but the viewport before the overflow trigger clips it.
        let tab = tab_width(width, cx);
        let budget = if detached {
            width - design::ui_value(cx, 68.)
        } else {
            // Header insets, the dropdown, Xs controls and gaps around both optional items.
            width - design::ui_value(cx, if zoom_fits(width, cx) { 184. } else { 156. }) - tab
        };
        let fit = |room: f32| {
            [full.as_str(), short.as_str()]
                .into_iter()
                .find(|s| known && measure(s, -4., 400., true) <= room)
                .map(str::to_owned)
        };
        let order = fit(budget - pair_w - separator);
        let pair = known && pair_w <= budget;
        let tip = if known {
            format!("{} · {full}", model.pair)
        } else {
            String::new()
        };
        let order_width = order
            .as_deref()
            .map_or(0., |text| measure(text, -4., 400., true));
        Self {
            pair,
            order,
            order_width,
            tip,
        }
    }

    /// The gear also carries the complete values when neither fits.
    pub fn facts(&self, pair: &str, cx: &App) -> Div {
        let amount = &self.order;
        let p = MoonPalette::active(cx);
        h_flex()
            .min_w_0()
            .gap(px(GAP))
            .whitespace_nowrap()
            .debug_selector(|| "books-market".into())
            .font_family(design::mono())
            .line_height(design::micro_control_h(cx))
            .when(self.pair, |row| {
                row.child(
                    div()
                        .id("books-pair")
                        .debug_selector(|| "books-pair".into())
                        .truncate()
                        .text_size(design::t_body_step_px(cx, -3.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.text))
                        .tooltip(text_tooltip(self.tip.clone()))
                        .child(pair.to_owned()),
                )
            })
            .when(self.pair && amount.is_some(), |row| {
                row.child(
                    div()
                        .debug_selector(|| "books-separator".into())
                        .flex_none()
                        .text_size(design::t_body_step_px(cx, -4.))
                        .text_color(rgb(p.text_muted))
                        .child("·"),
                )
            })
            .when_some(amount.clone(), |row, text| {
                row.child(crate::problem_report::covers::covered_sum(
                    div()
                        .id("books-order-size")
                        .debug_selector(|| "books-order-size".into())
                        .flex_none()
                        .min_w(px(self.order_width))
                        .text_size(design::t_body_step_px(cx, -4.))
                        .text_color(rgb(p.text_soft))
                        .tooltip(text_tooltip(self.tip.clone()))
                        .child(text),
                ))
            })
    }

    /// Share the actual active-tab controls between the live panel and the synthetic dock.
    pub fn toolbar(
        &self,
        pair: &str,
        selector: Div,
        gear: Entity<super::menu::Menu>,
        areas: &Areas,
        cx: &App,
    ) -> Vec<AnyElement> {
        let mut items = Vec::new();
        if self.pair {
            items.push(self.facts(pair, cx).into_any_element());
        }
        let selector = selector.relative().child(areas.slot.mark_slot());
        items.push(selector.into_any_element());
        items.push(gear.into_any_element());
        items
    }

    /// A detached window has its own title, so only facts and controls go here.
    pub fn line(
        &self,
        pair: &str,
        selector: Div,
        gear: Entity<super::menu::Menu>,
        cx: &App,
    ) -> Div {
        let p = MoonPalette::active(cx);
        h_flex()
            .flex_none()
            .w_full()
            .min_w_0()
            .h(px(28.))
            .items_center()
            .justify_end()
            .gap(px(4.))
            .bg(rgb(p.head_row))
            .border_b_1()
            .border_color(rgb(p.border))
            .when(self.pair, |row| {
                row.pl(px(8.)).child(self.facts(pair, cx).flex_1())
            })
            .child(selector)
            .child(gear)
    }
}

/// Use the shorter local term only where the full one would displace a required action.
pub(super) fn tab_name(width: f32, cx: &App) -> SharedString {
    let title = t!("dock.tab.exchange_books");
    let required = design::ui_text_width(cx, &title.to_uppercase(), 10., 600., true).ceil()
        + design::ui_value(cx, 168.);
    if width >= required {
        title.into_owned().into()
    } else {
        t!("exchange_books.short_title").into_owned().into()
    }
}

/// Reserve the actual tab label and both eight-pixel insets before allocating toolbar space.
fn tab_width(width: f32, cx: &App) -> f32 {
    design::ui_text_width(cx, &tab_name(width, cx).to_uppercase(), 10., 600., true).ceil()
        + design::ui_value(cx, 16.)
}

/// Prefer the entire title and the required controls to the optional zoom button.
pub fn zoom_fits(width: f32, cx: &App) -> bool {
    width >= tab_width(width, cx) + design::ui_value(cx, 176.)
}
