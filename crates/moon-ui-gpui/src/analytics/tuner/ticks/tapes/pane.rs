//! The chosen ticker under the list: its chart over the whole period, the strip of that period
//! under it ([`strip`]), and beside them every trade on it ([`list`]): what the selected strategies
//! made there as they stand and as V1, and the real ones ([`trades`]).
//!
//! The chart is the trade view's own (`trade_window::ticker`). The trades come off the answers the
//! page already holds; only the one in focus is run once more, for the way its orders went. The
//! focus is one for the chart, the strip and the list, and so are the inks ([`super::inks`]).

mod cut;
#[cfg(test)]
mod leak_fixture;
pub(super) mod list;
mod rows;
pub(super) mod strip;
mod trades;

use crate::problem_report::covers;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::automation::candles::venue_of_key;
use moon_core::db::tuner::ticks::batch_search::Changes;
use moon_core::market::trade_replay::Coverage;
use moon_ui::{
    MoonButton, MoonButtonIconSlot, MoonButtonVariant, MoonPalette, MoonSize,
    MoonVirtualListScrollHandle, h_flex, v_flex,
};
use rust_i18n::t;

use super::super::axis::TicksAxis;
use super::big::big_chart_button;
use super::card::{clock, exchange_label, moment};
use super::inks::Side;
use crate::analytics::AnalyticsView;
use crate::analytics::bg::ReadLane;
use crate::analytics::summary::{fmt_signed, sign_color, strat_display};
use crate::design::{self, moon};
use crate::trade_window::TradeWindowView;
use crate::trade_window::frame::opening_frame;
use crate::trade_window::ticker::{
    Span, TickerFocus, TickerSubject, embedded_ticker_view, span_ms,
};
use rows::{Row, neighbour, rows_of};
use strip::{Lane, Mark, Model, Strip, StripEvent};
use trades::{Focus, Paths, Trade, TradeId, found, kinds_above, overlays, paths_of};

/// Narrower than this the pane is all chart, font-scaled px. The large chart keeps more to itself
/// before it gives the list a place.
const TRADES_FROM_W: f32 = 680.0;
const BIG_TRADES_FROM_W: f32 = 780.0;

/// The width of the legend with the side and the result of the trade in focus, font-scaled px.
const WORDS_W: f32 = 250.0;

/// The share of the plot left empty on each side of a stretch.
const STRETCH_PAD: f32 = 0.04;

/// The longest period a chart can show at once.
const LONGEST_MS: i64 = 365 * DAY_MS;
const DAY_MS: i64 = 86_400_000;

/// How much later "now" may be before the same ticker is laid out anew.
const NOW_DRIFT_MS: i64 = 10 * 60_000;

/// How many trades of one notch are told in its tooltip.
const TOLD_TRADES: usize = 8;

/// A ticker: the exchange and the market, as the tape store spells them.
type Ticker = (Arc<str>, Arc<str>);

/// The chosen ticker.
#[derive(Default)]
pub(in crate::analytics::tuner) struct PaneState {
    pub(super) chosen: Option<Ticker>,
    /// The stretch of it the chart was last brought to by the list.
    pub(super) stretch: Option<Span>,
    /// The chart is to be built at the end of this update.
    is_building: bool,
    pub(super) view: Option<Entity<TradeWindowView>>,
    strip: Option<Entity<Strip>>,
    /// The strip's picks.
    picks: Option<Subscription>,
    /// The period and the held stretches the two were laid out for.
    laid: (Span, Coverage),
    /// The trades on it, and what there is to say while no strategy has one: a locale key.
    trades: Rc<Vec<Trade>>,
    /// The same trades by what is one trade.
    rows: Vec<Row>,
    /// How many of them the filter by type leaves out.
    filtered: usize,
    says: Option<&'static str>,
    /// How many of its tapes were counted, of how many.
    counted: (usize, usize),
    /// Whether the strategies as they stand, and V1, were run here with the settings on screen.
    is_told: [bool; 2],
    /// Whether V1 is anything but the strategies as they stand.
    has_v1: bool,
    /// Whether anybody really traded there, shown or not: the strip keeps its height by it.
    has_real: bool,
    /// The theme and the types of strategy they were laid for.
    laid_for: Option<(MoonPalette, BTreeSet<u8>)>,
    hides_real: bool,
    /// Whether the trades of other types than the one chosen above are there too.
    any_kind: bool,
    /// The sides the legend took off the chart and off the strip.
    hidden: BTreeSet<Side>,
    focus_on: Option<TradeId>,
    /// The way the orders of the trade in focus went, with the settings it was run for.
    paths: Option<(TradeId, u64, Paths)>,
    paths_seq: u64,
    scroll: MoonVirtualListScrollHandle,
    keys: Option<FocusHandle>,
    /// The list's keyboard focus ([`super::pick`]).
    pub(super) focus: Option<FocusHandle>,
    /// The piece marked on the chart, to be put into a set or a file.
    cut: cut::Cut,
}

