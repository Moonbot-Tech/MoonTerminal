//! The hover card over a closed-trade arrow: what the chart deliberately does not draw.
//!
//! The chart spends colour on the trade's SIDE and shape on its ACTION, which leaves no channel for
//! profit and loss — see [`moon_chart::trade_marks`]. That figure lives here instead, where there is
//! room to give it a currency and a sign.
//!
//! Split of responsibilities, mirroring [`super::news`]:
//! - the ARROWS are uploaded through the own-pass adapter (`chartdx::trade_history_sync`), because
//!   the chart scrolls with the live edge every frame without notifying GPUI;
//! - the CARD is a GPUI overlay, so wrapping, theme colours and the font-size slider come for free.
//!
//! # Why the hit test reads a retained snapshot
//!
//! It hit-tests the clusters the pane last UPLOADED, never a fresh clustering of the live view. The
//! rebuild signature quantizes the view scale into buckets, so inside one bucket the view keeps
//! moving while the GPU buffers do not; re-clustering from the live scale would answer about a
//! picture that is not on screen, and the card would list trades belonging to an arrow the user
//! cannot see.
//!
//! # Why the card is not gated behind Ctrl
//!
//! News marks sit in one fixed row along the axis, so a modifier is discoverable there. A trade
//! arrow is a few pixels wide and scattered across the plot; a Ctrl-gated card on it would simply
//! never be found. The cost is a GPUI repaint when the hovered arrow changes, bounded by the same
//! movement threshold the order-line hover already pays and by the hit test failing for almost
//! every pointer position.

mod fills;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod leak_fixture;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{MoonPalette, MoonSurface, MoonSurfaceVariant, h_flex, v_flex};
use rust_i18n::t;

use moon_chart::trade_marks::{ExitFill, HotAction, NO_FILL, piece_pnl};
use moon_core::db::{ChartTradeRecord, ReportStamp};
use moon_core::figures::Proj;
use moon_core::util::fmt;
use moon_core::util::now_unix_ms_i64;

use super::ChartPanel;
use crate::design;
use crate::problem_report::covers::{Alias, Kind, covered_name, covered_span, covered_sum};

/// Card width in logical pixels, before the UI-scale slider. Narrower than the news card: a trade
/// row is figures rather than prose, so it needs no room for a wrapped headline.
///
/// A FLOOR rather than the final width: a name longer than this fits grows the card instead of
/// being cut (see [`card_fit_w`]). The figures never need more, so a card whose text all fits
/// keeps exactly this width.
const CARD_W: f32 = 268.0;
/// Horizontal space a row loses to the card's own chrome, in logical pixels: `card_surface`
/// pads the column by 8 a side, inside MoonSurface's border of `ui(1.0)` a side (its `build`
/// sets exactly one, on all four edges, and adds no padding of its own). 8 + 8 + 1 + 1.
const CARD_CHROME_W: f32 = 18.0;
/// How many trades the card spells out before collapsing the rest into a counter. A dense cluster
/// can hold hundreds; the card exists to identify what is under the cursor, not to be a report.
const CARD_MAX_ITEMS: usize = 6;
/// Decimals used for the percentage figure, which is the same scale the Report's percent column
/// shows.
const PCT_DECIMALS: usize = 2;
/// Side labels. NOT dictionary entries: `locales/README.md` lists LONG and SHORT among the terms
/// this product deliberately leaves untranslated, beside BUY, SELL and PANIC SELL. They are the
/// instrument's own vocabulary and must stay consistent with the untranslated chart actions.
const SIDE_LONG: &str = "LONG";
/// See [`SIDE_LONG`].
const SIDE_SHORT: &str = "SHORT";

/// This chart's trade-arrow hover.
#[derive(Default)]
pub(super) struct TradeHoverState {
    /// The arrow under the cursor and the trades it stands for.
    hover: Option<TradeHover>,
    /// Point of the most recent hit test, carrying the same movement threshold the order-line and
    /// news hovers use.
    probe: Option<(f32, f32)>,
}

