//! Price-aligned columns and feedback drawn solely from the panel's sampled model.

use std::borrow::Cow;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_chart::ladder::tick_decimals;
use moon_core::session::CoreId;
use moon_core::util::fmt;
use moon_core::venue::caption;
use moon_ui::{
    MOON_SCROLLBAR_TRACK, MoonButton, MoonButtonIconSlot, MoonButtonSegment, MoonButtonVariant,
    MoonDisclosureDirection, MoonIcon, MoonPalette, MoonScrollAxis, MoonScrollbarVisibility,
    h_flex, moon_scrollbar_overlay_with_palette, v_flex,
};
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

/// A missing preset size stays visibly unknown.
fn order_size(size: Option<f64>) -> String {
    size.map(|size| t!("report.valuation_total", amount = fmt::compact(size, 8)).to_string())
        .unwrap_or_else(|| "—".into())
}

/// The volume strip retains whole columns. Only the price column depends on its labels.
pub(super) const COLUMN_W: f32 = 132.0;
const HEADER_H: f32 = 36.0;
const HEADER_PAD: f32 = 8.0;
const ROW_H: f32 = 17.0;
const ROW_PAD: f32 = 6.0;
const VALUE_STEP: f32 = -3.0;
const DETAIL_STEP: f32 = -4.0;

/// The price rail and every book have identical two-line header and row geometry.
fn header(cx: &App) -> Div {
    v_flex()
        .w_full()
        .min_w_0()
        .flex_none()
        .h(design::ui_px(cx, HEADER_H))
        .justify_center()
        .overflow_hidden()
        .border_b_1()
        .border_color(rgb(MoonPalette::active(cx).border))
}

/// Keep single-line labels on the element that owns their width, including the ellipsis.
fn title(text: String, cx: &App) -> Div {
    div()
        .w_full()
        .min_w_0()
        .flex_none()
        .px(design::ui_px(cx, HEADER_PAD))
        .truncate()
        .text_size(design::t_caption(cx))
        .line_height(design::ui_px(cx, 14.0))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

/// A fixed second line means feedback and the core picker never displace a price.
fn detail(cx: &App) -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .flex_none()
        .px(design::ui_px(cx, HEADER_PAD))
        .h(design::micro_control_h(cx))
        .whitespace_nowrap()
        .text_size(design::t_body_step_px(cx, DETAIL_STEP))
        .line_height(design::ui_px(cx, 13.0))
        .text_color(rgb(MoonPalette::active(cx).text_muted))
}

/// The outside ticks may be clipped in a short dock. The central prices stay aligned.
fn rows() -> Div {
    v_flex()
        .flex_1()
        .min_h_0()
        .justify_center()
        .overflow_hidden()
}

/// Numerals sit on a common right edge independent of the depth fill behind them.
fn cell(cx: &App) -> Div {
    h_flex()
        .relative()
        .flex_none()
        .w_full()
        .min_w_0()
        .h(design::ui_px(cx, ROW_H))
        .line_height(design::ui_px(cx, ROW_H))
        .px(design::ui_px(cx, ROW_PAD))
        .text_size(design::t_body_step_px(cx, VALUE_STEP))
        .font_family(design::mono())
        .whitespace_nowrap()
        .justify_end()
        .overflow_hidden()
}