impl PaneState {
    fn close(&mut self) {
        self.view = None;
        self.strip = None;
        self.picks = None;
        self.laid = Default::default();
        self.trades = Default::default();
        self.rows = Vec::new();
        self.says = None;
        self.focus_on = None;
        self.cut.clear();
        self.forget_paths();
    }

    fn forget_paths(&mut self) {
        self.paths = None;
        self.paths_seq = self.paths_seq.wrapping_add(1);
    }

    /// The trade in focus, by its place.
    fn focused(&self) -> Option<usize> {
        let focus = self.focus_on?;
        self.trades.iter().position(|trade| trade.id == focus)
    }

    /// The row it is in, by its place.
    fn focused_row(&self) -> Option<usize> {
        let focus = self.focused()?;
        (self.rows.iter()).position(|row| row.trades().any(|at| at == focus))
    }

    /// The sides there is anything to tell of.
    fn sides(&self) -> Vec<Side> {
        let is_there = |side: &Side| match side {
            Side::Now => true,
            Side::V1 => self.has_v1,
            Side::Real => self.has_real,
        };
        Side::ALL.into_iter().filter(is_there).collect()
    }

    /// What there is to say of the strategies while none has a trade on the chart.
    fn said(&self) -> Option<String> {
        let (n, m) = self.counted;
        Some(t!(self.says?, n = n, m = m).to_string())
    }

    /// Whether the trades of a side are off the chart and off the strip.
    fn is_off(&self, side: Side) -> bool {
        self.hidden.contains(&side) || (side == Side::Real && self.hides_real)
    }

    fn focused_side(&self) -> Option<Side> {
        self.focused().map(|at| self.trades[at].side)
    }
}

