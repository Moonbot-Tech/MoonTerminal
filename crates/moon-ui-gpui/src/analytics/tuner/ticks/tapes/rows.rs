//! The rows of the tree: a coin with what its stretches come to together, a stretch with its bar, and
//! the quiet row that says how many are hidden. Every column says the same thing on both levels.

use crate::problem_report::covers;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_backtest::tuner::tapes::{TapeAnswer, TapeTrade};
use moon_core::db::tuner::ticks::tapes::Badge;
use moon_ui::{
    MoonButton, MoonButtonVariant, MoonCheckbox, MoonDisclosure, MoonPalette,
    MoonScrollbarVisibility, MoonVirtualList, h_flex, v_flex,
};
use rust_i18n::t;

use super::super::axis::TicksAxis;
use super::super::columns::{Align, DEAL_ROW_GAP, DEAL_ROW_PAD_X, DealCol};
use super::super::estimate::duration_text;
use super::super::{deal_cell, deal_row_h};
use super::card::{
    badge_el, badge_kind, badge_text, badge_width, clock, exchange_label, length_text, moment,
};
use super::state::{Listed, Made, Pair, TapesState};
use super::tree::{
    CoinKey, LookBack, Pick, Picked, Row, SORT_COIN, SORT_EXCHANGE, SORT_FIRED, SORT_FIVES,
    SORT_HELD, SORT_NOW, SORT_V1, Ticker,
};
use super::words;
use crate::analytics::AnalyticsView;
use crate::analytics::summary::{fmt_signed, sign_color};
use crate::design::{self, moon, moon_alpha};

/// A tape shorter than this gives a strategy too little to look at before its first entry: 6 to 27 %
/// of what is entered on such tapes is entered in their first minute, and most of it the core did not
/// enter (measured 2026-12-23).
const SHORT_MS: i64 = 10 * 60_000;

/// How many trades a cell's tooltip tells one by one.
const TOLD_TRADES: usize = 8;

/// How many trades are marked on a stretch's bar: past it the marks run into one another.
const BAR_TICKS: usize = 48;

/// The room between two badges, UI-scaled px.
const BADGE_GAP: f32 = 4.0;

/// Below this share of its stretches with whole candles a coin's figure is a warning.
const FIVES_LOW: usize = 75;

/// Width of the slot of the caret that opens a coin, font-scaled px. The headings leave the same.
pub(super) const CARET_W: f32 = 12.0;

/// How far the rows inside a coin stand in from it, UI-scaled px. Their first column is as much
/// narrower, so the figures stay under their headings.
const LEVEL_W: f32 = 16.0;

/// The least the column of badges is laid at, font-scaled px.
const FIRED_MIN_W: f32 = 60.0;

/// Width of the box beside it, UI-scaled px.
const BOX_W: f32 = 18.0;

const fn col(key: &'static str, label: &'static str, w: f32, min_w: f32, align: Align) -> DealCol {
    DealCol {
        key,
        label,
        w,
        min_w,
        align,
        fill: false,
    }
}

/// The columns, in their order. The badges take the free width.
const COLS: [DealCol; 7] = [
    col(
        SORT_COIN,
        "analytics.backtest.col.coin",
        98.0,
        76.0,
        Align::Left,
    ),
    col(
        SORT_EXCHANGE,
        "analytics.backtest.col.exchange",
        118.0,
        96.0,
        Align::Left,
    ),
    col(
        SORT_HELD,
        "analytics.backtest.col.held",
        106.0,
        84.0,
        Align::Right,
    ),
    col(
        SORT_FIVES,
        "analytics.backtest.col.fives",
        52.0,
        46.0,
        Align::Center,
    ),
    DealCol {
        fill: true,
        ..col(
            SORT_FIRED,
            "analytics.backtest.col.fired",
            110.0,
            FIRED_MIN_W,
            Align::Left,
        )
    },
    col(
        SORT_NOW,
        "analytics.backtest.col.now",
        78.0,
        76.0,
        Align::Right,
    ),
    col(
        SORT_V1,
        "analytics.backtest.col.v1",
        78.0,
        76.0,
        Align::Right,
    ),
];

/// The coin where no badges stand beside it: it takes the free width in their place.
const COIN_ALONE: DealCol = DealCol {
    fill: true,
    ..col(
        SORT_COIN,
        "analytics.backtest.col.coin",
        98.0,
        98.0,
        Align::Left,
    )
};

/// What a list gives up when it has no room, in this order: the exchange with the bars, how much is
/// held, the candles, what fired, and V1, whose sum the figures' card tells. What was made stays.
const GIVEN_UP: [&str; 5] = [SORT_EXCHANGE, SORT_HELD, SORT_FIVES, SORT_FIRED, SORT_V1];

/// How many of them the list beside the large chart has given up: it keeps the two results.
const BARE: usize = 4;

/// The same for a list that tells of the tapes alone, whose first two are gone from the start. How much
/// is held stays.
const GIVEN_UP_TAPES: [&str; 5] = [SORT_NOW, SORT_V1, SORT_EXCHANGE, SORT_FIRED, SORT_FIVES];

/// What a list is there to tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tells {
    All,
    /// The two results: beside the large chart.
    Results,
    /// What the tapes are: under the unfolded sets, where no strategy is on the page.
    Tapes,
}

impl Tells {
    /// What it gives up, in this order, and how many of them it never has.
    fn given_up(self) -> (&'static [&'static str], usize) {
        match self {
            Self::All => (&GIVEN_UP, 0),
            Self::Results => (&GIVEN_UP, BARE),
            Self::Tapes => (&GIVEN_UP_TAPES, 2),
        }
    }
}