/// Measure every displayed price at its actual precision and include both header lines.
fn prices(model: &BooksViewModel, cx: &App) -> Div {
    let p = MoonPalette::active(cx);
    let subtitle = t!("exchange_books.order", size = order_size(model.size)).to_string();
    let mut width = design::mono_caption_text_width(cx, &model.pair, 600.0).max(
        design::ui_text_width_zoomed(cx, &subtitle, design::BODY_TEXT + DETAIL_STEP, 400.0, false),
    ) + design::ui_value(cx, HEADER_PAD * 2.0);
    let mut body = rows();
    if let Some(grid) = model.grid {
        let decimals = tick_decimals(grid.tick);
        for row in grid.rows().rev() {
            let price = format!("{:.decimals$}", row as f64 * grid.tick);
            width = width.max(
                design::ui_text_width_zoomed(
                    cx,
                    &price,
                    design::BODY_TEXT + VALUE_STEP,
                    400.0,
                    true,
                ) + design::ui_value(cx, ROW_PAD * 2.0),
            );
            body = body.child(
                cell(cx)
                    .debug_selector(|| format!("books-price-{row}"))
                    .child(
                        div()
                            .flex_none()
                            .debug_selector(|| format!("books-price-text-{row}"))
                            .child(price),
                    ),
            );
        }
    }
    v_flex()
        .debug_selector(|| "books-prices".into())
        .h_full()
        .flex_none()
        .w(px(width.ceil() + 2.0))
        .bg(rgb(p.head_row))
        .border_r_1()
        .border_color(rgb(p.border))
        .child(
            header(cx)
                .debug_selector(|| "books-price-header".into())
                .child(
                    title(model.pair.clone(), cx)
                        .font_family(design::mono())
                        .debug_selector(|| "books-pair".into()),
                )
                .child(
                    detail(cx).child(
                        div()
                            .flex_none()
                            .debug_selector(|| "books-order-size".into())
                            .child(subtitle),
                    ),
                ),
        )
        .child(body)
}