impl AnalyticsView {
    /// Show a ticker: on the last trade there, or on its last tape while nobody traded.
    pub(super) fn choose_ticker(
        &mut self,
        exchange_key: Arc<str>,
        market: Arc<str>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = &mut self.ticks[TicksAxis::Backtest].tapes.pane;
        let ticker = (exchange_key, market);
        if pane.chosen.as_ref() == Some(&ticker) && (pane.view.is_some() || pane.is_building) {
            return;
        }
        pane.close();
        pane.chosen = Some(ticker);
        pane.stretch = None;
        // Built when this update ends: a stretch asked for right after says where it opens.
        if !std::mem::replace(&mut pane.is_building, true) {
            let page = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = page.update(cx, |this, cx| {
                    this.ticks[TicksAxis::Backtest].tapes.pane.is_building = false;
                    this.show_ticker(cx);
                });
            });
        }
        cx.notify();
    }

    /// Bring the chart and the strip's frame to a stretch of the chosen ticker, with a small margin.
    /// Called again before the last one is drawn, only the last one is read.
    pub(super) fn show_stretch(
        &mut self,
        from_ms: i64,
        to_ms: i64,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = &mut self.ticks[TicksAxis::Backtest].tapes.pane;
        let stretch = (from_ms, to_ms);
        pane.stretch = Some(stretch);
        if let Some(view) = pane.view.clone() {
            let had_focus = pane.focus_on.take().is_some();
            pane.forget_paths();
            view.update(cx, |view, cx| view.show_span(stretch, STRETCH_PAD, cx));
            if had_focus {
                self.lay_trades(cx);
            }
        }
        cx.notify();
    }

    /// The pane was folded or opened. Folded, it keeps no chart.
    pub(in crate::analytics::tuner::ticks) fn toggle_tape_pane(&mut self, cx: &mut Context<Self>) {
        if self.ticks[TicksAxis::Backtest].trade.open {
            self.show_ticker(cx);
        } else {
            self.ticks[TicksAxis::Backtest].tapes.pane.close();
        }
    }

    /// The list was read again: a ticker that is not on it any more is shown no longer, and one
    /// that is may have more prints held, another period and new trades.
    pub(super) fn repick_tape(&mut self, cx: &mut Context<Self>) {
        let subject = self.ticker_subject(cx);
        let pane = &mut self.ticks[TicksAxis::Backtest].tapes.pane;
        let Some(subject) = subject else {
            pane.chosen = None;
            pane.close();
            return;
        };
        let Some(view) = pane.view.clone() else {
            // Chosen before there was a list to find it on.
            if !pane.is_building {
                self.show_ticker(cx);
            }
            return;
        };
        let (period, held) = &pane.laid;
        // Either end may be told by "now".
        let near = |a: i64, b: i64| (a - b).abs() < NOW_DRIFT_MS;
        let same = subject.held == *held
            && near(subject.period.0, period.0)
            && near(subject.period.1, period.1);
        if !same {
            pane.laid = (subject.period, subject.held.clone());
            view.update(cx, |view, cx| view.set_ticker(subject, cx));
        }
        self.draw_tape_trades(cx);
    }

    /// The chosen ticker as the chart is told of it; `None` for one that is not on the list.
    fn ticker_subject(&self, cx: &Context<Self>) -> Option<TickerSubject> {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let (listed, ticker) = (tapes.data()?, tapes.pane.chosen.as_ref()?);
        let coin = &listed.list.tapes[trades::tapes_of(listed, ticker).next()?].coin;
        let (held, (first, last)) = trades::held_of(listed, ticker)?;
        let q = self.tuner_query_all();
        let now = moon_chart::paint::now_unix_ms() as i64;
        // A tape that reaches into the period is listed whole, and "all time" has no start.
        let to = q.to.saturating_mul(1000).min(now).max(last);
        let from = match q.from {
            ..=0 => first.min(to - DAY_MS),
            from => (from * 1000).min(first),
        };
        let core = (self.exchange_cores(cx).get(&ticker.0).map(|at| at.core))
            // Without a connected core there the chart still draws what is held; it only knows less
            // of the market.
            .or_else(|| tapes.plays.first().map(|play| play.core_uid));
        Some(TickerSubject {
            exchange_key: ticker.0.clone(),
            market: ticker.1.clone(),
            core: core.unwrap_or_default(),
            venue: venue_of_key(&ticker.0),
            period: (from.max(to - LONGEST_MS), to),
            held,
            name: format!("{} · {}", coin, exchange_label(&ticker.0)),
            when: interval_text,
        })
    }

    /// Build the chart of the chosen ticker with its strip.
    fn show_ticker(&mut self, cx: &mut Context<Self>) {
        self.ticks[TicksAxis::Backtest].tapes.pane.close();
        if !self.ticks[TicksAxis::Backtest].trade.open {
            return;
        }
        let Some(subject) = self.ticker_subject(cx) else {
            return;
        };
        self.find_trades(cx);
        let pane = &mut self.ticks[TicksAxis::Backtest].tapes.pane;
        let latest = match pane.stretch {
            Some(_) => None,
            None => {
                let picks = || {
                    let shown = |row: &Row| row.pick(None, &pane.hidden);
                    (pane.rows.iter().rev())
                        .filter_map(shown)
                        .map(|at| &pane.trades[at])
                };
                (picks().find(|trade| trade.side != Side::Real))
                    .or_else(|| picks().next())
                    .map(|trade| (trade.id, trade.span()))
            }
        };
        let last_tape = subject.held.spans().last().copied();
        let opening = (latest.map(|(_, span)| span))
            .or(pane.stretch)
            .or(last_tape)
            .unwrap_or(subject.period);
        pane.laid = (subject.period, subject.held.clone());
        pane.focus_on = latest.map(|(id, _)| id);
        let backend = self.backend.clone();
        let view = embedded_ticker_view(&backend, subject, opening, cx);
        let tool = self.big_chart_tool(cx);
        view.update(cx, |view, _| view.set_ticker_tool(tool));
        let model = self.strip_model();
        let strip = cx.new(|cx| Strip::new(view.clone(), model, cx));
        let cutting = self.ticks[TicksAxis::Backtest].tapes.pane.cut.on;
        strip.update(cx, |strip, cx| strip.set_cut(cutting, None, cx));
        let picks = cx.subscribe(&strip, |this, _, event, cx| match *event {
            StripEvent::Pick(at) => this.focus_trade(at, cx),
            StripEvent::Mark(span) => this.mark_cut(span, cx),
        });
        let pane = &mut self.ticks[TicksAxis::Backtest].tapes.pane;
        (pane.view, pane.strip, pane.picks) = (Some(view.clone()), Some(strip), Some(picks));
        match pane.focused() {
            Some(at) => self.focus_trade(at, cx),
            None => {
                view.update(cx, |view, cx| view.show_span(opening, STRETCH_PAD, cx));
                self.lay_trades(cx);
            }
        }
    }

    /// The trades may be others: a count ended, V1 or the strategies changed, the report was read.
    pub(in crate::analytics::tuner::ticks) fn draw_tape_trades(&mut self, cx: &mut Context<Self>) {
        if self.ticks[TicksAxis::Backtest].tapes.pane.view.is_none() {
            return;
        }
        let pane = &self.ticks[TicksAxis::Backtest].tapes.pane;
        let row = pane.focused_row().map(|at| &pane.rows[at]);
        // The trade in focus may be gone where another side of the same one is not.
        let focus: Vec<TradeId> = (pane.focus_on.into_iter())
            .chain((row.iter().flat_map(|row| row.trades())).map(|at| pane.trades[at].id))
            .collect();
        self.find_trades(cx);
        self.refocus(&focus);
        // The paths first: those of other settings are not laid.
        self.find_paths(cx);
        self.lay_trades(cx);
        cx.notify();
    }

    /// Take the trades of the chosen ticker off what the page knows.
    fn find_trades(&mut self, cx: &Context<Self>) {
        let state = &self.ticks[TicksAxis::Backtest];
        let (tapes, changes) = (&state.tapes, state.variant_changes());
        let Some(ticker) = &tapes.pane.chosen else {
            return;
        };
        let mut found = found(tapes, ticker, &changes, |strategy, core| {
            self.strategy_name(strategy, core, cx)
        });
        let has_real = (found.trades.iter()).any(|trade| trade.side == Side::Real);
        let (says, counted) = (found.says(), (found.counted, found.tapes));
        if tapes.pane.hides_real {
            found.trades.retain(|trade| trade.side != Side::Real);
        }
        let kinds = kinds_above(tapes);
        let all = found.trades.len();
        if !tapes.pane.any_kind && !kinds.is_empty() {
            (found.trades).retain(|trade| trade.is_kept(&kinds, &tapes.plays));
        }
        let filtered = all - found.trades.len();
        let pane = &mut self.ticks[TicksAxis::Backtest].tapes.pane;
        pane.rows = rows_of(&found.trades);
        pane.trades = Rc::new(found.trades);
        pane.filtered = filtered;
        (pane.says, pane.counted) = (says, counted);
        pane.is_told = found.is_told;
        pane.has_v1 = !changes.is_empty();
        pane.has_real = has_real;
        pane.laid_for = Some((MoonPalette::active(cx), kinds));
    }

    /// Bring into focus the first of some trades that is there and on the chart, or none. The chart
    /// stays where it is.
    fn refocus(&mut self, among: &[TradeId]) {
        let pane = &mut self.ticks[TicksAxis::Backtest].tapes.pane;
        let is_shown = |id: &&TradeId| {
            let mut trades = pane.trades.iter();
            trades.any(|trade| trade.id == **id && !pane.hidden.contains(&trade.side))
        };
        pane.focus_on = among.iter().find(is_shown).copied();
    }

    /// Take a side off the chart and off the strip, or bring it back. The list keeps it.
    fn toggle_side(&mut self, side: Side, cx: &mut Context<Self>) {
        let pane = &mut self.ticks[TicksAxis::Backtest].tapes.pane;
        if !pane.hidden.remove(&side) {
            pane.hidden.insert(side);
        }
        self.draw_tape_trades(cx);
    }

    /// The name of a strategy: as the strategy list has it, else as the store last saw it.
    pub(super) fn strategy_name(
        &self,
        strategy: i64,
        core: u64,
        cx: &Context<Self>,
    ) -> SharedString {
        let key = format!("{strategy}@{core}");
        let picked = (self.sel_strategy.iter().chain(&self.sel_extra))
            .find(|(of, _)| *of == key)
            .map(|(_, name)| name.as_str());
        let listed = self.ticks[TicksAxis::Backtest].tapes.data();
        let known = picked.or_else(|| {
            let head = listed?.list.strategies.get(&(strategy, core))?;
            Some(head.name.as_str())
        });
        if let Some(name) = known {
            return strat_display(name).into();
        }
        let store = self.backend.read(cx).session.store();
        match crate::strategies::logic::row(store, core, strategy as u64) {
            Some(row) => strat_display(&row.name).into(),
            None if strategy == 0 => strat_display("0").into(),
            None => t!("analytics.backtest.strategy_gone").to_string().into(),
        }
    }

    /// Put the trades on the chart and on the strip.
    fn lay_trades(&mut self, cx: &mut Context<Self>) {
        let model = self.strip_model();
        let pane = &self.ticks[TicksAxis::Backtest].tapes.pane;
        let (Some(view), Some(strip)) = (&pane.view, &pane.strip) else {
            return;
        };
        let focus = pane.focused();
        let told = focus.map(|at| Focus {
            at,
            row: pane.focused_row().map(|at| &pane.rows[at]),
            paths: pane.paths.as_ref().map(|(_, _, paths)| paths),
        });
        let p = MoonPalette::active(cx);
        let drawn = overlays(&pane.trades, &pane.hidden, told, p);
        let focus = focus.map(|at| TickerFocus {
            span: pane.trades[at].span(),
            prices: pane.trades[at].prices(),
        });
        view.update(cx, |view, cx| view.set_ticker_trades(drawn, focus, cx));
        strip.update(cx, |strip, cx| strip.set_model(model, cx));
    }

    /// The strip of the chosen ticker.
    fn strip_model(&self) -> Model {
        let pane = &self.ticks[TicksAxis::Backtest].tapes.pane;
        let sides = pane.sides();
        let marks = (pane.trades.iter().enumerate())
            .filter(|(_, trade)| !pane.hidden.contains(&trade.side))
            .map(|(at, trade)| Mark {
                trade: at,
                at_ms: trade.entry.0,
                lane: sides
                    .iter()
                    .position(|&side| side == trade.side)
                    .unwrap_or(0),
                is_plus: trade.value >= 0.0,
            })
            .collect();
        let lanes = (sides.iter())
            .map(|&side| Lane {
                side,
                is_hidden: pane.is_off(side),
            })
            .collect();
        let trades = Rc::clone(&pane.trades);
        Model {
            period: pane.laid.0,
            held: pane.laid.1.clone(),
            lanes,
            marks,
            focus: pane.focused(),
            words: Rc::new(move |marks| notch_words(&trades, marks)),
        }
    }

    /// Bring a trade into focus: the chart goes to it, and the way its orders went is found.
    fn focus_trade(&mut self, at: usize, cx: &mut Context<Self>) {
        let pane = &mut self.ticks[TicksAxis::Backtest].tapes.pane;
        let (Some(trade), Some(view)) = (pane.trades.get(at), pane.view.clone()) else {
            return;
        };
        let (from, to) = trade.span();
        pane.focus_on = Some(trade.id);
        // What is looked at is on the chart.
        pane.hidden.remove(&trade.side);
        if let Some(row) = pane.focused_row() {
            pane.scroll.scroll_to_item(row, ScrollStrategy::Center);
        }
        if let Some((span, pad)) = opening_frame(from, to, None) {
            view.update(cx, |view, cx| view.show_span(span, pad, cx));
        }
        self.find_paths(cx);
        self.lay_trades(cx);
        cx.notify();
    }

    /// The trade of the row before or after the one in focus.
    fn step_trade(&mut self, step: isize, cx: &mut Context<Self>) {
        let pane = &self.ticks[TicksAxis::Backtest].tapes.pane;
        let shown = (pane.view.as_ref()).and_then(|view| view.read(cx).ticker_shown());
        let from = shown.map_or(0, |(from, to)| from + (to - from) / 2);
        let focus = pane.focused_row().zip(pane.focused_side());
        if let Some(at) = neighbour(&pane.rows, focus, &pane.hidden, from, step) {
            self.focus_trade(at, cx);
        }
    }

    /// Run the tape of the trade in focus once more with its events, unless that is done already.
    fn find_paths(&mut self, cx: &mut Context<Self>) {
        let state = &self.ticks[TicksAxis::Backtest];
        let pane = &state.tapes.pane;
        let run = pane.focused().and_then(|at| {
            let trade = &pane.trades[at];
            Some((trade.id, trade.entry.0, trade.play?, trade.side.column()?))
        });
        let Some((id, entry_ms, play, column)) = run else {
            self.ticks[TicksAxis::Backtest].tapes.pane.forget_paths();
            return;
        };
        let changes = if column == 0 {
            Changes::new()
        } else {
            state.variant_changes()
        };
        let sig = state.tapes.plays[play].sig_of(&changes);
        if (pane.paths.as_ref()).is_some_and(|(of, by, _)| (*of, *by) == (id, sig)) {
            return;
        }
        let ground = self.tapes_ground(cx);
        let pane = &mut self.ticks[TicksAxis::Backtest].tapes.pane;
        pane.forget_paths();
        let seq = pane.paths_seq;
        let (Some(ground), Some(ticker)) = (ground, pane.chosen.clone()) else {
            return;
        };
        let TradeId::Made { n, tape_ms, .. } = id else {
            return;
        };
        // By what the tape is: the list may have been read again since the trades were found on it.
        let on = trades::tapes_of(&ground.listed, &ticker)
            .find(|&at| ground.listed.keys[at].from_ms == tape_ms);
        let Some(tape) = on else {
            return;
        };
        self.spawn_latest_db(
            &[ReadLane::TapesPicture],
            false,
            cx,
            move || {
                let ground = ground.with_round_trips();
                let placed = ground.tasks(std::iter::once((tape, play))).pop()?;
                (ground.backtest().picture(&placed.task, &changes))
                    .map_err(|cause| log::debug!("backtest: no picture: {cause}"))
                    .ok()
                    .and_then(|picture| paths_of(&picture, n, entry_ms))
            },
            move |this, paths, cx| {
                let pane = &mut this.ticks[TicksAxis::Backtest].tapes.pane;
                if let Some(paths) = paths.filter(|_| pane.paths_seq == seq) {
                    pane.paths = Some((id, sig, paths));
                    this.lay_trades(cx);
                }
            },
        );
    }

    /// Whether the list of trades stands beside the chart.
    pub(super) fn has_trades_beside(&self, cx: &App) -> bool {
        let from = if self.has_big_chart() {
            BIG_TRADES_FROM_W
        } else {
            TRADES_FROM_W
        };
        self.pane_width(cx) >= design::font_w_px(cx, from)
    }

    /// The open pane.
    pub(in crate::analytics::tuner) fn tapes_pane(
        &mut self,
        p: MoonPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let wide = self.has_trades_beside(cx);
        let is_big = self.has_big_chart();
        let tapes = &mut self.ticks[TicksAxis::Backtest].tapes;
        let laid_for = (p, kinds_above(tapes));
        let pane = &mut tapes.pane;
        let keys = pane.keys.get_or_insert_with(|| cx.focus_handle()).clone();
        if pane.view.is_some() && pane.laid_for.as_ref() != Some(&laid_for) {
            // The theme or the filter over the coins changed under the trades.
            let page = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = page.update(cx, |this, cx| this.draw_tape_trades(cx));
            });
        }
        let body = match (pane.view.clone(), pane.strip.clone()) {
            (Some(view), Some(strip)) => h_flex()
                .size_full()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(
                            (div().relative().w_full().flex_1().min_h_0())
                                .child(view.clone())
                                .children(self.cut_layer(&view, p, cx)),
                        )
                        .children(self.cut_bar(p, cx))
                        .child(self.trades_bar(wide, p, cx))
                        .child(strip),
                )
                .children(wide.then(|| self.trades_list(p, cx)))
                .into_any_element(),
            _ => {
                let text = t!("backtest_chart.pick").to_string();
                h_flex()
                    .w_full()
                    .justify_between()
                    .child(crate::load_state::muted(text, 10.0, p, cx))
                    // The chart carries the way back in its header, and there is no chart.
                    .children(is_big.then(|| {
                        let page = cx.entity().downgrade();
                        div()
                            .flex_none()
                            .pr(design::ui_px(cx, 6.0))
                            .child(big_chart_button(true, page, cx))
                    }))
                    .into_any_element()
            }
        };
        v_flex()
            .track_focus(&keys)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                let step = match ev.keystroke.key.as_str() {
                    "escape" if this.ticks[TicksAxis::Backtest].tapes.pane.cut.on => {
                        cx.stop_propagation();
                        return this.toggle_cut(cx);
                    }
                    "left" => -1,
                    "right" => 1,
                    _ => return,
                };
                if !ev.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    this.step_trade(step, cx);
                }
            }))
            .w_full()
            .flex_1()
            .min_h_0()
            .rounded(design::ui_px(cx, 8.0))
            .border_1()
            .border_color(moon(p.border))
            .overflow_hidden()
            .child(body)
            .into_any_element()
    }

    /// The row between the chart and the strip: who is who, which trade is in focus, and the
    /// marking of a piece.
    ///
    /// Args:
    ///     wide: Whether the list is there; where it is not, what stands over it stands here.
    fn trades_bar(&self, wide: bool, p: MoonPalette, cx: &Context<Self>) -> AnyElement {
        let pane = &self.ticks[TicksAxis::Backtest].tapes.pane;
        // The real ones are told of while they are there at all.
        let legend =
            (pane.sides().into_iter()).filter(|&side| side != Side::Real || !pane.hides_real);
        h_flex()
            .w_full()
            .flex_none()
            .when(!wide, |el| el.flex_wrap())
            .items_center()
            .gap(design::ui_px(cx, 8.0))
            .px(design::ui_px(cx, 8.0))
            .py(design::ui_px(cx, 3.0))
            .border_t_1()
            .border_color(moon(p.border))
            .when(design::is_facet(cx), |el| {
                design::facet_top_rule(el, design::facet_ink(p, design::FACET_PANEL_RULE))
            })
            .bg(moon(p.panel))
            .font_family(design::ui_font())
            .text_size(design::t_caption(cx))
            .child(
                h_flex()
                    .flex_1()
                    // The switches take a line of their own before the words lose the trade.
                    .min_w(design::font_w_px(cx, if wide { 0.0 } else { WORDS_W }))
                    .overflow_hidden()
                    .items_center()
                    .gap(design::ui_px(cx, 10.0))
                    .children(legend.map(|side| self.legend_item(side, p, cx)))
                    .children(pane.said().map(|text| {
                        div()
                            .id("an-tapes-says")
                            .min_w_0()
                            .truncate()
                            .text_color(moon(p.text_muted))
                            .tooltip(crate::panels::common::text_tooltip(text.clone()))
                            .child(text)
                    }))
                    .children(
                        pane.focused()
                            .map(|at| focus_words(&pane.trades[at], p, cx)),
                    ),
            )
            .child(
                MoonButton::new("an-tapes-cut-toggle")
                    .size(MoonSize::Xs)
                    .variant(if pane.cut.on {
                        MoonButtonVariant::Blue
                    } else {
                        MoonButtonVariant::Soft
                    })
                    .leading_icon(MoonButtonIconSlot::new("icons/frame.svg").color(p.text_soft))
                    .tooltip(t!("backtest_files.cut.tip").to_string())
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_cut(cx)))
                    .render(),
            )
            .when(!wide, |el| {
                el.child(self.trade_switches(cx))
                    .child(self.trade_steps(p, cx))
            })
            .into_any_element()
    }

    /// A side of the legend: a click takes its trades off the chart and the strip, or brings them
    /// back.
    fn legend_item(&self, side: Side, p: MoonPalette, cx: &Context<Self>) -> AnyElement {
        let pane = &self.ticks[TicksAxis::Backtest].tapes.pane;
        let is_hidden = pane.hidden.contains(&side);
        let tip = if is_hidden {
            t!("backtest_deals.show")
        } else {
            t!("backtest_deals.hide")
        };
        h_flex()
            .id(("an-tapes-legend", side as usize))
            .flex_none()
            .items_center()
            .gap(design::ui_px(cx, 4.0))
            .cursor_pointer()
            .text_color(moon(p.text_soft))
            .hover(move |el| el.text_color(moon(p.text)))
            .when(is_hidden, |el| el.opacity(0.4).line_through())
            .child(side.mark(p, cx))
            .child(side.name())
            .tooltip(crate::panels::common::text_tooltip(tip.to_string()))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_side(side, cx)))
            .into_any_element()
    }
}