/// The width of a row without the column that takes the free width: the other columns with the gaps,
/// the caret and the box.
fn taken<'a>(cols: impl Iterator<Item = &'a DealCol>, cx: &App) -> f32 {
    let (scale, gap) = (design::font_scale(cx), design::ui_value(cx, DEAL_ROW_GAP));
    let head = design::font_w(cx, CARET_W) + design::ui_value(cx, BOX_W + 2.0 * DEAL_ROW_PAD_X);
    let widths = cols.map(|col| gap + if col.fill { 0.0 } else { col.w * scale });
    head + gap + widths.sum::<f32>()
}

/// The columns that are left when these are gone.
fn kept(gone: &'static [&'static str]) -> impl Iterator<Item = &'static DealCol> {
    let alone = gone.contains(&SORT_FIRED);
    (COLS.iter())
        .filter(move |col| !gone.contains(&col.key))
        .map(move |col| match col.key {
            SORT_COIN if alone => &COIN_ALONE,
            _ => col,
        })
}

/// The least width those columns stand in.
fn needs(gone: &'static [&'static str], cx: &App) -> f32 {
    let free: f32 = (kept(gone).filter(|col| col.fill))
        .map(|col| col.min_w * design::font_scale(cx))
        .sum();
    taken(kept(gone), cx) + free
}

/// The least width of a list with the coin and the two results.
pub(super) fn bare_width(cx: &App) -> Pixels {
    px(needs(&GIVEN_UP[..BARE], cx).ceil())
}

/// The columns a list this wide has room for.
///
/// Args:
///     tells: What it leaves out however wide it is.
pub(super) fn cols(
    width: Pixels,
    tells: Tells,
    cx: &App,
) -> impl Iterator<Item = &'static DealCol> + use<> {
    let (up, from) = tells.given_up();
    let given = (from..up.len()).find(|&given| needs(&up[..given], cx) <= f32::from(width));
    kept(&up[..given.unwrap_or(up.len())])
}

/// How wide the column of badges comes out in a row this wide.
fn fired_width(width: Pixels, tells: Tells, cx: &App) -> f32 {
    let least = design::font_scale(cx) * FIRED_MIN_W;
    (f32::from(width) - taken(cols(width, tells, cx), cx)).max(least)
}

/// How many badges stand whole in the column; the rest are told as a number, which needs room too.
/// The first one always stands: a column of nothing but a number would say nothing.
///
/// Args:
///     widths: The badges' widths, in their order.
///     rest: The width of the number.
fn whole_badges(widths: &[f32], rest: f32, gap: f32, room: f32) -> usize {
    let up_to = |n: usize| widths[..n].iter().map(|w| w + gap).sum::<f32>();
    let fits = |&n: &usize| {
        let tail = if n < widths.len() { rest } else { -gap };
        n == 1 || up_to(n) + tail <= room
    };
    (1..=widths.len()).rev().find(fits).unwrap_or(0)
}

/// A share of the period: two digits that say something, however small it is.
fn share_text(covered_ms: i64, period: (i64, i64)) -> String {
    let whole = (period.1 - period.0).max(1);
    let share = covered_ms as f64 * 100.0 / whole as f64;
    if share >= 10.0 {
        format!("{share:.0}%")
    } else if share >= 0.1 || covered_ms == 0 {
        format!("{share:.1}%")
    } else {
        format!("{share:.2}%")
    }
}

pub(super) fn time_text(ms: i64) -> String {
    duration_text(std::time::Duration::from_millis(ms.max(0) as u64))
}

/// One trade of a run, in a line.
fn trade_line(trade: &TapeTrade, percent: bool) -> String {
    let side = crate::panels::common::side_word(trade.is_short);
    let value = fmt_signed(if percent { trade.percent } else { trade.money });
    let entry = clock(trade.entry.t_ms);
    if trade.is_open() {
        let open = t!("analytics.backtest.row.open_line", value = value);
        format!("{side} {entry} → … {open}")
    } else {
        format!("{side} {entry} → {} {value}", clock(trade.exit.t_ms))
    }
}

/// What a figure says where there is no closed trade to count.
fn nothing_text(made: &Made, p: MoonPalette) -> (String, u32) {
    let key = if made.open > 0 {
        "analytics.backtest.row.open"
    } else if made.idle > 0 {
        "analytics.backtest.row.idle"
    } else if !made.refused.is_empty() {
        return (t!("analytics.backtest.row.refused").to_string(), p.amber);
    } else {
        "analytics.backtest.row.unlisted"
    };
    (t!(key).to_string(), p.text_muted)
}

/// Everything known of a stretch's figure, for its tooltip.
///
/// Args:
///     known: The remarks true of every tape, which are told with the figures.
fn stretch_tip(
    made: &Made,
    pairs: &[Pair],
    side: usize,
    percent: bool,
    known: &[moon_backtest::tuner::Remark],
) -> Vec<String> {
    let mut lines = Vec::new();
    let answers = || {
        let cells = pairs.iter().filter_map(|pair| pair[side].as_ref());
        cells.filter_map(|cell| cell.answer.as_ref().as_ref().ok())
    };
    let trades: Vec<&TapeTrade> = answers().flat_map(|answer| &answer.trades).collect();
    for trade in trades.iter().take(TOLD_TRADES) {
        lines.push(trade_line(trade, percent));
    }
    let more = trades.len().saturating_sub(TOLD_TRADES);
    if more > 0 {
        lines.push(t!("analytics.backtest.row.more", n = more).to_string());
    }
    if made.unlisted > 0 {
        lines.push(t!("analytics.backtest.row.unlisted_tip").to_string());
    }
    if made.idle > 0 {
        lines.push(t!("analytics.backtest.row.idle_tip").to_string());
    }
    lines.extend(made.refused.iter().map(words::refusal));
    let own = answers().flat_map(|answer: &TapeAnswer| &answer.remarks);
    lines.extend(words::remarks(own.filter(|remark| !known.contains(remark))));
    lines
}