/// One resolved hover: which arrow grew, and which trades the card must list.
///
/// The record indices are resolved AT HIT TIME rather than at render time. They have to be: a
/// cluster's members index the pane's own filtered mark list, and the map back to the panel's
/// records lives beside the clusters in the retained geometry. Resolving later would mean reading a
/// snapshot that may already have been rebuilt under a different filter.
#[derive(Clone, PartialEq, Eq, Debug)]
struct TradeHover {
    /// Pane the arrow belongs to. A pane draws its own core's trades and, when it owns the
    /// history request, the admitted set, so the mark index below is still per pane and
    /// meaningless without it.
    pane: usize,
    /// The pane-local seed action survives re-clustering and distinguishes partial exits.
    anchor: HotAction,
    /// Indices into the panel's published record list, sorted and deduplicated so two overlapping
    /// clusters sharing a trade list it once.
    trades: Vec<(usize, usize)>,
    /// All local exit indices merged into the nearest single-trade arrow.
    hot: Vec<u32>,
}

impl ChartPanel {
    /// Update the hovered arrow from a pointer position.
    ///
    /// `within` is false when the pointer left the chart slot, which clears the hover.
    ///
    /// Args:
    ///     pos: Pointer position in the panel's device pixels.
    ///     within: Whether the pointer is still inside the chart slot.
    ///     cx: Panel context.
    ///
    /// Returns:
    ///     Whether the GPUI tree must repaint.
    pub(super) fn sync_trade_hover(
        &mut self,
        pos: (f32, f32),
        within: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if !within {
            return self.clear_trade_hover(cx);
        }
        // Raw pointer events arrive with subpixel jitter, and rescanning for it is wasted work.
        if !super::trade::hover_probe_due(self.trade_hover.probe, pos) {
            return false;
        }
        self.trade_hover.probe = Some(pos);
        match self.trade_hit(pos) {
            Some(hit) => self.apply_trade_hover(hit, cx),
            None => {
                self.rebuild_stale_trade_geometry(cx);
                false
            }
        }
    }

    /// Drop the hover when the pointer leaves the chart slot entirely.
    ///
    /// Args:
    ///     cx: Panel context used to republish the unhighlighted geometry.
    ///
    /// Returns:
    ///     Whether the GPUI tree must repaint.
    pub(super) fn clear_trade_hover(&mut self, cx: &mut Context<Self>) -> bool {
        self.trade_hover.probe = None;
        self.apply_trade_hover(None, cx)
    }

    /// Re-run the hit test from the last cursor position, without the movement threshold.
    ///
    /// The chart scrolls with the live edge between pointer events, so arrows slide out from under
    /// a resting cursor; the render path calls this so neither a grown arrow nor a card outlives
    /// the trade it belongs to.
    ///
    /// Args:
    ///     cx: Panel context used when the current hit changes the uploaded highlight.
    pub(super) fn revalidate_trade_hover(&mut self, cx: &mut Context<Self>) {
        if self.trade_hover.hover.is_none() {
            return;
        }
        let hit = match self.input.cursor.map(|pos| self.trade_hit(pos)) {
            Some(Some(hit)) => hit,
            None => None,
            Some(None) => {
                self.rebuild_stale_trade_geometry(cx);
                return;
            }
        };
        // No notify: this runs INSIDE render, and the card is built from the fresh state right
        // after — a notify here would schedule a repaint on every frame the chart scrolls.
        self.apply_trade_hover(hit, cx);
    }

    /// The cursor is past the span the pane's arrows were built over: rebuild them through the
    /// same path a hover rebuild takes, and leave the hover as it is for this frame.
    fn rebuild_stale_trade_geometry(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = self
            .input
            .cursor
            .and_then(|pos| self.input.pane_at(pos.0, pos.1))
        else {
            return;
        };
        self.chart.invalidate_trade_pane(pane);
        let b = self.backend.read(cx);
        self.chart.sync_orders_if_visible(&b.session, false);
    }

    /// Hit-test the drawn trade arrows at a panel-local device-pixel position.
    ///
    /// Args:
    ///     pos: Pointer position in panel-local device pixels.
    ///
    /// Returns:
    ///     `None` when the cursor lies outside the span the pane's arrows were built over, so the
    ///     geometry cannot answer; otherwise the resolved arrow and its panel-record indices, or
    ///     `Some(None)` when nothing drawn is hit.
    fn trade_hit(&self, pos: (f32, f32)) -> Option<Option<TradeHover>> {
        if !self.orderbook_only
            && let Some(pane) = self.input.pane_at(pos.0, pos.1)
            && let Some(map) = self.pane_map(pane)
            && pos.0 >= map.plot.x
            && pos.0 <= map.plot.x + map.plot.w
            && let Some(Some((lo, hi))) = self.chart.with_trade_geometry(pane, |geom| geom.span)
        {
            let t = map.time_at_x(pos.0);
            if !(t >= lo && t <= hi) {
                return None;
            }
        }
        Some(self.trade_hit_built(pos))
    }