/// A status temporarily replaces the control. Reserve the size before fitting a long core name.
fn core_line(
    column: &BookColumn,
    size: Option<f64>,
    pick: impl Fn(CoreId, &ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let p = MoonPalette::active(cx);
    let selected = &column.selected;
    let core = selected.core;
    let line = detail(cx).debug_selector(|| format!("books-detail-{core}"));
    let status = match column.feedback {
        Feedback::Placed => Some((t!("exchange_books.placed"), design::positive_color(p))),
        Feedback::NotPlaced => Some((t!("exchange_books.not_placed"), design::danger_color(p))),
        _ => None,
    };
    if let Some((text, color)) = status {
        return line.child(
            div()
                .flex_none()
                .text_color(rgb(color))
                .debug_selector(|| format!("books-status-{core}"))
                .child(text.to_string()),
        );
    }
    let full = flatten_lines(&selected.name);
    let picker = column.cores.len() > 1;
    let suffix = if !selected.connected {
        Some(t!("exchange_books.offline").to_string())
    } else if selected.size_usdt != size {
        Some(format!("· {}", order_size(selected.size_usdt)))
    } else {
        None
    };
    let gap = design::ui_px(cx, 4.0);
    let measure = |s: &str, mono| {
        design::ui_text_width_zoomed(cx, s, design::BODY_TEXT + DETAIL_STEP, 400.0, mono)
    };
    let tail = suffix
        .as_ref()
        .map_or(0.0, |s| measure(s, false).ceil() + f32::from(gap));
    // The trigger includes its border, two 4px insets, the Xs gap and the trailing caret.
    let chrome = if picker {
        design::ui_value(cx, 22.0)
    } else {
        0.0
    };
    let remaining = design::ui_value(cx, COLUMN_W) - 2.0 - tail - chrome;
    // Reclaim the outer padding before shortening a name beside a long translated status.
    let pad = if suffix.is_some()
        && measure(&full, true) > remaining - design::ui_value(cx, 2.0 * HEADER_PAD)
    {
        4.0
    } else {
        HEADER_PAD
    };
    let budget = remaining - design::ui_value(cx, 2.0 * pad);
    let (name, _) = design::fit_text(&full, budget, |s| measure(s, true));
    let identity = h_flex()
        .min_w_0()
        .overflow_hidden()
        .debug_selector(|| format!("books-name-{core}"));
    let identity = if picker {
        identity.child(
            MoonButton::new(("exchange-books-pick", core))
                .xsmall()
                .variant(MoonButtonVariant::Panel)
                .padding_x(4.0)
                .segment(
                    MoonButtonSegment::new(name)
                        .mono(true)
                        .font_size(design::BODY_TEXT + DETAIL_STEP)
                        .line_height(13.0)
                        .weight(400.0),
                )
                .trailing_icon(
                    MoonButtonIconSlot::caret(MoonDisclosureDirection::DownUp, false).size(8.0),
                )
                .tooltip(full)
                .disabled(matches!(column.feedback, Feedback::Placing(_)))
                .on_click(move |event, window, cx| pick(core, event, window, cx))
                .render(),
        )
    } else {
        identity.font_family(design::mono()).child(name)
    };
    line.px(design::ui_px(cx, pad))
        .gap(gap)
        .child(identity)
        .when_some(suffix, |line, text| {
            line.child(
                div()
                    .flex_none()
                    .when(!selected.connected, |status| status.ml_auto())
                    .debug_selector(|| format!("books-suffix-{core}"))
                    .text_color(rgb(if selected.connected {
                        p.text_muted
                    } else {
                        design::danger_color(p)
                    }))
                    .child(text),
            )
        })
}

/// Full identity and units stay accessible even when a long title is ellipsized.
fn book_header(
    column: &BookColumn,
    size: Option<f64>,
    pick: impl Fn(CoreId, &ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    let selected = &column.selected;
    let core = selected.core;
    let name = flatten_lines(&selected.name);
    let caption = caption::venue_label(&column.venue, &market_kind);
    let mut tip = format!("{caption} · {name}");
    if selected.size_usdt != size {
        tip.push_str(&format!(" · {}", order_size(selected.size_usdt)));
    }
    if column.feedback == Feedback::NotPlaced {
        tip.push('\n');
        tip.push_str(&t!("exchange_books.timeout", core = name));
    }
    if column.rows.first().is_some_and(|row| row.in_usd) {
        tip.push('\n');
        tip.push_str(&t!("exchange_books.volumes"));
    }
    header(cx)
        .debug_selector(|| format!("books-head-{core}"))
        .id(("exchange-books-header", core))
        .tooltip(text_tooltip(tip))
        .child(title(caption, cx).debug_selector(|| format!("books-title-{core}")))
        .child(core_line(column, size, pick, cx))
}

/// A quote notional retains its currency explicitly if it could not be converted to USDT.
fn volume(value: f64, row: &GridRow, quote: &str) -> String {
    if !row.in_usd {
        return format!("{} {quote}", fmt::adaptive(value));
    }
    if value < 1.0 {
        fmt::adaptive(value)
    } else {
        fmt::short(value, fmt::Form::Label)
    }
}

/// The first row below this venue's own spread, including a coarse exchange's blank tick.
fn below_mid(rows: &[GridRow]) -> Option<i64> {
    let bid = rows.iter().find(|row| row.bid_value > 0.0)?.price_ticks;
    let ask = rows.iter().rfind(|row| row.ask_value > 0.0)?.price_ticks;
    (ask > bid).then(|| bid + (ask - bid - 1) / 2)
}

/// Draw the depth behind the amount so a large level never moves the text or the click target.
fn depth_cell(
    column: &BookColumn,
    row: &GridRow,
    quote: &str,
    peak: f64,
    mid: Option<i64>,
    press: impl Fn(&RowBinding, &MouseDownEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let p = MoonPalette::active(cx);
    let core = column.selected.core;
    let ticks = row.price_ticks;
    let mut line = cell(cx).debug_selector(|| format!("books-row-{core}-{ticks}"));
    let placing = column.feedback == Feedback::Placing(ticks);
    // The fill carries the side. Keep the digits legible even over a full-width bar.
    for (value, tint) in [(row.bid_value, p.green), (row.ask_value, p.red)] {
        if value <= 0.0 {
            continue;
        }
        let fraction = (value / peak) as f32;
        line = line.child(
            div()
                .debug_selector(|| format!("books-bar-{core}-{ticks}"))
                .absolute()
                .left_0()
                .top(px(1.0))
                .bottom(px(1.0))
                .w(relative(fraction))
                .bg(design::moon_alpha(
                    tint,
                    if p.is_light() { 0.14 } else { 0.20 },
                )),
        );
        if !placing {
            line = line.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_right()
                    .truncate()
                    .debug_selector(|| format!("books-value-{core}-{ticks}"))
                    .when(fraction > 0.8, |value| value.font_weight(FontWeight::BOLD))
                    .child(volume(value, row, quote)),
            );
        }
    }
    if mid == Some(ticks) {
        line = line.child(
            div()
                .debug_selector(|| format!("books-mid-{core}"))
                .absolute()
                .inset_0()
                .border_t_1()
                .border_dashed()
                .border_color(rgb(p.text_muted)),
        );
    }
    if placing {
        return line.child(
            div()
                .flex_none()
                .debug_selector(|| "books-placing".into())
                .font_family(design::ui_font())
                .text_color(rgb(p.accent))
                .child(t!("exchange_books.placing").to_string()),
        );
    }
    if column.feedback == Feedback::Placed && column.confirmed_row == Some(ticks) {
        line = line.child(
            h_flex()
                .flex_none()
                .debug_selector(|| "books-confirmed".into())
                .child(
                    MoonIcon::empty()
                        .path("icons/arrow-right.svg")
                        .text_color(rgb(p.accent))
                        .size(design::ui_px(cx, 12.0)),
                ),
        );
    }
    line.gap(design::ui_px(cx, 4.0))
        .when_some(column.bind(row), |line, binding| {
            line.cursor_pointer()
                .hover(move |style| style.border_1().border_color(rgb(p.accent)))
                .on_any_mouse_down(move |event, window, cx| press(&binding, event, window, cx))
        })
}

/// Preserve the place of a missing venue, including the pair whose listing is absent.
fn empty_book(column: &BookColumn, pair: &str, cx: &App) -> Div {
    let core = column.selected.core;
    let absent = column.selected.connected && matches!(column.selected.listing, Listing::NotListed);
    let label = if !column.selected.connected {
        t!("exchange_books.offline")
    } else if absent {
        t!("exchange_books.unlisted")
    } else {
        t!("exchange_books.loading")
    };
    rows()
        .items_center()
        .text_center()
        .text_size(design::t_caption(cx))
        .text_color(rgb(MoonPalette::active(cx).text_muted))
        .gap(design::ui_px(cx, 4.0))
        .px(design::ui_px(cx, ROW_PAD))
        .child(
            div()
                .max_w_full()
                .debug_selector(|| format!("books-empty-{core}"))
                .when(absent, |line| {
                    line.font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(MoonPalette::active(cx).text))
                })
                .child(label.to_string()),
        )
        .when(absent, |body| {
            body.child(
                div()
                    .max_w_full()
                    .truncate()
                    .debug_selector(|| format!("books-empty-pair-{core}"))
                    .font_family(design::mono())
                    .child(pair.to_owned()),
            )
        })
}

/// Each exchange scales its bars independently and retains its own spread and empty ticks.
fn book(
    column: &BookColumn,
    model: &BooksViewModel,
    press: impl Fn(&RowBinding, &MouseDownEvent, &mut Window, &mut App) + Clone + 'static,
    pick: impl Fn(CoreId, &ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let core = column.selected.core;
    let body = if let Some(instrument) = &model.instrument
        && !column.rows.is_empty()
    {
        let peak = column
            .rows
            .iter()
            .fold(0.0_f64, |peak, r| peak.max(r.bid_value).max(r.ask_value));
        let mid = below_mid(&column.rows);
        rows()
            .when(!column.selected.connected, |body| body.opacity(0.4))
            .children(column.rows.iter().map(|row| {
                depth_cell(
                    column,
                    row,
                    &instrument.chart.quote,
                    peak,
                    mid,
                    press.clone(),
                    cx,
                )
            }))
    } else {
        empty_book(column, &model.pair, cx)
    };
    v_flex()
        .debug_selector(|| format!("books-col-{core}"))
        .flex_none()
        .h_full()
        .w(design::ui_px(cx, COLUMN_W))
        .overflow_hidden()
        .border_r_1()
        .border_color(rgb(MoonPalette::active(cx).border))
        .child(book_header(column, model.size, pick, cx))
        .child(body)
}

/// The price rail is a sibling of the viewport. The scrollbar is a sibling of its moving content.
pub(super) fn books(
    model: &BooksViewModel,
    scroll: &ScrollHandle,
    press: impl Fn(&RowBinding, &MouseDownEvent, &mut Window, &mut App) + Clone + 'static,
    pick: impl Fn(CoreId, &ClickEvent, &mut Window, &mut App) + Clone + 'static,
    connect: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let p = MoonPalette::active(cx);
    let root = h_flex()
        .debug_selector(|| "books-root".into())
        .size_full()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .font_family(design::ui_font())
        .text_size(design::t_caption(cx))
        .text_color(rgb(p.text))
        .bg(rgb(p.table_body));
    let (text, detail) = match &model.state {
        PanelState::Columns => {
            let strip = h_flex()
                .debug_selector(|| "books-strip".into())
                .id("exchange-books-scroll")
                .size_full()
                .overflow_x_scroll()
                .track_scroll(scroll)
                .children(
                    model
                        .columns
                        .iter()
                        .map(|column| book(column, model, press.clone(), pick.clone(), cx)),
                );
            let bar = moon_scrollbar_overlay_with_palette(
                "exchange-books-scrollbar",
                scroll,
                MoonScrollAxis::Horizontal,
                MoonScrollbarVisibility::Always,
                p,
                window,
                cx,
            );
            let rail = prices(model, cx);
            // Reserve the same space below every row stack, even on the first frame when
            // the scroll handle has yet to learn its range.
            let track = design::ui_px(cx, MOON_SCROLLBAR_TRACK);
            return root.child(rail.pb(track)).child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .child(strip.pb(track))
                    .children(bar),
            );
        }
        PanelState::NoChart => (t!("exchange_books.no_chart"), None),
        PanelState::Loading => (t!("exchange_books.loading"), None),
        PanelState::OneCore => (t!("exchange_books.one_core"), None),
        PanelState::AllOnChartMarket => (
            t!("exchange_books.same_market"),
            Some(t!("exchange_books.same_market_help")),
        ),
        PanelState::NoneFit { .. } => (
            t!("exchange_books.none_fit"),
            Some(t!("exchange_books.none_fit_help")),
        ),
    };
    let mut line = div()
        .max_w_full()
        .debug_selector(|| "books-state-title".into())
        .id("exchange-books-state")
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(p.text))
        .child(text.to_string());
    if let PanelState::NoneFit { excluded } = &model.state {
        line = line.tooltip(text_tooltip(exclusions(excluded)));
    }
    root.justify_center().child(
        v_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .text_center()
            .overflow_hidden()
            .text_color(rgb(p.text_muted))
            .gap(design::ui_px(cx, 4.0))
            .px(design::ui_px(cx, 12.0))
            .child(line)
            .when_some(detail, |column, hint| {
                column.child(
                    div()
                        .max_w_full()
                        .debug_selector(|| "books-state-hint".into())
                        .child(hint.to_string()),
                )
            })
            .when(model.state == PanelState::OneCore, |column| {
                column.child(
                    div()
                        .mt(design::ui_px(cx, 6.0))
                        .debug_selector(|| "books-connect".into())
                        .child(
                            MoonButton::new("exchange-books-connect")
                                .variant(MoonButtonVariant::Solid)
                                .label(t!("exchange_books.connect").to_string())
                                .on_click(connect)
                                .render(),
                        ),
                )
            }),
    )
}