/// Whether a run has a remark of its own: the quiet mark beside its figure.
fn remarked(pairs: &[Pair], side: usize, known: &[moon_backtest::tuner::Remark]) -> bool {
    let cells = pairs.iter().filter_map(|pair| pair[side].as_ref());
    let own = cells
        .filter_map(|cell| cell.answer.as_ref().as_ref().ok())
        .flat_map(|answer| &answer.remarks)
        .filter(|remark| !known.contains(remark));
    !words::remarks(own).is_empty()
}

/// What became of a coin's stretches in one column, each told once however many strategies played
/// on it: what entered, what did not, what the lists keep off, and what could not be run.
fn coin_tip(tapes: &TapesState, listed: &Listed, ticker: &Ticker, side: usize) -> Vec<String> {
    let (mut entered, mut idle, mut unlisted, mut refused) = (0, 0, 0, 0);
    let mut why = None;
    for &at in &ticker.counted {
        let Some((made, _)) = tapes.made(&listed.keys[at], side) else {
            continue;
        };
        if made.entered() {
            entered += 1;
        } else if made.idle > 0 {
            idle += 1;
        } else if let Some(cause) = made.refused.first() {
            refused += 1;
            why.get_or_insert_with(|| words::refusal(cause));
        } else {
            unlisted += 1;
        }
    }
    let line = |key: &str, n: usize| (n > 0).then(|| t!(key, n = n).to_string());
    let open = (ticker.made[side].as_ref()).filter(|made| made.open > 0);
    let open = open.map(|made| {
        let value = fmt_signed(made.open_sum);
        t!("analytics.backtest.coin.open", n = made.open, value = value).to_string()
    });
    let refused = line("analytics.backtest.coin.refused", refused);
    [
        line("analytics.backtest.coin.entered", entered),
        open,
        line("analytics.backtest.coin.idle", idle),
        line("analytics.backtest.coin.unlisted", unlisted),
        refused.map(|text| format!("{text} {}", why.unwrap_or_default())),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// What one figure cell is made of.
struct Figure {
    made: Made,
    fresh: bool,
    /// A quiet mark beside it: the run went without something.
    marked: bool,
    tip: Vec<String>,
}

/// One figure of a row: how many trades closed and what they made; a dash while nobody asked.
fn figure_cell(figure: Option<Figure>, id: String, cell: Div, p: MoonPalette) -> AnyElement {
    let Some(Figure {
        made,
        fresh,
        marked,
        mut tip,
    }) = figure
    else {
        return cell
            .text_color(moon(p.text_muted))
            .child("—")
            .into_any_element();
    };
    if !fresh {
        tip.insert(0, t!("analytics.backtest.row.stale").to_string());
    }
    let mark = if marked { "*" } else { "" };
    let said = if made.closed > 0 {
        h_flex()
            .w_full()
            .justify_end()
            .gap_1()
            .font_family(design::mono())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_right()
                    .text_color(moon(p.text_muted))
                    .child(made.closed.to_string()),
            )
            .child(
                div()
                    .flex_none()
                    .min_w(relative(0.62))
                    .text_right()
                    .text_color(moon(sign_color(p, made.sum)))
                    .child(crate::analytics::covered_pnl(format!(
                        "{}{mark}",
                        fmt_signed(made.sum)
                    ))),
            )
            .into_any_element()
    } else {
        let (text, color) = nothing_text(&made, p);
        div()
            .truncate()
            .text_color(moon(color))
            .child(format!("{text}{mark}"))
            .into_any_element()
    };
    cell.id(SharedString::from(id))
        .when(!fresh, |el| el.opacity(0.4))
        .when(!tip.is_empty(), |el| {
            el.tooltip(crate::panels::common::text_tooltip(tip.join("\n")))
        })
        .child(said)
        .into_any_element()
}

/// Where the trades of a stretch are and which way each went: what the strategies as they stand made
/// once they are counted, before that the real ones.
fn bar_ticks(tapes: &TapesState, listed: &Listed, at: usize) -> Vec<(i64, f64)> {
    let pairs = tapes.pairs(&listed.keys[at]).unwrap_or_default();
    let now: Vec<_> = pairs.iter().filter_map(|pair| pair[0].as_ref()).collect();
    if now.is_empty() {
        let deals = listed.list.deals_on(&listed.list.tapes[at]);
        return deals
            .take(BAR_TICKS)
            .map(|deal| (deal.buy_ms, deal.fact_pnl))
            .collect();
    }
    let answers = now
        .iter()
        .filter_map(|cell| cell.answer.as_ref().as_ref().ok());
    let trades = answers.flat_map(|answer| &answer.trades);
    trades
        .take(BAR_TICKS)
        .map(|trade| (trade.entry.t_ms, trade.money))
        .collect()
}

/// A stretch as a bar: its tape from end to end, the part a collection holds of it bright, and a
/// tick where each trade was.
fn bar_el(tapes: &TapesState, listed: &Listed, at: usize, p: MoonPalette, cx: &App) -> AnyElement {
    let (tape, key) = (&listed.list.tapes[at], &listed.keys[at]);
    let whole = (tape.len_ms().max(1)) as f32;
    let place = |ms: i64| ((ms - tape.from_ms) as f32 / whole).clamp(0.0, 1.0);
    let part = key.from_ms > tape.from_ms || key.to_ms < tape.to_ms;
    let height = design::ui_px(cx, 6.0);
    let ticks = bar_ticks(tapes, listed, at);
    div()
        .relative()
        .w_full()
        .h(height * 2.0)
        .child(
            div()
                .absolute()
                .top(height * 0.5)
                .w_full()
                .h(height)
                .rounded_sm()
                .bg(moon_alpha(p.text_muted, if part { 0.2 } else { 0.4 })),
        )
        .when(part, |el| {
            el.child(
                div()
                    .absolute()
                    .top(height * 0.5)
                    .left(relative(place(key.from_ms)))
                    .w(relative(place(key.to_ms + 1) - place(key.from_ms)))
                    .min_w(px(2.0))
                    .h(height)
                    .bg(moon_alpha(p.amber, 0.6)),
            )
        })
        .children(ticks.into_iter().map(|(ms, value)| {
            div()
                .absolute()
                .left(relative(place(ms)))
                .w(px(2.0))
                .h_full()
                .bg(moon(sign_color(p, value)))
        }))
        .into_any_element()
}

/// Whether the candles before a stretch are held, and which are not.
///
/// Args:
///     reading: Whether they are being looked at.
fn fives_cell(
    held: Option<LookBack>,
    reading: bool,
    id: String,
    cell: Div,
    p: MoonPalette,
) -> AnyElement {
    let (text, color, tip) = match held {
        None if reading => ("…", p.text_muted, "analytics.backtest.fives.unknown"),
        None => ("?", p.text_muted, "analytics.backtest.fives.missed"),
        Some(held) if held.is_whole() => ("✓", p.text_soft, "analytics.backtest.fives.whole"),
        Some(LookBack {
            coin: false,
            btc: false,
        }) => ("—", p.text_muted, "analytics.backtest.fives.no_both"),
        Some(LookBack { coin: false, .. }) => {
            ("—", p.text_muted, "analytics.backtest.fives.no_coin")
        }
        Some(_) => ("—", p.text_muted, "analytics.backtest.fives.no_btc"),
    };
    cell.id(SharedString::from(id))
        .text_color(moon(color))
        .tooltip(crate::panels::common::text_tooltip(t!(tip).to_string()))
        .child(text)
        .into_any_element()
}

/// In place of what [`fives_cell`] tells: the coin came to its exchange less than 25 hours before.
fn new_cell(listed_ms: i64, id: String, cell: Div, p: MoonPalette) -> AnyElement {
    let tip = t!("backtest_listed.tip", at = moment(listed_ms)).to_string();
    cell.id(SharedString::from(id))
        .text_color(moon(p.text_soft))
        .tooltip(crate::panels::common::text_tooltip(tip))
        .child(t!("backtest_listed.new").to_string())
        .into_any_element()
}

/// Where in the tree a row stands.
#[derive(Clone, Copy, PartialEq)]
enum Level {
    /// A folded coin.
    Coin,
    /// An open one.
    Open,
    /// A row inside it.
    Inside,
}

/// What a row lies on; `None` is the card itself.
fn ground(level: Level, p: MoonPalette, cx: &App) -> Option<Hsla> {
    let facet = design::is_facet(cx);
    let coin = moon(if facet { p.panel } else { p.panel_high });
    match level {
        Level::Coin => (!facet).then_some(coin),
        Level::Open => Some(coin.blend(moon_alpha(p.text, 0.09))),
        Level::Inside => Some(moon(p.gutter)),
    }
}

/// The caret's slot in the rows inside a coin: the line that holds them to it, unbroken from row to
/// row.
fn guide(p: MoonPalette, cx: &App) -> Div {
    div()
        .flex_none()
        .relative()
        .h_full()
        .w(design::font_w_px(cx, CARET_W))
        .child(
            div()
                .absolute()
                .top(px(-1.0))
                .bottom_0()
                .left(design::ui_px(cx, design::DISCLOSURE_GLYPH / 2.0))
                .w(px(1.0))
                .bg(moon_alpha(p.text_muted, 0.6)),
        )
}

/// What every row of one paint shares.
#[derive(Clone)]
struct Paint {
    width: Pixels,
    /// What the row leaves out ([`cols`]).
    tells: Tells,
    /// What of it the badges have ([`fired_width`]).
    fired: f32,
    row_h: f32,
    /// The settings on screen of each strategy ([`TapesState::sigs`]).
    sigs: Rc<Vec<[u64; 2]>>,
    /// Whether V1 has anything in it.
    v1: bool,
    weak: WeakEntity<AnalyticsView>,
    p: MoonPalette,
}

impl AnalyticsView {
    /// What the list on screen is there to tell.
    pub(super) fn tapes_tell(&self) -> Tells {
        if self.is_managing() {
            Tells::Tapes
        } else if self.has_big_chart() {
            Tells::Results
        } else {
            Tells::All
        }
    }

    /// The rows, or what stands in for them.
    pub(super) fn tapes_rows(
        &self,
        width: Pixels,
        p: MoonPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = &self.ticks[TicksAxis::Backtest];
        let tapes = &state.tapes;
        let muted = |key: &str, cx: &Context<Self>| {
            crate::load_state::muted(t!(key).to_string(), 10.0, p, cx)
        };
        let empty = match tapes.listed.view(|listed| listed.keys.is_empty()) {
            Err(crate::load_state::Note::Empty) => true,
            Err(note) => return crate::analytics::note_el("an-tapes-note", note, 10.0, p, cx),
            Ok(_) => false,
        };
        let shown = tapes.shown();
        if shown.order.is_empty() {
            if let Some(beyond) = self.empty_set(p, cx) {
                return beyond;
            }
            if empty {
                return muted("analytics.backtest.empty", cx);
            }
            if tapes.filter().whole && tapes.fives_reading {
                return muted("analytics.backtest.fives.reading", cx);
            }
            return self.empty_filter(p, cx);
        }
        if shown.rows.is_empty() {
            return muted("analytics.backtest.empty_idle", cx);
        }
        let changes = state.variant_changes();
        let paint = Paint {
            width,
            tells: self.tapes_tell(),
            fired: fired_width(width, self.tapes_tell(), cx),
            row_h: deal_row_h(cx),
            sigs: Rc::new(tapes.sigs(&changes)),
            v1: !changes.is_empty(),
            weak: cx.entity().downgrade(),
            p,
        };
        let row_h = paint.row_h;
        MoonVirtualList::new(
            "an-tapes-rows",
            shown.rows.len(),
            row_h,
            move |ix, _, app| {
                let row = paint.weak.upgrade().and_then(|view| {
                    let view = view.read(app);
                    let tapes = &view.ticks[TicksAxis::Backtest].tapes;
                    let (shown, listed) = (tapes.shown(), tapes.data()?);
                    Some(match *shown.rows.get(ix)? {
                        Row::Coin(place) => {
                            view.coin_row(shown.tickers.get(place)?, listed, &paint, app)
                        }
                        Row::Stretch(_, at) => view.stretch_row(at, listed, &paint, app),
                        Row::Rest(place) => rest_row(shown.tickers.get(place)?, &paint, app),
                    })
                });
                row.unwrap_or_else(|| div().into_any_element())
            },
        )
        .track_scroll(&tapes.tree.scroll)
        .surface(false)
        .border(false)
        .radius(0.0)
        .scrollbar_visibility(MoonScrollbarVisibility::Hover)
        .into_any_element()
    }

    /// No stretch passes the filters, or there is none on the exchanges the list is of.
    fn empty_filter(&self, p: MoonPalette, cx: &mut Context<Self>) -> AnyElement {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let Some(reset) = tapes.reset_filter() else {
            let own = tapes.own();
            let names: Vec<String> = own
                .iter()
                .map(|exchange| super::card::exchange_label(exchange))
                .collect();
            let key = match tapes.plays.len() {
                0 => "backtest_venues.empty_cores",
                1 => "analytics.backtest.empty_home",
                _ => "analytics.backtest.empty_homes",
            };
            let text = t!(key, names = names.join(", ")).to_string();
            return covers::covered_if(
                covers::active() && own.iter().any(|key| super::card::private_exchange(key)),
                crate::load_state::muted(text, 10.0, p, cx),
            );
        };
        let text = t!("analytics.backtest.empty_filter").to_string();
        v_flex()
            .child(crate::load_state::muted(text, 10.0, p, cx))
            .child(
                h_flex().px(design::ui_px(cx, 10.0)).child(
                    MoonButton::new("an-tapes-filter-reset")
                        .variant(MoonButtonVariant::Soft)
                        .mono(false)
                        .label(t!("analytics.backtest.filter_reset").to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let state = &mut this.ticks[TicksAxis::Backtest];
                            let sets = &mut state.tapes.sets;
                            if sets.chosen == super::sets::Chosen::Whole {
                                sets.chosen = super::sets::Chosen::All;
                            }
                            state.tapes.set_filter(|filter| *filter = reset.clone());
                            // The box is made anew from the filter.
                            state.inputs.remove(super::card::COIN_INPUT);
                            this.persist_axis_settings(TicksAxis::Backtest, cx);
                            cx.notify();
                        }))
                        .render(),
                ),
            )
            .into_any_element()
    }

    /// A row around its cells: the caret of a coin or the line its stretches hang on, and the box.
    ///
    /// Args:
    ///     boxed: Whether the box is checked, half-checked, and can be.
    ///     open: Whether the coin is open, on a coin's row.
    fn row_shell(
        &self,
        picked: Picked,
        boxed: (bool, bool, bool),
        paint: &Paint,
        open: Option<(bool, CoinKey)>,
        cells: Vec<AnyElement>,
        cx: &App,
    ) -> AnyElement {
        let (checked, partly, can) = boxed;
        let p = paint.p;
        let selection = &self.ticks[TicksAxis::Backtest].tapes.tree.selection;
        let (picked_on, last) = (
            selection.rows.contains(&picked),
            selection.last.as_ref() == Some(&picked),
        );
        let level = match open {
            Some((true, _)) => Level::Open,
            Some((false, _)) => Level::Coin,
            None => Level::Inside,
        };
        let ground = ground(level, p, cx);
        // A highlight and the pointer lie over the ground: the row stays in its level under them.
        let over = move |ink: Hsla| ground.map_or(ink, |ground| ground.blend(ink));
        let id = row_id(&picked);
        let toggle = {
            let (weak, picked) = (paint.weak.clone(), picked.clone());
            move |on: &bool, _: &mut Window, app: &mut App| {
                let on = *on;
                let _ = weak.update(app, |this, cx| this.check_row(&picked, on, cx));
            }
        };
        let menu = {
            let (weak, picked) = (paint.weak.clone(), picked.clone());
            move |ev: &MouseDownEvent, window: &mut Window, app: &mut App| {
                let _ = weak.update(app, |this, cx| {
                    this.row_menu(&picked, ev.position, window, cx);
                });
            }
        };
        let click = {
            let weak = paint.weak.clone();
            move |ev: &ClickEvent, window: &mut Window, app: &mut App| {
                let modifiers = ev.modifiers();
                let how = if modifiers.shift {
                    Pick::Range
                } else if modifiers.secondary() {
                    Pick::Toggle
                } else {
                    Pick::One
                };
                let twice = ev.click_count() == 2;
                let _ = weak.update(app, |this, cx| {
                    let focus = this.tapes_focus(cx);
                    window.focus(&focus, cx);
                    this.pick_row(picked.clone(), how, window, cx);
                    if let (true, Picked::Coin(coin)) = (twice, &picked) {
                        this.toggle_coin(coin, cx);
                    }
                });
            }
        };
        h_flex()
            .id(SharedString::from(id.clone()))
            .w_full()
            .h(px(paint.row_h))
            .px(design::ui_px(cx, DEAL_ROW_PAD_X))
            .gap(design::ui_px(cx, DEAL_ROW_GAP))
            .items_center()
            .font_family(design::ui_font())
            .when_some(ground, |el, ground| el.bg(ground))
            .when(picked_on, |el| {
                el.bg(over(moon_alpha(p.amber, if last { 0.16 } else { 0.08 })))
            })
            .border_t_1()
            .border_color(moon_alpha(p.border, 0.5))
            .when(!picked_on, |el| {
                el.hover(move |style| style.bg(over(moon_alpha(p.text, 0.06))))
            })
            .on_click(click)
            .on_mouse_down(MouseButton::Right, menu)
            .child(match open {
                Some((open, coin)) => {
                    let weak = paint.weak.clone();
                    let glyph = MoonDisclosure::glyph(open).size(design::DISCLOSURE_GLYPH);
                    h_flex()
                        .flex_none()
                        .h_full()
                        .items_center()
                        .w(design::font_w_px(cx, CARET_W))
                        .id(SharedString::from(format!("{id}-caret")))
                        .cursor_pointer()
                        .child(if open { glyph.color(p.text) } else { glyph })
                        // The caret opens the coin and highlights nothing.
                        .on_click(move |_, _, app| {
                            app.stop_propagation();
                            let _ = weak.update(app, |this, cx| this.toggle_coin(&coin, cx));
                        })
                        .into_any_element()
                }
                None => guide(p, cx).into_any_element(),
            })
            .child(
                // A box says what is played, and highlights nothing either.
                div()
                    .id(SharedString::from(format!("{id}-boxed")))
                    .flex_none()
                    .when(level == Level::Inside, |el| {
                        el.ml(design::ui_px(cx, LEVEL_W))
                    })
                    .on_click(|_, _, app| app.stop_propagation())
                    .child(
                        MoonCheckbox::new(SharedString::from(format!("{id}-box")))
                            .checked(checked)
                            .indeterminate(partly)
                            .disabled(!can)
                            .on_change(toggle),
                    ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .items_center()
                    .gap(design::ui_px(cx, DEAL_ROW_GAP))
                    .when(!checked && !partly, |el| el.opacity(0.5))
                    .children(cells),
            )
            .into_any_element()
    }

    /// One coin.
    fn coin_row(&self, ticker: &Ticker, listed: &Listed, paint: &Paint, cx: &App) -> AnyElement {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let (p, scale) = (paint.p, design::font_scale(cx));
        let picked = Picked::Coin(ticker.key.clone());
        let id = row_id(&picked);
        let n = ticker.at.len();
        let cells =
            cols(paint.width, paint.tells, cx).map(|col| {
                let cell = deal_cell(col, scale);
                match col.key {
                    SORT_COIN => cell
                        .id(SharedString::from(format!("{id}-coin")))
                        .font_weight(FontWeight::SEMIBOLD)
                        .tooltip(crate::panels::common::text_tooltip(format!(
                            "{} · {}",
                            ticker.key.1,
                            exchange_label(&ticker.key.0)
                        )))
                        .child(ticker.coin.to_string())
                        .into_any_element(),
                    SORT_EXCHANGE => {
                        let venue = covers::covered_if(
                            super::card::private_exchange(&ticker.key.0),
                            exchange_label(&ticker.key.0),
                        );
                        cell.text_color(moon(p.text_muted))
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap_1()
                                    .child(div().flex_1().min_w_0().truncate().child(venue))
                                    .child(div().flex_none().child(
                                        t!("analytics.backtest.coin.tapes", n = n).to_string(),
                                    )),
                            )
                            .into_any_element()
                    }
                    SORT_HELD => {
                        let share = share_text(ticker.covered_ms, listed.period);
                        let time = time_text(ticker.covered_ms);
                        let tip = t!(
                            "analytics.backtest.coin.held_tip",
                            n = n,
                            time = time,
                            share = share
                        );
                        cell.id(SharedString::from(format!("{id}-held")))
                            .tooltip(crate::panels::common::text_tooltip(tip.to_string()))
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_end()
                                    .gap_1()
                                    .child(share)
                                    .child(div().text_color(moon(p.text_muted)).child(time)),
                            )
                            .into_any_element()
                    }
                    SORT_FIVES if ticker.held == 0 => cell.into_any_element(),
                    SORT_FIVES => {
                        let (whole, known) = ticker.fives;
                        let Some(share) = (whole * 100).checked_div(known) else {
                            let id = format!("{id}-fives");
                            return match ticker.fresh {
                                Some((_, listed_ms)) => new_cell(listed_ms, id, cell, p),
                                None => fives_cell(None, tapes.fives_reading, id, cell, p),
                            };
                        };
                        let low = share < FIVES_LOW;
                        let mut tip = t!("analytics.backtest.coin.fives_tip", n = whole, m = known)
                            .to_string();
                        if let Some((n, listed_ms)) = ticker.fresh {
                            let at = moment(listed_ms);
                            tip = format!("{tip}\n{}", t!("backtest_listed.some", n = n, at = at));
                        }
                        cell.id(SharedString::from(format!("{id}-fives")))
                            .text_color(moon(if low { p.amber } else { p.text_soft }))
                            .tooltip(crate::panels::common::text_tooltip(tip))
                            .child(format!("{share}%"))
                            .into_any_element()
                    }
                    SORT_FIRED => self.fired_cell(
                        &ticker.badges,
                        ticker.trades,
                        paint.fired,
                        format!("{id}-fired"),
                        cell,
                        cx,
                    ),
                    side => {
                        let side = usize::from(side == SORT_V1);
                        // An untouched V1 has no figure, whatever was counted for it before.
                        let made = (side == 0 || paint.v1).then(|| ticker.made[side].clone());
                        let figure = made.flatten().map(|made| Figure {
                            fresh: ticker.counted.iter().all(|&at| {
                                (tapes.pairs(&listed.keys[at]))
                                    .is_none_or(|pairs| tapes.is_fresh(pairs, side, &paint.sigs))
                            }),
                            marked: false,
                            tip: coin_tip(tapes, listed, ticker, side),
                            made,
                        });
                        figure_cell(figure, format!("{id}-{side}"), cell, p)
                    }
                }
            });
        let cells = cells.collect();
        let boxed = (
            ticker.held > 0 && ticker.checked == ticker.held,
            ticker.checked > 0 && ticker.checked < ticker.held,
            ticker.held > 0,
        );
        let open = (tapes.tree.is_open(&ticker.key), ticker.key.clone());
        self.row_shell(picked, boxed, paint, Some(open), cells, cx)
    }

    /// One stretch.
    fn stretch_row(&self, at: usize, listed: &Listed, paint: &Paint, cx: &App) -> AnyElement {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let (p, scale) = (paint.p, design::font_scale(cx));
        let (tape, key) = (&listed.list.tapes[at], &listed.keys[at]);
        let picked = Picked::Stretch(key.clone());
        let id = row_id(&picked);
        let gone = listed.is_gone(at);
        let known = tapes
            .counted
            .as_ref()
            .map_or(&[][..], |counted| &counted.remarks);
        let level = design::ui_px(cx, LEVEL_W);
        let cells = cols(paint.width, paint.tells, cx).map(|col| {
            let cell = deal_cell(col, scale);
            match col.key {
                SORT_COIN => cell
                    .w(px(col.w * scale) - level)
                    .min_w(px(col.min_w * scale) - level)
                    .font_family(design::mono())
                    .text_color(moon(p.text_soft))
                    .child(moment(key.from_ms))
                    .into_any_element(),
                SORT_EXCHANGE => cell
                    .child(bar_el(tapes, listed, at, p, cx))
                    .into_any_element(),
                SORT_HELD => {
                    let (part, whole) = (key.to_ms + 1 - key.from_ms, tape.len_ms());
                    let short = whole < SHORT_MS;
                    let text = if part < whole {
                        t!(
                            "analytics.backtest.row.part",
                            part = length_text(part),
                            whole = length_text(whole)
                        )
                        .to_string()
                    } else {
                        length_text(whole)
                    };
                    let mark = if short { "*" } else { "" };
                    cell.id(SharedString::from(format!("{id}-held")))
                        .text_color(moon(p.text_muted))
                        .when(short, |el| {
                            el.tooltip(crate::panels::common::text_tooltip(
                                t!("analytics.backtest.row.short").to_string(),
                            ))
                        })
                        .child(format!("{text}{mark}"))
                        .into_any_element()
                }
                SORT_FIVES if gone => cell.into_any_element(),
                SORT_FIVES => {
                    let id = format!("{id}-fives");
                    match tapes.new_since(listed, at) {
                        Some(listed_ms) => new_cell(listed_ms, id, cell, p),
                        None => {
                            let held = tapes.look_back(listed, at);
                            fives_cell(held, tapes.fives_reading, id, cell, p)
                        }
                    }
                }
                SORT_FIRED => {
                    let (badges, trades) = (&listed.badges[at], tape.marks.len());
                    let id = format!("{id}-fired");
                    self.fired_cell(badges, trades, paint.fired, id, cell, cx)
                }
                SORT_NOW if gone => cell
                    .id(SharedString::from(format!("{id}-gone")))
                    .text_color(moon(p.amber))
                    .tooltip(crate::panels::common::text_tooltip(
                        t!("analytics.backtest.row.gone_tip").to_string(),
                    ))
                    .child(t!("analytics.backtest.row.gone").to_string())
                    .into_any_element(),
                side => {
                    let side = usize::from(side == SORT_V1);
                    let made = (side == 0 || paint.v1).then(|| tapes.made(key, side));
                    let figure = made.flatten().map(|(made, pairs)| Figure {
                        fresh: tapes.is_fresh(pairs, side, &paint.sigs),
                        // A tape nobody entered on has nothing a remark could cast doubt on.
                        marked: made.entered() && remarked(pairs, side, known),
                        tip: stretch_tip(&made, pairs, side, tapes.percent, known),
                        made,
                    });
                    figure_cell(figure, format!("{id}-{side}"), cell, p)
                }
            }
        });
        let cells = cells.collect();
        let boxed = (!gone && tapes.is_checked(key), false, !gone);
        self.row_shell(picked, boxed, paint, None, cells, cx)
    }

    /// The badges of what fired: the selected strategies' kinds bright, the rest pale. As many as
    /// have room stand whole, and the tooltip names every one.
    fn fired_cell(
        &self,
        of: &[Badge],
        trades: usize,
        room: f32,
        id: String,
        cell: Div,
        cx: &App,
    ) -> AnyElement {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let badges = &self.backend.read(cx).config.badges;
        let own = |kind: u8| tapes.plays.iter().any(|play| play.kind == kind);
        // The two sides of a kind are one badge unless the user tells them apart by its look.
        let is_light = MoonPalette::active(cx).is_light();
        let look = |badge: &Badge| {
            let (kind, short) = (badge.kind, badge.is_short);
            (
                kind,
                badges.code(kind, short),
                badges.outline_color(kind, short, is_light),
            )
        };
        let mut fired: Vec<Badge> = Vec::new();
        for badge in of {
            match fired.iter_mut().find(|known| look(known) == look(badge)) {
                Some(known) => known.trades += badge.trades,
                None => fired.push(*badge),
            }
        }
        // The strategy's own kind is what the row is looked at for.
        fired.sort_by_key(|badge| !own(badge.kind));
        let text = |badge: &Badge| badge_text(badges, badge.kind, badge.is_short, badge.trades);
        let widths: Vec<f32> = (fired.iter())
            .map(|badge| badge_width(&text(badge), cx))
            .collect();
        let more = |n: usize| format!("+{n}");
        let rest = design::ui_caption_text_width(cx, &more(fired.len()), FontWeight::NORMAL.0);
        let whole = whole_badges(&widths, rest.ceil(), design::ui_value(cx, BADGE_GAP), room);
        let left = fired.len() - whole;
        cell.id(SharedString::from(id))
            .when(trades > 0, |el| {
                let named: Vec<String> = fired
                    .iter()
                    .map(|badge| badge_kind(badge, &fired))
                    .collect();
                let tip = t!("analytics.backtest.fired_tip", n = trades);
                el.tooltip(crate::panels::common::text_tooltip(format!(
                    "{}\n{tip}",
                    named.join(" · ")
                )))
            })
            .child(
                h_flex()
                    .gap(design::ui_px(cx, BADGE_GAP))
                    .overflow_hidden()
                    .children(fired[..whole].iter().map(|badge| {
                        let bright = own(badge.kind);
                        badge_el(badges, badge.kind, badge.is_short, badge.trades, bright, cx)
                    }))
                    .when(left > 0, |el| {
                        el.child(
                            div()
                                .flex_none()
                                .text_size(design::t_caption(cx))
                                .text_color(moon(MoonPalette::active(cx).text_muted))
                                .child(more(left)),
                        )
                    }),
            )
            .into_any_element()
    }
}