    /// [`Self::trade_hit`] against the pane's built geometry, span already checked.
    fn trade_hit_built(&self, pos: (f32, f32)) -> Option<TradeHover> {
        // Book-only (broom) mode leaves the plot 1 px wide and the engine skips the whole layer
        // there, so without this guard the test would report hits on arrows never drawn.
        if self.orderbook_only {
            return None;
        }
        let pane = self.input.pane_at(pos.0, pos.1)?;
        let map = self.pane_map(pane)?;
        // Arrows exist only over the plot, never in the price-axis gutter or the order-book zone
        // beside it — the same clip the shader applies.
        if pos.0 < map.plot.x
            || pos.0 > map.plot.x + map.plot.w
            || pos.1 < map.plot.y
            || pos.1 > map.plot.y + map.plot.h
        {
            return None;
        }
        let (anchor, trades, hot) = self.chart.with_trade_geometry(pane, |geom| {
            let hit = moon_chart::trade_marks::hit_trade_marks_windowed(
                &geom.clusters,
                &geom.order_by_t,
                |t_ms| map.x_of_time(t_ms),
                |price| map.y_of_price(price),
                pos,
                self.last_ppp,
                // From the engine, not from the backend config: these arrows were baked with the
                // value the engine holds, and the hit area has to match what is on screen.
                self.chart.chart_graphics().trade_arrow_scale,
            )?;
            // A cluster's members index the pane's FILTERED mark list; `sources` is the only way
            // back to the panel's records.
            let mut trades = hit
                .stack
                .iter()
                .filter_map(|&cluster| geom.clusters.get(cluster))
                .flat_map(|cluster| cluster.members.iter())
                .filter_map(|&(member, _)| Some((*geom.sources.get(member)?, member)))
                .collect::<Vec<_>>();
            trades.sort_unstable();
            trades.dedup();
            // Keep the seed action of the nearest arrow across geometry rebuilds.
            let cluster = geom.clusters.get(hit.nearest)?;
            let &(mark, fill) = cluster.members.first()?;
            let anchor = HotAction {
                mark,
                buy: cluster.buy,
                fill,
            };
            let hot = if trades.len() == 1 && anchor.fill != NO_FILL {
                cluster.members.iter().map(|&(_, fill)| fill).collect()
            } else {
                Vec::new()
            };
            Some((anchor, trades, hot))
        })??;
        (!trades.is_empty()).then_some(TradeHover {
            pane,
            anchor,
            trades,
            hot,
        })
    }

    /// Apply a hit result and republish the grown arrow.
    ///
    /// Args:
    ///     hit: Resolved hover to publish, or `None` to clear it.
    ///     cx: Panel context used to read the session for the userdata rebuild.
    ///
    /// Returns:
    ///     Whether the GPUI tree must repaint. Unlike the news card, any change repaints because
    ///     this card needs no modifier and is on screen whenever there is a hit.
    fn apply_trade_hover(&mut self, hit: Option<TradeHover>, cx: &mut Context<Self>) -> bool {
        if self.trade_hover.hover == hit {
            return false;
        }
        self.trade_hover.hover = hit;
        let hovered = self
            .trade_hover
            .hover
            .as_ref()
            .map(|hover| (hover.pane, hover.anchor));
        // A patched hover rewrote the two arrows in place; only a rebuild needs the order sync.
        if self.chart.set_trade_hover(hovered)
            == crate::chartdx::trade_history_sync::TradeHoverChange::NeedsRebuild
        {
            // Userdata rebuilds only through `sync_orders_*`; trigger it so the arrow grows now
            // rather than waiting for the next order revision.
            //
            // The ENGINE's method, not the panel's wrapper: the wrapper ends by settling an order
            // drag preview and can `cx.notify()`. This runs from `revalidate_trade_hover` INSIDE
            // render, where a notify schedules another frame — on a live-scrolling chart, every
            // frame. `news.rs` calls the engine directly for exactly this reason.
            let b = self.backend.read(cx);
            self.chart.sync_orders_if_visible(&b.session, true);
        }
        true
    }

