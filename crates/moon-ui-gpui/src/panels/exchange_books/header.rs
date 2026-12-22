//! Measure market facts and the style selector together before assigning either header row.

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::config::BookKind;
use moon_core::util::fmt;
use moon_ui::{
    MoonPalette, MoonSegmentDensity, MoonSegmentItem, MoonSegmentSelection, MoonSegmentedControl,
    h_flex,
};
use rust_i18n::t;

use super::{BooksViewModel, ExchangeBooksPanel, view};
use crate::{design, panels::common::text_tooltip};

const PAD: f32 = 5.;
const GAP: f32 = 6.;
const SWITCH_H: f32 = 20.;
const FRAME: f32 = 2.;
const INSET: f32 = 6.;

/// Natural widths include the cell padding and the shared divider.
fn segments(cx: &App) -> [(String, f32); 2] {
    [t!("exchange_books.ladder"), t!("exchange_books.depth")].map(|s| {
        let w = design::ui_text_width_zoomed(cx, &s, design::BODY_TEXT - 4., 600., false);
        (s.into_owned(), w.ceil() + 2. * PAD + 1.)
    })
}

/// MoonUI owns the filled selection and frame. Its replacement slot lets both cells use
/// the compact five-pixel insets, even on a split narrower than the normal control.
pub(super) fn switch(
    style: &Entity<Option<BookKind>>,
    kind: BookKind,
    width: f32,
    cx: &App,
) -> Div {
    let labels = segments(cx);
    let total = labels.iter().map(|(_, w)| w).sum::<f32>();
    let ratio = ((width - FRAME) / total).clamp(0., 1.);
    let width = (total + FRAME).min(width);
    // At the minimum split keep the full labels before falling back to ellipses.
    let step = if ratio < 1. { -5. } else { -4. };
    let p = MoonPalette::active(cx);
    let mut control = MoonSegmentedControl::new("exchange-book-kind")
        .bounds(moon_ui::MoonRect::new(0., 0., width, SWITCH_H))
        .density(MoonSegmentDensity::Compact)
        .selection(MoonSegmentSelection::Filled);
    for (index, ((label, w), value)) in labels
        .into_iter()
        .zip([BookKind::Ladder, BookKind::Bars])
        .enumerate()
    {
        let selected = kind == value;
        let style = style.clone();
        let ink = if selected && !p.is_light() {
            p.panel
        } else {
            p.text
        };
        control = control
            .item(
                MoonSegmentItem::new("", "")
                    .width((w * ratio).round())
                    .selected(selected),
            )
            .replace_item(
                index,
                h_flex()
                    .id(("book-style", index))
                    .tab_index(0)
                    .tab_stop(true)
                    .focus_visible(move |cell| cell.border_1().border_color(rgb(ink)))
                    .size_full()
                    .min_w_0()
                    .overflow_hidden()
                    .cursor_pointer()
                    .items_center()
                    .justify_center()
                    .px(px(PAD))
                    .font_family(design::ui_font())
                    .text_size(design::t_body_step_px(cx, step))
                    .text_color(rgb(ink))
                    .when(selected, |cell| {
                        cell.bg(rgb(p.accent)).font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!selected, |cell| cell.hover(move |s| s.bg(rgb(p.head_row))))
                    .tooltip(text_tooltip(label.clone()))
                    .child(div().min_w_0().truncate().child(label))
                    .on_click(move |_, _, cx| {
                        ExchangeBooksPanel::select_kind(&style, Some(value), cx)
                    }),
            );
    }
    h_flex()
        .flex_none()
        .relative()
        .h(px(SWITCH_H))
        .w(px(width))
        .min_w_0()
        .items_center()
        .debug_selector(|| "books-switch".into())
        .child(control)
}

/// One measured decision shared by the dock toolbar and the panel body.
pub(super) struct Header {
    pub pair: bool,
    pub order: Option<String>,
    pub below: bool,
    pub lower_order: Option<String>,
    pub tip: String,
    pub switch_width: f32,
}

impl Header {
    /// Try full then short amounts on each level. A detached host owns the entire first row.
    pub fn measure(model: &BooksViewModel, width: f32, detached: bool, cx: &App) -> Self {
        let width = width.max(1.);
        let measure = |s: &str, step, weight, mono| {
            design::ui_text_width_zoomed(cx, s, design::BODY_TEXT + step, weight, mono).ceil()
        };
        let switch = segments(cx).iter().map(|(_, w)| w).sum::<f32>() + FRAME;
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
            width - 40.
        } else {
            // Header insets, the dropdown, Xs controls and gaps around both optional items.
            width - design::ui_value(cx, if zoom_fits(width, cx) { 164. } else { 136. }) - tab
        };
        let fit = |room: f32| {
            [full.as_str(), short.as_str()]
                .into_iter()
                .find(|s| known && measure(s, -4., 400., true) <= room)
                .map(str::to_owned)
        };
        let mut order = fit(budget - pair_w - separator - switch - GAP);
        let below = (!detached && width < 360.) || budget < switch || (known && order.is_none());
        if below {
            order = fit(budget - pair_w - separator);
        }
        let pair = known && pair_w <= budget;
        let lower_order = if known && below && order.is_none() {
            fit(width - switch - 8. - 2. * INSET)
        } else {
            None
        };
        let tip = if known {
            format!("{} · {full}", model.pair)
        } else {
            String::new()
        };
        Self {
            pair,
            order,
            below,
            lower_order,
            tip,
            switch_width: switch.min(if below {
                (width - 2. * INSET).max(1.)
            } else {
                width
            }),
        }
    }

    /// Build only the facts assigned to this row, keeping the complete value on hover.
    pub fn facts(&self, pair: &str, lower: bool, cx: &App) -> Div {
        let amount = if lower {
            &self.lower_order
        } else {
            &self.order
        };
        let p = MoonPalette::active(cx);
        h_flex()
            .min_w_0()
            .gap(px(GAP))
            .whitespace_nowrap()
            .debug_selector(|| "books-market".into())
            .font_family(design::mono())
            .line_height(design::micro_control_h(cx))
            .when(self.pair && !lower, |row| {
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
            .when(self.pair && !lower && amount.is_some(), |row| {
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
                row.child(
                    div()
                        .id("books-order-size")
                        .debug_selector(|| "books-order-size".into())
                        .flex_none()
                        .text_size(design::t_body_step_px(cx, -4.))
                        .text_color(rgb(p.text_soft))
                        .tooltip(text_tooltip(self.tip.clone()))
                        .child(text),
                )
            })
    }

    /// Share the actual active-tab controls between the live panel and the synthetic dock.
    pub fn toolbar(
        &self,
        pair: &str,
        selector: impl FnOnce() -> Div,
        gear: Entity<super::menu::Menu>,
        cx: &App,
    ) -> Vec<AnyElement> {
        let mut items = Vec::new();
        if self.pair {
            items.push(self.facts(pair, false, cx).into_any_element());
        }
        if !self.below {
            items.push(selector().into_any_element());
        }
        items.push(gear.into_any_element());
        items
    }

    /// Place the detached controls or the spill row on a full line above the plot.
    pub fn line(&self, pair: &str, selector: Div, gear: Option<AnyElement>, cx: &App) -> Div {
        let detached = gear.is_some();
        let p = MoonPalette::active(cx);
        h_flex()
            .flex_none()
            .w_full()
            .min_w_0()
            .h(px(28.))
            .items_center()
            .justify_end()
            .gap(px(if detached { 4. } else { 8. }))
            .when(!detached, |row| row.px(px(INSET)))
            .bg(rgb(p.head_row))
            .border_b_1()
            .border_color(rgb(p.border))
            .when(detached && self.pair, |row| {
                row.pl(px(8.)).child(self.facts(pair, false, cx).flex_1())
            })
            .when(!detached && self.lower_order.is_some(), |row| {
                row.child(self.facts(pair, true, cx).flex_1())
            })
            .when(!detached || !self.below, |row| row.child(selector))
            .children(gear)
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
    width >= tab_width(width, cx) + design::ui_value(cx, 152.)
}
