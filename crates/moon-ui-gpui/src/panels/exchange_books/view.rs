//! Price-aligned columns and feedback drawn solely from the panel's sampled model.

use std::borrow::Cow;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_chart::ladder::tick_decimals;
use moon_core::util::fmt;
use moon_core::venue::caption;
use moon_ui::{MoonButton, MoonButtonVariant, MoonPalette, h_flex, v_flex};
use rust_i18n::t;

use super::adapter::{BookColumn, BooksViewModel, Feedback, RowBinding};
use super::columns::{Exclusion, Listing, PanelState};
use super::grid::GridRow;
use crate::design;
use crate::display_text::flatten_lines;
use crate::panels::common::text_tooltip;

/// Use the shared venue formatter for the brand, unknown ordinals and DEX suffix.
fn market_kind(key: &str) -> Cow<'_, str> {
    match key {
        "common.exchange_spot" => t!("exchange_books.spot"),
        "common.exchange_futures" => t!("exchange_books.futures"),
        _ => t!(key),
    }
}

/// Show which configured cores could not contribute a comparable quote.
fn exclusions(excluded: &[(String, Exclusion)]) -> String {
    excluded
        .iter()
        .map(|(name, reason)| {
            let why = match reason {
                Exclusion::Workspace => t!("exchange_books.workspace"),
                Exclusion::Quote => t!("exchange_books.quote"),
                Exclusion::Scale => t!("exchange_books.scale"),
                Exclusion::Instrument => t!("exchange_books.instrument"),
            };
            format!("{} — {why}", flatten_lines(name))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Keep unknown sizes visibly unknown rather than substituting a zero order.
fn order_size(size: Option<f64>) -> String {
    size.map(|size| t!("report.valuation_total", amount = fmt::compact(size, 8)).to_string())
        .unwrap_or_else(|| "—".into())
}

/// Both header lines occupy the same vertical band in every state.
fn header(title: String, subtitle: String, color: u32, cx: &App) -> Div {
    let palette = MoonPalette::active(cx);
    v_flex()
        .w_full()
        .min_w_0()
        .h(px(design::table_head_h(cx) * 2.0))
        .flex_none()
        .justify_center()
        .overflow_hidden()
        .px_2()
        .bg(rgb(palette.table_head))
        .border_b_1()
        .border_color(rgb(palette.border))
        .child(
            div()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            div()
                .truncate()
                .text_size(design::t_caption(cx))
                .text_color(rgb(color))
                .child(subtitle),
        )
}

/// Match price and volume row heights even when the host clips the outer ticks.
fn rows() -> Div {
    v_flex()
        .flex_1()
        .min_h_0()
        .justify_center()
        .overflow_hidden()
}

/// Monospaced prices and amounts share a right edge within their column.
fn cell(cx: &App) -> Div {
    h_flex()
        .h(px(design::table_row_h(cx)))
        .flex_none()
        .w_full()
        .min_w_0()
        .justify_end()
        .overflow_hidden()
        .whitespace_nowrap()
        .font_family(design::mono())
        .px_2()
}

/// Keep the price key and Main's effective order size visible beside the other markets.
fn prices(model: &BooksViewModel, cx: &App) -> Div {
    let p = MoonPalette::active(cx);
    let subtitle = t!("exchange_books.order", size = order_size(model.size)).to_string();
    let mut width = design::mono_body_text_width(cx, &model.pair, 600.0)
        .max(design::mono_caption_text_width(cx, &subtitle, 400.0));
    let mut body = rows();
    if let Some(grid) = model.grid {
        let decimals = tick_decimals(grid.tick);
        for row in grid.rows().rev() {
            let price = format!("{:.decimals$}", row as f64 * grid.tick);
            width = width.max(design::mono_body_text_width(cx, &price, 400.0));
            body = body.child(cell(cx).child(price));
        }
    }
    v_flex()
        .h_full()
        .flex_none()
        .w(px(width.ceil() + design::ui_value(cx, 20.0)))
        .font_family(design::mono())
        .bg(rgb(p.head_row))
        .border_r_1()
        .border_color(rgb(p.border))
        .child(header(model.pair.clone(), subtitle, p.text_muted, cx))
        .child(body)
}

/// A quote notional retains its currency explicitly if it could not be converted to USDT.
fn volume(value: f64, row: &GridRow, quote: &str) -> String {
    if !row.in_usd {
        return format!("{} {quote}", fmt::adaptive(value));
    }
    if value < 1.0 {
        fmt::adaptive(value)
    } else {
        fmt::short(value, fmt::Form::Column)
    }
}

/// Replace the row value in place while the order is waiting for a matching UID.
fn depth_cell(
    column: &BookColumn,
    row: &GridRow,
    quote: &str,
    press: impl Fn(&RowBinding, &MouseDownEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let p = MoonPalette::active(cx);
    let mut line = cell(cx);
    if column.feedback == Feedback::Placing(row.price_ticks) {
        return line
            .font_family(design::ui_font())
            .child(t!("exchange_books.placing").to_string());
    }
    for (value, color) in [(row.bid_value, p.green_text), (row.ask_value, p.red_text)] {
        if value > 0.0 {
            line = line.child(
                div()
                    .truncate()
                    .text_color(rgb(color))
                    .child(volume(value, row, quote)),
            );
        }
    }
    line.gap_1().when_some(column.bind(row), |line, binding| {
        line.cursor_pointer()
            .hover(move |style| style.bg(rgb(p.table_hover)))
            .on_any_mouse_down(move |event, window, cx| press(&binding, event, window, cx))
    })
}

/// Render the selected core, its result and the volume cells for this venue alone.
fn book(
    column: &BookColumn,
    model: &BooksViewModel,
    press: impl Fn(&RowBinding, &MouseDownEvent, &mut Window, &mut App) + Clone + 'static,
    cx: &App,
) -> Div {
    let p = MoonPalette::active(cx);
    let selected = &column.selected;
    let name = flatten_lines(&selected.name);
    let title = caption::venue_label(&column.venue, &market_kind);
    let mut tip = format!("{title} · {name}");
    let (subtitle, color) = match column.feedback {
        Feedback::Placed => (t!("exchange_books.placed").to_string(), p.green_text),
        Feedback::NotPlaced => {
            tip = t!("exchange_books.timeout", core = name).to_string();
            (t!("exchange_books.not_placed").to_string(), p.red_text)
        }
        _ if !selected.connected => (t!("exchange_books.offline").to_string(), p.text_muted),
        _ if selected.size_usdt != model.size => (
            format!("{name} · {}", order_size(selected.size_usdt)),
            p.text,
        ),
        _ => (name, p.text_muted),
    };
    let mut body = rows();
    if column.rows.is_empty() {
        let text = if !selected.connected {
            t!("exchange_books.offline")
        } else if matches!(selected.listing, Listing::NotListed) {
            t!("exchange_books.unlisted")
        } else {
            t!("exchange_books.loading")
        };
        body = body
            .items_center()
            .child(div().px_1().child(text.to_string()));
    } else if let Some(instrument) = &model.instrument {
        let quote = &instrument.chart.quote;
        if column.rows.first().is_some_and(|row| row.in_usd)
            && column.feedback != Feedback::NotPlaced
        {
            tip = format!("{tip}\n{}", t!("exchange_books.volumes"));
        }
        for row in &column.rows {
            body = body.child(depth_cell(column, row, quote, press.clone(), cx));
        }
    }
    v_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_hidden()
        .border_r_1()
        .border_color(rgb(p.border_soft))
        .when(!selected.connected, |column| column.opacity(0.55))
        .child(
            header(title, subtitle, color, cx)
                .id(("exchange-books-header", selected.core))
                .tooltip(text_tooltip(tip)),
        )
        .child(body)
}

/// The host owns navigation and trading. This view only attaches the supplied callbacks.
pub(super) fn books(
    model: &BooksViewModel,
    press: impl Fn(&RowBinding, &MouseDownEvent, &mut Window, &mut App) + Clone + 'static,
    connect: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let p = MoonPalette::active(cx);
    let root = h_flex()
        .size_full()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .font_family(design::ui_font())
        .text_size(design::t_body(cx))
        .text_color(rgb(p.text))
        .bg(rgb(p.table_body));
    let text = match &model.state {
        PanelState::Columns => {
            return root.child(prices(model, cx)).children(
                model
                    .columns
                    .iter()
                    .map(|column| book(column, model, press.clone(), cx)),
            );
        }
        PanelState::NoChart => t!("exchange_books.no_chart"),
        PanelState::Loading => t!("exchange_books.loading"),
        PanelState::OneCore => t!("exchange_books.one_core"),
        PanelState::AllOnChartMarket => t!("exchange_books.same_market"),
        PanelState::NoneFit { .. } => t!("exchange_books.none_fit"),
    };
    let mut line = div().id("exchange-books-state").child(text.to_string());
    if let PanelState::NoneFit { excluded } = &model.state {
        line = line.tooltip(text_tooltip(exclusions(excluded)));
    }
    root.justify_center()
        .px_2()
        .child(v_flex().items_center().gap_2().child(line).when(
            model.state == PanelState::OneCore,
            |column| {
                column.child(
                    MoonButton::new("exchange-books-connect")
                        .variant(MoonButtonVariant::Blue)
                        .label(t!("exchange_books.connect").to_string())
                        .on_click(connect)
                        .render(),
                )
            },
        ))
}