    /// The hover card, or `None` when no arrow is hovered.
    ///
    /// Anchored at the CURSOR and clamped inside the slot on BOTH axes. News clamps only x because
    /// its card sits on a fixed axis row; a price-anchored card can be pushed against any edge.
    ///
    /// Args:
    ///     sf: Device pixels per content pixel — the window's effective factor, UI zoom included.
    ///     palette: Active theme colours.
    ///     cx: Application context used for scaled design tokens and translated labels.
    ///
    /// Returns:
    ///     The positioned card, or `None` when no hovered trade can be displayed.
    pub(super) fn trade_hover_card(
        &self,
        sf: f32,
        palette: MoonPalette,
        window: &Window,
        cx: &App,
    ) -> Option<AnyElement> {
        let hover = self.trade_hover.hover.as_ref()?;
        let cursor = self.input.cursor?;
        let now_ms = now_unix_ms_i64();
        // The admitted set, not the records currently on screen: a caption that followed the
        // visible rows would appear and disappear between reads.
        let show_core = self
            .chart
            .trade_history_cores()
            .is_some_and(|cores| cores.admitted.len() > 1);
        // Copied out before the chart borrow: the name is the session's, and a missing session
        // falls back to the uid's digits rather than a blank.
        let session_names: Vec<(moon_core::session::CoreId, String)> = if show_core {
            self.backend
                .read(cx)
                .session
                .sessions()
                .iter()
                .map(|session| (session.id, session.name.clone()))
                .collect()
        } else {
            Vec::new()
        };
        let (marks, arena) = self
            .chart
            .with_trade_geometry(hover.pane, |geom| (geom.marks.clone(), geom.fills.clone()))?;
        let rows = self.chart.with_report_axis(|axis| {
            self.chart.with_trade_records(|records| {
                let mut shown = hover
                    .trades
                    .iter()
                    .filter_map(|&(index, mark)| Some((records.get(index)?, marks.get(mark)?)))
                    .collect::<Vec<_>>();
                // Chronological on the chart's true-UTC axis. Two admitted cores can sit on
                // different clock offsets, so raw `buy_date` order is not the order the axis
                // draws. The close stamp is the same tie-break as before, corrected the same way.
                shown.sort_by(|(left, _), (right, _)| {
                    axis.stamp_to_utc_ms(left.buy_stamp(), left.core_uid)
                        .cmp(&axis.stamp_to_utc_ms(right.buy_stamp(), right.core_uid))
                        .then(
                            axis.stamp_to_utc_ms(left.close_stamp(), left.core_uid)
                                .cmp(&axis.stamp_to_utc_ms(right.close_stamp(), right.core_uid)),
                        )
                });
                let single = shown.len() == 1;
                let hidden = shown.len().saturating_sub(CARD_MAX_ITEMS);
                // One source for the caption the row draws and the one the card is sized on.
                let core_of = |record: &ChartTradeRecord| {
                    show_core.then(|| {
                        session_names
                            .iter()
                            .find(|(id, _)| *id == record.core_uid)
                            .map(|(_, name)| name.clone())
                            .unwrap_or_else(|| record.core_uid.to_string())
                    })
                };
                // Every line the card draws that TRUNCATES, so the card can be sized to the
                // longest of them: the strategy name, and the core caption.
                let lines = shown
                    .iter()
                    .take(CARD_MAX_ITEMS)
                    .flat_map(|(record, _)| {
                        [
                            Some(strategy_label(record)),
                            core_of(record).map(SharedString::from),
                        ]
                    })
                    .flatten()
                    .collect::<Vec<_>>();
                let rows = shown
                    .into_iter()
                    .take(CARD_MAX_ITEMS)
                    .map(|(record, mark)| {
                        let core_name = core_of(record);
                        trade_row(
                            record,
                            axis,
                            now_ms,
                            palette,
                            core_name,
                            mark.fills.slice(&arena),
                            mark.fills.last_from_report,
                            mark.faded,
                            single.then_some(hover.hot.as_slice()),
                            cx,
                        )
                    })
                    .collect::<Vec<_>>();
                (rows, hidden, lines)
            })
        });
        let (rows, hidden, lines) = rows;
        if rows.is_empty() {
            return None;
        }

        Some(self.card_at_cursor(
            cursor,
            sf,
            card_fit_w(&lines, window, cx),
            card_surface(rows, hidden, palette, cx),
            cx,
        ))
    }
}