/// The trade in focus in words, whose it is first.
fn focus_words(trade: &Trade, p: MoonPalette, cx: &App) -> AnyElement {
    let color = if trade.is_open {
        p.text_muted
    } else {
        sign_color(p, trade.value)
    };
    let words = format!("{} · {}", trade.strategy, moment(trade.entry.0));
    h_flex()
        .min_w_0()
        .items_center()
        .gap(design::ui_px(cx, 5.0))
        .pl(design::ui_px(cx, 10.0))
        .border_l_1()
        .border_color(moon(p.border))
        .child(
            div()
                .flex_none()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(moon(trade.side.ink(p)))
                .child(trade.side.name()),
        )
        .child(
            div()
                .flex_none()
                .font_family(design::mono())
                .text_color(moon(color))
                .child(if trade.is_open {
                    result(trade).into_any_element()
                } else {
                    crate::analytics::covered_pnl(result(trade))
                }),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(moon(p.text_muted))
                .child(covers::covered_span(
                    covers::Kind::Whole,
                    words,
                    0..trade.strategy.len(),
                )),
        )
        .into_any_element()
}

/// An interval as the header tells it: to the second within one minute of the clock, to the minute
/// otherwise.
fn interval_text((from, to): Span) -> String {
    let (start, end) = (moment(from), moment(to));
    let day = |text: &str| text.split(' ').next().map(str::to_string);
    let span = span_ms((from, to));
    if span < 2 * 60_000 {
        let date = day(&start).unwrap_or_default();
        format!("{date} {} – {}", clock(from), clock(to))
    // The words have no year: the same date may be a year away.
    } else if span < DAY_MS && day(&start) == day(&end) {
        format!("{start} – {}", end.split(' ').nth(1).unwrap_or(&end))
    } else {
        format!("{start} – {end}")
    }
}

/// The result of a trade; an open one says so instead.
fn result(trade: &Trade) -> String {
    match trade.is_open {
        true => t!("analytics.backtest.row.open").to_string(),
        false => fmt_signed(trade.value),
    }
}

/// The trades of one notch in words.
fn notch_words(trades: &[Trade], marks: &[usize]) -> String {
    let mut lines: Vec<String> = (marks.iter().take(TOLD_TRADES))
        .filter_map(|&at| {
            let trade = trades.get(at)?;
            Some(format!(
                "{} · {} · {} · {}",
                trade.side.name(),
                moment(trade.entry.0),
                result(trade),
                trade.strategy
            ))
        })
        .collect();
    if marks.len() > TOLD_TRADES {
        let more = marks.len() - TOLD_TRADES;
        lines.push(t!("analytics.backtest.row.more", n = more).to_string());
    }
    lines.join("\n")
}