/// How many stretches of a coin are hidden, and the way to them.
fn rest_row(ticker: &Ticker, paint: &Paint, cx: &App) -> AnyElement {
    let (weak, coin): (_, CoinKey) = (paint.weak.clone(), ticker.key.clone());
    let p = paint.p;
    h_flex()
        .id(SharedString::from(format!(
            "an-tape-rest-{}-{}",
            coin.0, coin.1
        )))
        .w_full()
        .h(px(paint.row_h))
        .px(design::ui_px(cx, DEAL_ROW_PAD_X))
        .gap(design::ui_px(cx, DEAL_ROW_GAP))
        .items_center()
        .when_some(ground(Level::Inside, p, cx), |el, ground| el.bg(ground))
        .cursor_pointer()
        .border_t_1()
        .border_color(moon_alpha(p.border, 0.5))
        .font_family(design::ui_font())
        .text_size(design::t_caption(cx))
        .text_color(moon(p.text_muted))
        .hover(move |style| style.text_color(moon(p.text)))
        .child(guide(p, cx))
        .child(
            div()
                .ml(design::ui_px(cx, LEVEL_W))
                .child(t!("analytics.backtest.coin.rest", n = ticker.idle).to_string()),
        )
        .on_click(move |_, _, app| {
            let _ = weak.update(app, |this, cx| {
                let tapes = &mut this.ticks[TicksAxis::Backtest].tapes;
                tapes.show_idle_of(&coin);
                cx.notify();
            });
        })
        .into_any_element()
}

/// What tells a row's elements from another's.
fn row_id(picked: &Picked) -> String {
    match picked {
        Picked::Coin((exchange, market)) => format!("an-tape-{exchange}-{market}"),
        Picked::Stretch(key) => format!(
            "an-tape-{}-{}-{}",
            key.exchange_key, key.market, key.from_ms
        ),
    }
}

#[cfg(test)]
mod tests;