/// The strategy line's text: the name the core filed, or the word standing in for none.
///
/// One source for both the drawn line and [`card_fit_w`]'s measurement — a card sized on
/// one string and painted with another would cut the very name it made room for.
///
/// Args:
///     record: The trade whose strategy heads its block.
///
/// Returns:
///     Text as the line draws it.
fn strategy_label(record: &ChartTradeRecord) -> SharedString {
    record.strategy.clone().map_or_else(
        || SharedString::from(t!("chart.trade_history.hover.strategy_unknown").to_string()),
        SharedString::from,
    )
}

/// Width in logical pixels the card needs for its longest TRUNCATING line.
///
/// The card's width is fixed BEFORE its elements are built (`card_at_cursor` applies it as a
/// hard `w`), so GPUI cannot grow it around the text: a line that would be cut has to be
/// measured here, in the font and size it is drawn in, and the widest handed down.
///
/// Only the lines that TRUNCATE are measured — the strategy name, and the core name. Each is
/// measured ALONE, which is the width it actually gets: the strategy has its own line, and the
/// head row is `flex_wrap`, so a core name that does not fit beside the clocks drops to a line
/// of its own rather than being squeezed.
///
/// The clock pair is left out on purpose: `trade_row` wraps it rather than clipping it, because
/// a dated millisecond pair outgrows any sane card width and its end is the `.mmm` the reader
/// opened the card for. Sizing the card around it would undo that deliberate wrap.
///
/// Returns [`CARD_W`] when everything fits it, so a card over short text is unchanged. The
/// result is NOT capped: `card_at_cursor` already clamps to the plot's width less its insets,
/// which is the only bound that matters — a card wider than the chart helps nobody.
///
/// Args:
///     lines: Every truncating line the card will draw, as it will be drawn.
///     window: Window whose text system shapes the measurement.
///     cx: Application context for the caption size and UI scale.
///
/// Returns:
///     Logical width to pass to `card_at_cursor`, at least [`CARD_W`].
fn card_fit_w(lines: &[SharedString], window: &Window, cx: &App) -> f32 {
    let size = design::t_caption(cx);
    let font = font(design::ui_font());
    let widest = lines
        .iter()
        .map(|text| {
            let run = TextRun {
                len: text.len(),
                font: font.clone(),
                color: black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            f32::from(
                window
                    .text_system()
                    .shape_line(text.clone(), size, &[run], None)
                    .width(),
            )
        })
        .fold(0.0_f32, f32::max);
    if widest <= 0.0 {
        return CARD_W;
    }
    // `shape_line` answers in scaled pixels, while `card_at_cursor` scales what it is given:
    // divide the scale back out so it is not applied twice. `CARD_CHROME_W` is already logical.
    let scale = design::ui_value(cx, 1.0).max(0.01);
    CARD_W.max(widest / scale + CARD_CHROME_W)
}

/// Keep production card padding and border in the layout probe.
fn card_surface(
    rows: Vec<AnyElement>,
    hidden: usize,
    palette: MoonPalette,
    cx: &App,
) -> MoonSurface {
    MoonSurface::new()
        .variant(MoonSurfaceVariant::Card)
        .bg_color(palette.card)
        .bg_alpha(1.0)
        .border_color(palette.border_card)
        .child(
            v_flex()
                .w_full()
                .gap(design::ui_px(cx, 6.0))
                .p(design::ui_px(cx, 8.0))
                .children(rows)
                .when(hidden > 0, |this| this.child(more(hidden, palette, cx))),
        )
}

/// Use the same localized count for hidden trades and runs of hidden fills.
fn more(n: usize, p: MoonPalette, cx: &App) -> Div {
    div()
        .text_size(design::t_caption(cx))
        .text_color(rgb(p.text_muted))
        .child(t!("chart.trade_history.hover.more", n = n).to_string())
}

/// Format a UTC instant at its available precision in the chart's display zone.
fn clock(utc_ms: i64, millis: bool, now_ms: i64) -> String {
    if millis {
        crate::chartdx::axes::format_clock_dated_ms(utc_ms, now_ms)
    } else {
        crate::chartdx::axes::format_clock_dated(utc_ms as f64, true, now_ms as f64)
    }
}

/// Format one trade's realized result, with the currency it is actually settled in.
///
/// Returns `None` when neither a labelled amount nor a percentage can be rendered. That is an
/// ABSENCE and is rendered as such by the caller: a legacy replica without `profitbtc`, an invalid
/// amount, or an amount without a resolvable currency must never read as a trade that made exactly
/// nothing.
///
/// The ticker is carried on the record rather than derived from the coin, because it is not
/// derivable from the coin — a COIN-M row spells its coin like a USD-M one while settling in BTC.
/// A row whose currency could not be resolved shows the percentage alone, which needs no unit.
///
/// Args:
///     record: Durable trade record carrying optional settled result fields.
///
/// Returns:
///     One shaped line in the live card. During capture only the currency stays readable.
fn profit_text(record: &ChartTradeRecord) -> Option<(AnyElement, fmt::DeltaSign)> {
    let amount = if let Some(profit) = record.profit
        && let Some(quote) = record.quote
    {
        let (text, sign) = fmt::signed_amount(profit, quote.display_decimals());
        Some((text, quote.ticker(), sign))
    } else {
        None
    };
    let pct = record
        .profit_pct
        .and_then(|v| fmt::signed_pct(v, PCT_DECIMALS))
        .map(|(text, sign)| (format!("({text})"), sign));
    let Some((text, ticker, sign)) = amount else {
        return pct.map(|(text, sign)| (covered_sum(text), sign));
    };
    if crate::problem_report::covers::active() {
        // The ticker inherits the result colour in a live card. Neutralize it as well.
        let line = h_flex()
            .child(covered_sum(text))
            .child(format!(" {ticker} "))
            .children(pct.map(|(text, _)| covered_sum(text)));
        return Some((line.into_any_element(), fmt::DeltaSign::Zero));
    }
    let mut line = format!("{text} {ticker}");
    if let Some((pct, _)) = pct {
        line.push(' ');
        line.push_str(&pct);
    }
    Some((line.into_any_element(), sign))
}

/// One trade inside the card: side and times on the first line, prices, size and result below.
///
/// Args:
///     record: Durable trade record to render.
///     axis: This engine's current report axis, used to lift each end's typed stamp onto the
///         true-UTC axis the clock formatter expects.
///     now_ms: Current Unix time in milliseconds for dated clock formatting.
///     p: Active theme palette.
///     core_name: Session name of the record's core, when more than one core can contribute.
///         `None` leaves the row as it was for a single-core card.
///     exits: Completed pieces used to draw this trade.
///     last_from_report: Whether the last timestamp is inferred from the report.
///     faded: Whether the average lies outside the closing candle.
///     hot: Highlighted indices for single-trade cards only.
///     cx: Application context used for scaled design tokens and translations.
///
/// Returns:
///     One complete card-row element.
fn trade_row(
    record: &ChartTradeRecord,
    axis: &moon_core::db::ReportAxis,
    now_ms: i64,
    p: MoonPalette,
    core_name: Option<String>,
    exits: &[ExitFill],
    last_from_report: bool,
    faded: bool,
    hot: Option<&[u32]>,
    cx: &App,
) -> AnyElement {
    let side_color = if record.is_short { p.red } else { p.green };
    let side = if record.is_short {
        SIDE_SHORT
    } else {
        SIDE_LONG
    };
    // The chart's own axis formatter, so the card and the axis under it cannot disagree about when
    // a trade happened — and it adds the date when the trade is not from today. Per END, and
    // deliberately NOT through `stamp_pair_to_utc_ms`: this card states what the core reported for
    // each leg, so neither leg is reconciled against the other.
    let reported_clock = |stamp| {
        clock(
            axis.stamp_to_utc_ms(stamp, record.core_uid),
            matches!(stamp, ReportStamp::Millis(_)),
            now_ms,
        )
    };
    let split = exits.len() > 1;
    // WRAP rather than clip or truncate: a dated millisecond pair outgrows the card's fixed width
    // at the default font delta, and both of the alternatives lose the end of the string -- which is
    // exactly the `.mmm` the reader opened this card for. The card is `max_h`, not a fixed height,
    // so a second line costs nothing a deep stack does not already cost.
    let head = h_flex()
        .w_full()
        .flex_wrap()
        .items_center()
        .gap(design::ui_px(cx, 6.0))
        .child(
            div()
                .flex_none()
                .text_size(design::t_caption(cx))
                .text_color(rgb(side_color))
                .child(side.to_string()),
        )
        .child(
            div()
                .flex_none()
                .text_size(design::t_caption(cx))
                .text_color(rgb(p.text_muted))
                .font_family(design::mono())
                .child(format!(
                    "{} → {}",
                    reported_clock(record.buy_stamp()),
                    reported_clock(record.close_stamp())
                )),
        )
        .when_some(core_name, |this, name| {
            // Direct child of the head row: a flex wrapper around `.truncate()` collapses
            // the whole line to one ellipsis. The remaining width is the bound, and the
            // tooltip keeps the tail a narrow card would otherwise hide.
            this.child(
                div()
                    .id(SharedString::from(format!(
                        "chart-hover-core-{}-{}-{}",
                        record.core_uid, record.record_id, record.buy_date
                    )))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(design::t_caption(cx))
                    .text_color(rgb(p.text_muted))
                    .tooltip(crate::panels::common::text_tooltip_value(name.clone()))
                    .child(covered_name(Alias::Core(record.core_uid), name)),
            )
        });
    let prices = h_flex()
        .w_full()
        .when(split, |line| line.flex_wrap())
        .items_center()
        .gap(design::ui_px(cx, 6.0))
        .child(
            div()
                .flex_none()
                .text_size(design::t_body(cx))
                .text_color(rgb(p.text))
                .font_family(design::mono())
                .child(format!(
                    "{} → {}",
                    fmt::adaptive(record.buy_price),
                    fmt::adaptive(record.sell_price)
                )),
        )
        .when(split, |line| {
            line.child(
                div()
                    .flex_none()
                    .text_size(design::t_caption(cx))
                    .text_color(rgb(p.text_muted))
                    .child(t!("chart.trade_history.hover.avg").to_string()),
            )
        })
        .child(
            div()
                .flex_none()
                .text_size(design::t_caption(cx))
                .text_color(rgb(p.text_muted))
                .font_family(design::mono())
                .child(covered_sum(format!(
                    "{} {}",
                    t!("chart.trade_history.hover.qty"),
                    fmt::qty(record.quantity)
                ))),
        );
    // Profit and loss is the ONE place a profit/loss colour is legitimate here: the chart itself
    // has already spent colour on the side, so this is the only surface left that can carry it.
    let result = match profit_text(record) {
        Some((text, sign)) => div()
            .text_size(design::t_body(cx))
            .text_color(rgb(sign.pick(p.green, p.red, p.text_muted)))
            .font_family(design::mono())
            .child(text),
        None => div()
            .text_size(design::t_caption(cx))
            .text_color(rgb(p.text_muted))
            .child(format!(
                "{}: {}",
                t!("chart.trade_history.hover.pnl"),
                t!("chart.trade_history.hover.pnl_unknown")
            )),
    };
    // The strategy that made the trade, heading the block it belongs to. Its own line rather
    // than a chip beside the times: on a clustered mark each trade keeps its own block, so the
    // name reads as that block's title and the stack stays legible.
    //
    // A row the core filed without a strategy says so, rather than dropping the line — an absent
    // line would shift every figure up one row and make two stacked trades hard to tell apart.
    let strategy = div()
        .id(SharedString::from(format!(
            "chart-hover-strategy-{}-{}-{}",
            record.core_uid, record.record_id, record.buy_date
        )))
        .w_full()
        .min_w_0()
        .truncate()
        .text_size(design::t_caption(cx))
        .text_color(rgb(match record.strategy {
            Some(_) => p.text,
            None => p.text_muted,
        }))
        .when_some(record.strategy.clone(), |this, name| {
            this.tooltip(crate::panels::common::text_tooltip_value(name))
        })
        // Covered like the core name beside it: a problem-report screenshot must not carry the
        // strategy's name. The alias resolves through `strategy_wire_id`, which is `0` for a row
        // the core filed without one — the same "no strategy" the replica stores.
        .child(covered_name(
            Alias::Strategy(record.core_uid, record.strategy_wire_id()),
            strategy_label(record),
        ));
    let mut row = v_flex()
        .w_full()
        .gap(design::ui_px(cx, 2.0))
        .child(strategy)
        .child(head)
        .child(prices);
    if split {
        let closes = div()
            .flex_none()
            .text_size(design::t_caption(cx))
            .text_color(rgb(p.text_muted))
            .child(t!("chart.trade_history.hover.closes", n = exits.len()).to_string());
        if let Some(hot) = hot {
            row = row.child(result).child(closes).child(fill_list(
                record,
                exits,
                last_from_report,
                hot,
                now_ms,
                p,
                cx,
            ));
        } else {
            row = row.child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap(design::ui_px(cx, 6.0))
                    .child(result)
                    .child(closes),
            );
        }
    } else {
        row = row.child(result).when(faded, |row| {
            row.child(
                div()
                    .w_full()
                    .text_size(design::t_caption(cx))
                    .text_color(rgb(p.text_muted))
                    .child(t!("chart.trade_history.hover.avg_no_fill").to_string()),
            )
        });
    }
    row.into_any_element()
}

