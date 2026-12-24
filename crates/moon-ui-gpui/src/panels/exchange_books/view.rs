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

use super::adapter::{BookColumn, BookState, BooksViewModel, Feedback, Grid, RowBinding};
use super::columns::{Exclusion, Listing, PanelState};
use super::grid::GridRow;
use super::pointer::Rows;
use crate::design;
use crate::display_text::flatten_lines;
use crate::panels::common::text_tooltip;

/// Use the shared venue formatter for the brand, unknown ordinals and DEX suffix.
pub(super) fn market_kind(key: &str) -> Cow<'_, str> {
    match key {
        "common.exchange_spot" => t!("exchange_books.spot"),
        "common.exchange_futures" => t!("exchange_books.futures"),
        _ => t!(key),
    }
}

/// Use the same reason in the chooser and the no-match tooltip.
pub(super) fn reason_text(reason: Exclusion) -> Cow<'static, str> {
    match reason {
        Exclusion::Workspace => t!("exchange_books.workspace"),
        Exclusion::Quote => t!("exchange_books.quote"),
        Exclusion::Scale => t!("exchange_books.scale"),
        Exclusion::Instrument => t!("exchange_books.instrument"),
    }
}

/// Show which configured cores could not contribute a comparable quote.
fn exclusions(excluded: &[(String, Exclusion)]) -> String {
    excluded
        .iter()
        .map(|(name, reason)| {
            let why = reason_text(*reason);
            format!("{} — {why}", flatten_lines(name))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A missing preset size stays visibly unknown.
pub(super) fn order_size(size: Option<f64>) -> String {
    size.map(|size| t!("report.valuation_total", amount = fmt::compact(size, 8)).to_string())
        .unwrap_or_else(|| "—".into())
}

/// The normal book width expands only for an override that would obscure the core control.
pub(super) const COLUMN_W: f32 = 132.0;
const PICKER_MIN_W: f32 = 56.0;
pub(super) const HEADER_H: f32 = 36.0;
const HEADER_PAD: f32 = 8.0;
const EYE: f32 = 12.0;
const EYE_GAP: f32 = 4.0;
/// The least room for a venue name, with its insets, beside the eye and a warning.
const NAME_MIN_W: f32 = 48.0;
pub(super) const ROW_H: f32 = 17.0;
const ROW_PAD: f32 = 6.0;
const VALUE_STEP: f32 = -3.0;
const DETAIL_STEP: f32 = -4.0;

/// GPUI snaps adjacent rows to logical pixels. Share the snapped pitch with the canvas.
fn row_height(cx: &App) -> f32 {
    design::ui_value(cx, ROW_H).round().max(1.)
}

/// Poll the venue strip after the header has taken its space.
pub(super) fn half_rows(scroll: &ScrollHandle, cx: &App) -> i64 {
    half_rows_for_height(scroll.bounds().size.height, cx)
}

/// Count the rows that fit between the two-line header and the scrollbar.
fn whole_rows(height: Pixels, cx: &App) -> usize {
    let body = f32::from(height) - design::ui_value(cx, HEADER_H + MOON_SCROLLBAR_TRACK);
    (body / row_height(cx)).floor() as usize
}

/// Center an odd number of whole rows. A partial cell must never take an order.
pub(super) fn half_rows_for_height(height: Pixels, cx: &App) -> i64 {
    if height <= px(0.) {
        // The first sample precedes layout. Start with the mockup's full ladder.
        return 14;
    }
    (whole_rows(height, cx).saturating_sub(1) / 2) as i64
}

/// All venues share the same two-line header and row geometry.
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
        .text_color(rgb(design::chrome_label_color(MoonPalette::active(cx))))
}

/// Center the complete rows around the shared anchor.
fn rows() -> Div {
    v_flex()
        .flex_1()
        .min_h_0()
        .justify_center()
        .overflow_hidden()
}

/// Align the exchange columns to the very same clipped plot.
fn plot(grid: Option<Grid>) -> Div {
    rows()
        .relative()
        .when_some(grid.and_then(|grid| grid.band), |body, band| {
            body.flex_none()
                .mt(px(band.top.max(0.)))
                .h(px(
                    (band.axis.bottom - band.axis.top) / band.scale + band.bottom.min(0.)
                ))
        })
}

/// Absolute placement keeps the printed price, volume and hit box on the same row.
fn place(cell: Div, grid: Grid, ticks: i64) -> Div {
    cell.when_some(grid.band, |cell, band| {
        let center = band.y(ticks as f64 * grid.tick);
        let height = (grid.unit() * f64::from(band.axis.price_to_px)) as f32 / band.scale;
        cell.absolute()
            .left_0()
            .top(px(center - height * 0.5))
            .h(px(height))
            .items_center()
    })
}

/// Numerals sit on a common right edge independent of the depth fill behind them.
fn cell(cx: &App) -> Div {
    h_flex()
        .relative()
        .flex_none()
        .w_full()
        .min_w_0()
        .h(px(row_height(cx)))
        .line_height(px(row_height(cx)))
        .px(design::ui_px(cx, ROW_PAD))
        .text_size(design::t_body_step_px(cx, VALUE_STEP))
        .font_family(design::mono())
        .whitespace_nowrap()
        .justify_end()
        .overflow_hidden()
}

/// The tooltip and click binding use the same native tick even on an empty spread row.
pub(super) fn row_price(grid: Grid, ticks: i64) -> String {
    let decimals = tick_decimals(grid.tick);
    format!("{:.decimals$}", ticks as f64 * grid.tick)
}

/// The neighboring chart already supplies prices for aligned rows.
fn price_on_hover(line: Div, grid: Grid, ticks: i64, core: CoreId) -> AnyElement {
    if grid.band.is_some() {
        return line.into_any_element();
    }
    line.id(SharedString::from(format!("book-price-{core}-{ticks}")))
        .tooltip(crate::panels::common::text_tooltip_value(row_price(
            grid, ticks,
        )))
        .into_any_element()
}

/// Reserve a usable core control beside the exact override. Measuring the amount even during
/// feedback prevents adjacent order targets from moving when a result replaces the label.
fn column_width(column: &BookColumn, size: Option<f64>, cx: &App) -> f32 {
    let standard = design::ui_value(cx, COLUMN_W);
    if !column.own_size(size) {
        return standard;
    }
    let suffix = format!("· {}", order_size(column.selected.size_usdt));
    let amount =
        design::ui_text_width_zoomed(cx, &suffix, design::BODY_TEXT + DETAIL_STEP, 400.0, false);
    // Two 4px insets and a 4px gap. A shared book also needs the trigger border and caret.
    let control = if column.cores.len() > 1 {
        PICKER_MIN_W
    } else {
        32.0
    };
    standard.max(amount.ceil() + design::ui_value(cx, control + 12.0) + 2.0)
}

/// Name what froze the depth that is still drawn.
fn frozen_text(column: &BookColumn) -> Cow<'static, str> {
    if column.state() == BookState::Quiet {
        t!("exchange_books.quiet")
    } else {
        t!("exchange_books.offline")
    }
}

/// Keep feedback visible even when the pending tick leaves the viewport. A final result
/// remains the trigger for a shared market, while only a pending order locks the picker.
fn core_line(
    column: &BookColumn,
    size: Option<f64>,
    width: f32,
    pick: impl Fn(CoreId, &ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let p = MoonPalette::active(cx);
    let selected = &column.selected;
    let core = selected.core;
    let line = detail(cx).debug_selector(|| format!("books-detail-{core}"));
    let status = match column.feedback {
        Feedback::Placing(_) => Some((t!("exchange_books.placing"), p.text)),
        Feedback::Placed => Some((t!("exchange_books.placed"), design::positive_color(p))),
        Feedback::NotPlaced => Some((t!("exchange_books.not_placed"), design::danger_color(p))),
        Feedback::Idle => None,
    };
    let has_status = status.is_some();
    let full = flatten_lines(&selected.name);
    let picker = column.cores.len() > 1 && !column.feedback.locked();
    let warning = column.frozen() && !column.rows.is_empty() && !picker;
    let suffix = if has_status {
        None
    } else if warning {
        Some(frozen_text(column).into_owned())
    } else if column.own_size(size) {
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
    // Narrow splits can fit the amount or the picker, but not both. The full value
    // remains in the header tooltip when the picker needs the entire second line.
    let compact = picker && tail + PICKER_MIN_W + 10. > width;
    let suffix = if compact { None } else { suffix };
    let remaining = width - 2.0 - if compact { 0. } else { tail } - chrome;
    // Reclaim the outer padding before shortening a name beside a long translated status.
    let pad = if suffix.is_some()
        && (picker || measure(&full, true) > remaining - design::ui_value(cx, 2.0 * HEADER_PAD))
    {
        4.0
    } else {
        HEADER_PAD
    };
    let budget = remaining - design::ui_value(cx, 2.0 * pad);
    let (name, color) = if let Some((text, color)) = status {
        (text.into_owned(), color)
    } else {
        let (name, _) = design::fit_text(&full, budget, |s| measure(s, true));
        (name, design::chrome_label_color(p))
    };
    let identity = h_flex().min_w_0().overflow_hidden().debug_selector(|| {
        if has_status {
            format!("books-status-{core}")
        } else {
            format!("books-name-{core}")
        }
    });
    let identity = if picker {
        let trigger =
            (measure(&name, !has_status).ceil() + chrome).max(design::ui_value(cx, PICKER_MIN_W));
        identity.child(super::picker::Trigger {
            button: MoonButton::new("exchange-books-pick")
                .xsmall()
                .variant(MoonButtonVariant::Panel)
                .width(trigger)
                .padding_x(4.0)
                .segment(
                    MoonButtonSegment::new(name)
                        .mono(!has_status)
                        .color(if has_status { color } else { p.text })
                        .font_size(design::BODY_TEXT + DETAIL_STEP)
                        .line_height(13.0)
                        .weight(400.0),
                )
                .trailing_icon(
                    MoonButtonIconSlot::caret(MoonDisclosureDirection::DownUp, false).size(8.0),
                )
                .tooltip(full),
            pick: std::rc::Rc::new(move |event, window, cx| pick(core, event, window, cx)),
        })
    } else {
        identity
            .when(!has_status, |name| name.font_family(design::mono()))
            .text_color(rgb(color))
            .child(name)
    };
    line.px(design::ui_px(cx, pad))
        .gap(gap)
        .child(identity)
        .when_some(suffix, |line, text| {
            line.child(
                div()
                    .flex_none()
                    .when(warning, |status| status.ml_auto())
                    .debug_selector(|| format!("books-suffix-{core}"))
                    .text_color(rgb(if warning {
                        design::danger_color(p)
                    } else {
                        design::chrome_label_color(p)
                    }))
                    .child(text),
            )
        })
}

/// The eye explains why this column has no order cursor. Its tooltip replaces the header's own,
/// while the wheel still scrolls the strip.
fn view_only_mark(core: CoreId, cx: &App) -> Stateful<Div> {
    div()
        .id(SharedString::from(format!("books-view-only-{core}")))
        .debug_selector(|| format!("books-view-only-{core}"))
        .block_mouse_except_scroll()
        .flex_none()
        .pr(design::ui_px(cx, HEADER_PAD))
        .tooltip(text_tooltip(t!("exchange_books.view_only").to_string()))
        .child(
            MoonIcon::empty()
                .path("icons/eye.svg")
                .text_color(rgb(MoonPalette::active(cx).text_muted))
                .size(design::ui_px(cx, EYE)),
        )
}

/// Full identity and units stay accessible even when a long title is ellipsized.
fn book_header(
    column: &BookColumn,
    size: Option<f64>,
    width: f32,
    pick: impl Fn(CoreId, &ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    let selected = &column.selected;
    let core = selected.core;
    let name = flatten_lines(&selected.name);
    let caption = caption::venue_label(&column.venue, &market_kind);
    let mut tip = format!("{caption} · {name}");
    if column.own_size(size) {
        tip.push_str(&format!(" · {}", order_size(selected.size_usdt)));
    }
    if column.feedback == Feedback::NotPlaced {
        tip.push('\n');
        tip.push_str(&t!("exchange_books.timeout"));
    }
    if column.rows.first().is_some_and(|row| row.in_usd) {
        tip.push('\n');
        tip.push_str(&t!("exchange_books.volumes"));
    }
    // Without a stated width the shrinking row would measure the name down to its ellipsis.
    let name_w = design::ui_text_width_zoomed(cx, &caption, design::BODY_TEXT - 2.0, 600.0, false)
        .ceil()
        + design::ui_value(cx, HEADER_PAD + EYE_GAP);
    let mut heading = title(caption, cx).debug_selector(|| format!("books-title-{core}"));
    // Give the warning its own slot when line two belongs to a result or picker.
    let frozen = column.frozen()
        && !column.rows.is_empty()
        && (column.feedback != Feedback::Idle || column.cores.len() > 1);
    if column.view_only() {
        // The name yields only what the eye and the warning need.
        heading = h_flex()
            .w_full()
            .flex_none()
            .child(
                heading
                    .w(px(name_w))
                    .flex_initial()
                    .pr(design::ui_px(cx, EYE_GAP)),
            )
            .child(view_only_mark(core, cx));
    } else if frozen {
        heading = h_flex().w_full().flex_none().child(heading.flex_1());
    }
    // A viewed book has no order to warn about, so there the venue name outranks the word. The
    // book stays dimmed and the tooltip still names the reason.
    let warning = frozen_text(column).into_owned();
    let warned = frozen
        && (!column.view_only() || {
            let word = design::ui_text_width_zoomed(
                cx,
                &warning,
                design::BODY_TEXT + DETAIL_STEP,
                400.0,
                false,
            );
            width - 1.0 - word.ceil() - design::ui_value(cx, EYE + 2.0 * HEADER_PAD)
                >= name_w.min(design::ui_value(cx, NAME_MIN_W))
        });
    if frozen && !warned {
        tip.push('\n');
        tip.push_str(&warning);
    }
    if warned {
        heading = heading.child(
            div()
                .ml_auto()
                .debug_selector(|| format!("books-offline-{core}"))
                .pr(design::ui_px(cx, HEADER_PAD))
                .flex_none()
                .whitespace_nowrap()
                .line_height(design::ui_px(cx, 13.0))
                .text_size(design::t_body_step_px(cx, DETAIL_STEP))
                .text_color(rgb(design::danger_color(MoonPalette::active(cx))))
                .child(warning),
        );
    }
    header(cx)
        .debug_selector(|| format!("books-head-{core}"))
        .id(SharedString::from(format!(
            "exchange-books-header-{:?}",
            selected.venue
        )))
        .tooltip(text_tooltip(tip))
        .child(heading)
        .child(core_line(column, size, width, pick, cx))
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
pub(super) fn below_mid(rows: &[GridRow]) -> Option<i64> {
    let bid = rows.iter().position(|row| row.bid_value > 0.0)?;
    let ask = rows.iter().rposition(|row| row.ask_value > 0.0)?;
    (bid > ask).then(|| rows[ask + (bid - ask) / 2 + 1].price_ticks)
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
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(if p.is_light() { p.text } else { p.accent }))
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

/// The coin is missing from a connected exchange.
fn absent(column: &BookColumn) -> bool {
    column.state() != BookState::Offline && matches!(column.selected.listing, Listing::NotListed)
}

/// Name what a book without usable rows waits for.
fn state_text(column: &BookColumn) -> Cow<'static, str> {
    match column.state() {
        _ if absent(column) => t!("exchange_books.unlisted"),
        BookState::Offline | BookState::Quiet => frozen_text(column),
        BookState::Empty => t!("exchange_books.no_orders"),
        // A live book without a price grid is waiting for the chart's price.
        BookState::Loading | BookState::Live => t!("exchange_books.loading"),
    }
}

/// Say on one line why there is no depth to draw.
fn empty_book(column: &BookColumn, cx: &App) -> Div {
    let core = column.selected.core;
    let absent = absent(column);
    let label = state_text(column);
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
}

/// Each exchange scales its bars independently and retains its own spread and empty ticks.
fn book(
    column: &BookColumn,
    width: f32,
    detached: bool,
    model: &BooksViewModel,
    viewport_height: Pixels,
    press: impl Fn(&RowBinding, &MouseDownEvent, &mut Window, &mut App) + Clone + 'static,
    pick: impl Fn(CoreId, &ClickEvent, &mut Window, &mut App) + 'static,
    aim: impl FnOnce(Box<dyn Fn(Pixels) -> Option<RowBinding>>),
    cx: &App,
) -> Div {
    let core = column.selected.core;
    // The column and its rows can have different ancestor clips. Certify the
    // actual two-line header in this frame, including after workspace scrolling.
    let visible_plot = std::rc::Rc::new(std::cell::Cell::new(None::<Bounds<Pixels>>));
    let identity = visible_plot.clone();
    let body = if let Some(instrument) = &model.instrument
        && let Some(grid) = model.grid
        && !column.rows.is_empty()
    {
        let peak = column
            .rows
            .iter()
            .fold(0.0_f64, |peak, r| peak.max(r.bid_value).max(r.ask_value));
        let mid = below_mid(&column.rows);
        // A resize can precede the next sample. Crop the retained grid from the same
        // origin as the plot so each hit cell stays on its painted price.
        let rows = &column.rows;
        let visible = if grid.band.is_some() || viewport_height <= px(0.) {
            rows.as_slice()
        } else {
            let count = whole_rows(viewport_height, cx);
            if detached {
                &rows[..count.min(rows.len())]
            } else {
                let trim = rows.len().saturating_sub(count).div_ceil(2);
                rows.get(trim..rows.len().saturating_sub(trim))
                    .unwrap_or_default()
            }
        };
        let body = plot(Some(grid))
            .when(detached && grid.band.is_none(), |body| {
                // The canvas projects from the full sampled grid. Keep its origin at
                // the header even when only a prefix of the rows can take clicks.
                body.justify_start()
                    .flex_none()
                    .h(px(column.rows.len() as f32 * row_height(cx)))
            })
            .debug_selector(|| format!("books-plot-{core}"))
            .when(column.frozen(), |body| body.opacity(0.4));
        // ScrollHandle still describes the prior frame during render. Prepaint sees
        // the actual row boxes and every ancestor clip, including a resized dock.
        let whole = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let painted = whole.clone();
        let depth = model.depth_theme.is_some();
        let drawn: Vec<&GridRow> = visible
            .iter()
            .filter(|row| depth || grid.full_row(row.price_ticks))
            .collect();
        let continuous = grid.band.filter(|_| depth);
        let body = body.when(continuous.is_none(), |body| {
            body.on_children_prepainted(move |mut rows, window, _| {
                let clip = window.content_mask().bounds;
                if depth && !rows.is_empty() {
                    rows.remove(0); // Full-height canvas, never a row.
                }
                *painted.borrow_mut() = rows
                    .into_iter()
                    .enumerate()
                    .filter(|(_, row)| row.top() >= clip.top() && row.bottom() <= clip.bottom())
                    .collect();
            })
        });
        // A click and a key take a row only while the whole of it is on screen.
        let on_screen = whole.clone();
        let certified = std::rc::Rc::new(move |binding: &RowBinding, y: Pixels| {
            let Some(clip) = identity.get() else {
                return false;
            };
            if let Some(band) = continuous {
                // Continuous depth trades native ticks even at a coarser ladder zoom.
                let center = band
                    .axis
                    .row((binding.price_ticks as f64 * grid.tick) as f32, f32::MAX);
                let half = (grid.tick * f64::from(band.axis.price_to_px) * 0.5) as f32;
                center - half >= band.axis.top.max(f32::from(clip.top()) * band.scale)
                    && center + half <= band.axis.bottom.min(f32::from(clip.bottom()) * band.scale)
            } else {
                on_screen
                    .borrow()
                    .iter()
                    .any(|(_, row): &(usize, Bounds<Pixels>)| y >= row.top() && y < row.bottom())
            }
        });
        let bindings: Vec<_> = drawn.iter().map(|row| column.bind(row)).collect();
        let native = continuous.zip(column.depth_binding());
        let check = certified.clone();
        aim(Box::new(move |y| {
            let binding = if continuous.is_some() {
                let (band, target) = native.as_ref()?;
                RowBinding::at_y(target, *band, f32::from(y))?
            } else {
                let whole = whole.borrow();
                let (index, _) = whole
                    .iter()
                    .find(|(_, row)| y >= row.top() && y < row.bottom())?;
                bindings.get(*index)?.clone()?
            };
            check(&binding, y).then_some(binding)
        }));
        let press = move |binding: &RowBinding,
                          event: &MouseDownEvent,
                          window: &mut Window,
                          cx: &mut App| {
            if certified(binding, event.position.y) {
                press(binding, event, window, cx);
            }
        };
        if let Some(theme) = &model.depth_theme {
            let body = body
                .debug_selector(|| format!("books-depth-{core}"))
                .child(column.depth.canvas(grid, theme, row_height(cx)));
            if let Some(band) = grid.band {
                body.when_some(column.depth_binding(), |body, binding| {
                    body.cursor_pointer()
                        .on_any_mouse_down(move |event, window, cx| {
                            if let Some(row) =
                                RowBinding::at_y(&binding, band, f32::from(event.position.y))
                            {
                                press(&row, event, window, cx);
                            }
                        })
                })
            } else {
                body.children(drawn.iter().map(|row| {
                    let press = press.clone();
                    let line = cell(cx)
                        .debug_selector(|| format!("books-depth-row-{core}-{}", row.price_ticks))
                        .when_some(column.bind(row), |line, binding| {
                            line.cursor_pointer()
                                .on_any_mouse_down(move |event, window, cx| {
                                    press(&binding, event, window, cx)
                                })
                        });
                    price_on_hover(line, grid, row.price_ticks, core)
                }))
            }
        } else {
            body.children(drawn.iter().map(|row| {
                let line = depth_cell(
                    column,
                    row,
                    &instrument.chart.quote,
                    peak,
                    mid,
                    press.clone(),
                    cx,
                );
                price_on_hover(
                    place(line, grid, row.price_ticks),
                    grid,
                    row.price_ticks,
                    core,
                )
            }))
        }
    } else {
        empty_book(column, cx)
    };
    v_flex()
        .debug_selector(|| format!("books-col-{core}"))
        .flex_none()
        .h_full()
        .w(px(width))
        .overflow_hidden()
        .border_r_1()
        .border_color(rgb(MoonPalette::active(cx).border))
        .child(book_header(column, model.size, width, pick, cx))
        .child(body)
        .on_children_prepainted(move |children, window, _| {
            let clip = window.content_mask().bounds;
            visible_plot.set(match children.as_slice() {
                [head, body] if whole_header(head, &clip, window.scale_factor()) => {
                    Some(body.intersect(&clip))
                }
                _ => None,
            });
        })
}

/// Compare painted edges after pixel snapping. Fractional horizontal scroll can
/// make two coordinates of the same physical edge differ in content space.
pub(super) fn whole_header(head: &Bounds<Pixels>, clip: &Bounds<Pixels>, scale: f32) -> bool {
    let device = |x: Pixels| (f32::from(x) * scale).round();
    !head.is_empty()
        && device(head.top()) >= device(clip.top())
        && device(head.bottom()) <= device(clip.bottom())
        && device(head.left()) >= device(clip.left())
        && device(head.right()) <= device(clip.right())
}

/// The tracked child bounds precede scrolling. Check the current offset at press time so
/// a sliver of depth without its full identity and amount can never authorize an order.
fn visible_book(scroll: &ScrollHandle, index: usize, x: Pixels, scale: f32) -> bool {
    let viewport = scroll.bounds();
    let Some(book) = scroll.bounds_for_item(index) else {
        return false;
    };
    let left = book.origin.x + scroll.offset().x;
    let right = left + book.size.width;
    // Equal device edges need not survive a content-space addition bit for bit.
    let device = |x: Pixels| (f32::from(x) * scale).round();
    device(left) >= device(viewport.left())
        && device(right) <= device(viewport.right())
        && x >= left
        && x < right
}

/// Say why a trading key over this panel has no row to take its price from.
pub(super) fn refusal(
    model: &BooksViewModel,
    scroll: &ScrollHandle,
    position: Point<Pixels>,
) -> String {
    if let Some((title, _)) = empty_message(model) {
        return title.into_owned();
    }
    let x = position.x - scroll.offset().x;
    let column = scroll
        .bounds()
        .contains(&position)
        .then(|| {
            model.visible().enumerate().find_map(|(index, column)| {
                let book = scroll.bounds_for_item(index)?;
                (x >= book.left() && x < book.right()).then_some(column)
            })
        })
        .flatten();
    let reason = match column {
        Some(column) if column.view_only() => t!("exchange_books.view_only"),
        Some(column) if column.feedback.locked() => t!("exchange_books.placing"),
        Some(column) if column.rows.is_empty() || column.frozen() => state_text(column),
        _ => return t!("exchange_books.no_row").into_owned(),
    };
    let venue = column.map(|column| caption::venue_label(&column.venue, &market_kind));
    format!("{}: {reason}", venue.unwrap_or_default())
}

/// The localized title and optional remedy displayed as a single empty state.
type EmptyMessage = (Cow<'static, str>, Option<Cow<'static, str>>);

/// A state with columns has no empty message. Keep the title and its remedy together.
pub(super) fn empty_message(model: &BooksViewModel) -> Option<EmptyMessage> {
    Some(match &model.state {
        PanelState::Columns => return None,
        PanelState::AllOff => (t!("books.venues.all_off"), None),
        PanelState::Nowhere => (t!("books.venues.nowhere"), None),
        PanelState::NoChart => (t!("exchange_books.no_chart"), None),
        PanelState::Loading => (t!("exchange_books.loading"), None),
        PanelState::OneCore => (t!("exchange_books.one_core"), None),
        PanelState::HiddenByMode => (
            t!("exchange_books.hidden_by_mode"),
            Some(t!("exchange_books.hidden_by_mode_help")),
        ),
        PanelState::AllAtCharts => (t!("exchange_books.all_at_charts"), None),
        PanelState::NoneFit { .. } => (
            t!("exchange_books.none_fit"),
            Some(t!("exchange_books.none_fit_help")),
        ),
    })
}

/// The viewport spans all venues. The scrollbar overlays their moving content.
pub(super) fn books(
    model: &BooksViewModel,
    strip: (&ScrollHandle, f32, bool),
    rows: &Rows,
    press: impl Fn(&RowBinding, &MouseDownEvent, &mut Window, &mut App) + Clone + 'static,
    pick: impl Fn(CoreId, &ClickEvent, &mut Window, &mut App) + Clone + 'static,
    connect: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let (scroll, width, detached) = strip;
    rows.clear();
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
    let Some((text, detail)) = empty_message(model) else {
        let layout = super::strip::Strip::fit(
            model
                .visible()
                .map(|column| column_width(column, model.size, cx))
                .collect(),
            width,
            window.scale_factor(),
            scroll,
        );
        let wheel = scroll.clone();
        let motion =
            window.use_keyed_state("books-wheel", cx, |_, _| super::strip::Wheel::default());
        let strip = h_flex()
            .debug_selector(|| "books-strip".into())
            .id("exchange-books-scroll")
            .size_full()
            .overflow_x_scroll()
            .track_scroll(scroll)
            .children(model.visible().enumerate().map(|(index, column)| {
                let scroll = scroll.clone();
                let shown = scroll.clone();
                let press = press.clone();
                book(
                    column,
                    layout.widths[index],
                    detached,
                    model,
                    scroll.bounds().size.height,
                    move |binding, event, window, cx| {
                        if visible_book(&scroll, index, event.position.x, window.scale_factor()) {
                            press(binding, event, window, cx);
                        }
                    },
                    pick.clone(),
                    |row| {
                        rows.push(move |at, scale| {
                            visible_book(&shown, index, at.x, scale)
                                .then(|| row(at.y))
                                .flatten()
                        });
                    },
                    cx,
                )
            }))
            .on_scroll_wheel(move |ev, window, cx| {
                if let Some(x) = motion.update(cx, |motion, _| layout.step(ev, motion)) {
                    if x != wheel.offset().x {
                        wheel.set_offset(point(x, px(0.)));
                        window.refresh();
                    }
                    cx.stop_propagation();
                }
            });
        let bar = moon_scrollbar_overlay_with_palette(
            "exchange-books-scrollbar",
            scroll,
            MoonScrollAxis::Horizontal,
            MoonScrollbarVisibility::Always,
            p,
            window,
            cx,
        );
        // Reserve the same space below every row stack, even on the first frame when
        // the scroll handle has yet to learn its range.
        let track = design::ui_px(cx, MOON_SCROLLBAR_TRACK);
        return root.child(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_hidden()
                .child(strip.pb(track))
                .children(bar),
        );
    };
    let mut line = div()
        .max_w_full()
        .debug_selector(|| "books-state-title".into())
        .id("exchange-books-state")
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(p.text))
        .when(model.state == PanelState::HiddenByMode, |line| {
            line.truncate().tooltip(text_tooltip(text.to_string()))
        })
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
                        .id("exchange-books-help")
                        .max_w_full()
                        .debug_selector(|| "books-state-hint".into())
                        .when_some(
                            match &model.state {
                                PanelState::NoneFit { excluded } => Some(exclusions(excluded)),
                                _ => None,
                            },
                            |hint, reasons| hint.tooltip(text_tooltip(reasons)),
                        )
                        .child(hint.to_string()),
                )
            })
            .when(
                model.state == PanelState::OneCore || model.state.offers_chooser(),
                |column| {
                    column.child(
                        div()
                            .mt(design::ui_px(cx, 6.0))
                            .debug_selector(|| "books-connect".into())
                            .child(
                                MoonButton::new("exchange-books-connect")
                                    .variant(MoonButtonVariant::Solid)
                                    .label(
                                        if model.state.offers_chooser() {
                                            t!("books.venues.pick")
                                        } else {
                                            t!("exchange_books.connect")
                                        }
                                        .to_string(),
                                    )
                                    .on_click(connect)
                                    .render(),
                            ),
                    )
                },
            ),
    )
}