/// Keep endpoint and hovered rows prominent on long trades, as in the compact card.
const DETAIL_CAP: usize = 3;

/// Format visible pieces after allocating fees across the entire trade. Missing settlement
/// data gets the same unknown-result label as the header.
fn fill_list(
    record: &ChartTradeRecord,
    exits: &[ExitFill],
    last_from_report: bool,
    hot: &[u32],
    now_ms: i64,
    p: MoonPalette,
    cx: &App,
) -> Div {
    let profits = record.profit.zip(record.quote).map(|(profit, quote)| {
        let decimals = quote.display_decimals();
        (
            piece_pnl(
                record.buy_price,
                record.is_short,
                exits,
                profit,
                decimals as u32,
            ),
            decimals,
        )
    });
    let side = if record.is_short { p.red } else { p.green };
    let mut list = v_flex().w_full().gap(design::ui_px(cx, 1.0));
    for row in fills::visible_rows(exits.len(), hot, DETAIL_CAP) {
        match row {
            fills::Row::More(count) => list = list.child(more(count, p, cx)),
            fills::Row::Fill(index) => {
                let fill = exits[index];
                let (amount, tone) = if let Some((pieces, decimals)) = &profits {
                    let (text, sign) = fmt::signed_amount(pieces[index], *decimals);
                    (text, sign.pick(p.green, p.red, p.text_muted))
                } else {
                    (
                        t!("chart.trade_history.hover.pnl_unknown").to_string(),
                        p.text_muted,
                    )
                };
                let share = fill.qty / record.quantity * 100.0;
                let millis = !last_from_report
                    || index + 1 < exits.len()
                    || matches!(record.close_stamp(), ReportStamp::Millis(_));
                let qty = fmt::compact(fill.qty, 8);
                let values = [
                    clock(fill.t_ms, millis, now_ms).into_any_element(),
                    fmt::adaptive(fill.price).into_any_element(),
                    covered_span(Kind::Sum, format!("{qty} · {share:.0}%"), 0..qty.len()),
                    if profits.is_some() {
                        covered_sum(amount)
                    } else {
                        amount.into_any_element()
                    },
                ];
                let selected = hot.contains(&(index as u32));
                let mut line = h_flex()
                    .relative()
                    .w_full()
                    .flex_none()
                    .flex_wrap()
                    .justify_between()
                    .gap(design::ui_px(cx, 2.0))
                    .pl(design::ui_px(cx, 6.0))
                    .text_size(design::t_caption(cx))
                    .font_family(design::mono())
                    .when(selected, |line| {
                        line.font_weight(FontWeight::SEMIBOLD).child(
                            div()
                                .absolute()
                                .left_0()
                                .top_0()
                                .bottom_0()
                                .w(design::ui_px(cx, 3.0))
                                .bg(rgb(side)),
                        )
                    });
                // Keep numbers indivisible. A dated timestamp or a long amount can move
                // the following cell onto another line without hiding its trailing digits.
                for (column, value) in values.into_iter().enumerate() {
                    let color = if column == 3 { tone } else { p.text };
                    let cell = div()
                        .flex_none()
                        .whitespace_nowrap()
                        .text_color(rgb(color))
                        .child(value);
                    #[cfg(test)]
                    let cell = cell.debug_selector(|| format!("exit-{index}-{column}"));
                    line = line.child(cell);
                }
                #[cfg(test)]
                let line = line.debug_selector(|| format!("exit-{index}"));
                list = list.child(line);
            }
        }
    }
    list
}
