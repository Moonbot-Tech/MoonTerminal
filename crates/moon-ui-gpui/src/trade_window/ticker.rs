//! The view on one ticker over a whole period instead of a trade: the tuner's Backtest page shows
//! the coin its strategies were run on, with what they did there as overlays
//! ([`TradeWindowView::set_ticker_trades`]).
//!
//! The chart, its header, its scale and its settings are the trade view's. What differs is where
//! the rows come from — the terminal's own stores alone, never an exchange or a core — and that
//! they are read by what is on screen: candles of a timeframe that suits the interval, and the
//! prints of the tapes that are wide enough there ([`feed`]). One read is under way at a time; when
//! it lands the view asks for what is on screen by then, so walking through a period piles up
//! nothing. The held prints are folded into candles once for a ticker, whatever is on screen.
//!
//! The view tells its owner where it looks ([`TickerEvent::Shown`]) whoever moved it. The owner
//! brings it somewhere by [`TradeWindowView::show_span`], and moves it for the reader's hand by
//! [`TradeWindowView::move_to`].

mod feed;

use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use gpui::*;
use moon_chart::frozen_overlay::{FrozenOverlay, OverlayTrade};
use moon_core::db::ChartTradeRecord;
use moon_core::db::tuner::ticks::tapes::{prints_over, worth_of};
use moon_core::market::side_slots_of_ticks;
use moon_core::market::trade_replay::venue_caps::TickValue;
use moon_core::market::trade_replay::{
    Coverage, ReplayWindow, TICK_BUDGET, TickAnswer, TickStatus, TickThinning, TradeReplaySeries,
    TradeReplaySource, fit_for_chart, units,
};
use moon_core::session::CoreId;
use moon_core::venue::Venue;
use rust_i18n::t;

use super::TradeWindowView;
use super::frame::opening_frame;
use super::window::TradeSeed;
use crate::Backend;
use feed::{Fed, Want};
pub(crate) use feed::{PeriodCandles, Span, readable_tf, span_ms};

/// A ticker to be shown.
#[derive(Clone)]
pub(crate) struct TickerSubject {
    pub(crate) exchange_key: Arc<str>,
    pub(crate) market: Arc<str>,
    /// A connected core of the exchange, whose catalogue spells the market.
    pub(crate) core: CoreId,
    pub(crate) venue: Option<Venue>,
    pub(crate) period: Span,
    /// The stretches of it the store holds prints of.
    pub(crate) held: Coverage,
    /// The market with its exchange, as the header names it.
    pub(crate) name: String,
    /// An interval in words, for the header.
    pub(crate) when: fn(Span) -> String,
}

impl TickerSubject {
    /// What its core says a contract of the market is worth. The core may be one of another
    /// exchange, there for want of a better: that one says nothing of this market.
    fn told(&self, cx: &App, backend: &Entity<Backend>) -> TickValue {
        let source = backend.read(cx).session.market_source();
        match source.replay_address(self.core) {
            Ok(at) if at.exchange_key == *self.exchange_key => {
                source.replay_tick_value(self.core, &self.market)
            }
            _ => TickValue::Unknown,
        }
    }
}

/// What a view on a ticker tells its owner.
#[derive(Clone, Copy, Debug)]
pub(crate) enum TickerEvent {
    /// The candles of the period are read ([`TradeWindowView::ticker_candles`]).
    Candles,
    /// Another interval is on screen ([`TradeWindowView::ticker_shown`]).
    Shown,
}

impl EventEmitter<TickerEvent> for TradeWindowView {}

/// The trade in focus, as the view knows it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TickerFocus {
    /// From its entry to its exit.
    pub(crate) span: Span,
    /// The prices it went between, which stay on the plot.
    pub(crate) prices: (f32, f32),
}

/// What the button of the whole period took the chart away from.
#[derive(Clone, Copy, Debug)]
struct Whole {
    before: Span,
    /// The price window, where it was drawn by hand.
    prices: Option<(f32, f32)>,
    /// What it brought the chart to.
    left_at: Option<Span>,
}

impl Whole {
    /// The interval with its padding the second press goes to: the one of before, or the trade in
    /// focus when the chart was moved since.
    fn way_back(&self, shown: Option<Span>, focus: Option<Span>) -> (Span, f32) {
        let is_moved = match (shown, self.left_at) {
            // The chart keeps its scale in `f32`: an untouched one is told back some milliseconds
            // off. A hand moves it by a pixel at least.
            (Some(shown), Some(left)) => {
                let slack = span_ms(left) / 2_000;
                (shown.0 - left.0).abs() > slack || (shown.1 - left.1).abs() > slack
            }
            (shown, left) => shown != left,
        };
        (focus.filter(|_| is_moved))
            .and_then(|(from, to)| opening_frame(from, to, None))
            .unwrap_or((self.before, 0.0))
    }
}

/// A control of the owner's in the header, made every time the header is.
type Tool = Rc<dyn Fn(&App) -> AnyElement>;

/// The state of a view on a ticker.
pub(super) struct Ticker {
    pub(super) subject: TickerSubject,
    /// `None` until they are read.
    candles: Option<Arc<PeriodCandles>>,
    /// Whether the candle store stayed busy: no candles is then no fact.
    candles_unread: bool,
    shown: Option<Span>,
    /// What is on the chart, and the rows themselves.
    fed: Option<(Fed, Rc<TradeReplaySeries>)>,
    /// What is on the chart was made of what the stores no longer say.
    stale: bool,
    /// Whether the last prints asked for did not come.
    prints_unread: bool,
    /// Candles stand in the interval on screen, and prints do.
    has_candles: bool,
    has_prints: bool,
    focus: Option<TickerFocus>,
    /// Set from the press that shows the whole period to the one that leads back, or until the owner
    /// brings the chart somewhere.
    whole: Option<Whole>,
    /// What the owner puts at the end of the header.
    tool: Option<Tool>,
    fit: Option<(f32, f32)>,
    /// [`Prints::worth`].
    worth: Arc<OnceLock<TickValue>>,
    /// How many series were made: each is told apart from the one before it.
    series: u64,
    reading: Option<Task<()>>,
    folding: Option<Task<()>>,
    feeding: Option<Task<()>>,
}

impl Ticker {
    pub(super) fn new(subject: TickerSubject) -> Self {
        Self {
            subject,
            candles: None,
            candles_unread: false,
            shown: None,
            fed: None,
            stale: false,
            prints_unread: false,
            has_candles: false,
            has_prints: false,
            focus: None,
            whole: None,
            tool: None,
            fit: None,
            worth: Arc::default(),
            series: 0,
            reading: None,
            folding: None,
            feeding: None,
        }
    }

    /// Whether anything is on the chart yet.
    pub(super) fn is_drawn(&self) -> bool {
        self.fed.is_some()
    }

    /// Whether the chart was brought to the whole period and the button leads back.
    pub(super) fn is_whole(&self) -> bool {
        self.whole.is_some()
    }

    /// The owner's own control for the header, as it stands now.
    pub(super) fn tool(&self, cx: &App) -> Option<AnyElement> {
        self.tool.as_ref().map(|tool| tool(cx))
    }

    /// The timeframe on the chart, minutes; `None` before there is one.
    pub(super) fn tf_min(&self) -> Option<u32> {
        let (fed, _) = self.fed.as_ref()?;
        u32::try_from(fed.of.tf_ms / 60_000).ok()
    }

    /// The header's words: the market, and where the chart looks.
    pub(super) fn title(&self) -> String {
        match self.shown {
            Some(shown) => format!("{} · {}", self.subject.name, (self.subject.when)(shown)),
            None => self.subject.name.clone(),
        }
    }

    /// What is on the chart, in words.
    pub(super) fn caption(&self) -> String {
        let Some((fed, _)) = &self.fed else {
            return String::new();
        };
        let candles = if self.has_candles {
            let tf = moon_chart::hvol::tf_label((fed.of.tf_ms / 1000) as u32).unwrap_or_default();
            Some(t!("backtest_chart.candles", tf = tf))
        } else if self.has_prints {
            // The prints tell the same time better.
            None
        } else if self.candles_unread {
            Some(t!("backtest_chart.candles_busy"))
        } else {
            Some(t!("backtest_chart.candles_none"))
        };
        let asked = |shown| !fed.of.prints.clip(&Coverage::one(shown)).is_empty();
        let prints = if self.prints_unread && self.shown.is_some_and(asked) {
            Some(t!("backtest_chart.prints_busy"))
        } else if self.has_prints && fed.thinned {
            Some(t!("backtest_chart.prints_thinned"))
        } else if self.has_prints {
            Some(t!("backtest_chart.prints"))
        } else {
            None
        };
        let said: Vec<_> = candles.into_iter().chain(prints).collect();
        said.join(", ")
    }
}

/// A view on a ticker as a pane of another view.
///
/// Args:
///     backend: Shared application state.
///     subject: The ticker.
///     opening: The interval it opens on.
///     cx: Application context.
pub(crate) fn embedded_ticker_view(
    backend: &Entity<Backend>,
    subject: TickerSubject,
    opening: Span,
    cx: &mut App,
) -> Entity<TradeWindowView> {
    // The place of a trade in a view that is built around one. It has no core, so its stamps are
    // read as the UTC they are, and no identity, so nothing asks a core about it.
    let record = ChartTradeRecord {
        record_id: opening.0,
        core_uid: 0,
        coin: subject.name.clone(),
        // No core and no identity, so no strategy can be named: the card says so instead
        // rather than invent one.
        strategy: None,
        buy_date: opening.0.div_euclid(1000),
        close_date: opening.1.div_euclid(1000),
        buy_ms: Some(opening.0),
        close_ms: Some(opening.1),
        sell_set_date: 0,
        sell_set_ms: None,
        buy_set_ms: None,
        corridor: None,
        buy_price: 0.0,
        sell_price: 0.0,
        quantity: 0.0,
        is_short: false,
        emulator: false,
        profit: None,
        quote: None,
        profit_pct: None,
        report_uid: None,
        strategy_id: None,
    };
    let axis = backend
        .read(cx)
        .report_axis(&crate::chartdx::axes::display_zone());
    let seed = TradeSeed {
        report_source: None,
        report_details: None,
        record,
        meta: Default::default(),
        history: Vec::new(),
        prepared: crate::chartdx::trade_history_sync::PreparedTradeHistory::new(
            &[],
            subject.core,
            axis,
            Default::default(),
        ),
        neighbours: Vec::new(),
        market: subject.market.to_string(),
        stamps: Default::default(),
        ticker: Some(subject),
    };
    super::embedded_trade_view(backend, seed, cx)
}

impl TradeWindowView {
    /// The candles of the period, once they are read.
    pub(crate) fn ticker_candles(&self) -> Option<&Arc<PeriodCandles>> {
        self.ticker.as_ref()?.candles.as_ref()
    }

    /// The interval on screen.
    pub(crate) fn ticker_shown(&self) -> Option<Span> {
        self.ticker.as_ref()?.shown
    }

    /// The plot of the chart in window pixels: what the interval on screen is laid over.
    pub(crate) fn ticker_plot(&self, cx: &App) -> Option<Bounds<Pixels>> {
        self.panel.read(cx).plot_in_window()
    }

    /// Put a control of the owner's at the end of the header.
    pub(crate) fn set_ticker_tool(&mut self, tool: Rc<dyn Fn(&App) -> AnyElement>) {
        if let Some(ticker) = &mut self.ticker {
            ticker.tool = Some(tool);
        }
    }

    /// The owner is about to lay the chart at another width: the interval on screen stays, also one
    /// the reader's hand brought it to, which a resize would widen or cut.
    pub(crate) fn hold_shown(&mut self, cx: &mut Context<Self>) {
        if let Some(shown) = self.ticker_shown() {
            self.move_to(shown, false, cx);
        }
    }

    /// The same ticker over another period, or with more prints held: what is on the chart stays
    /// until what suits the change is read.
    pub(crate) fn set_ticker(&mut self, subject: TickerSubject, cx: &mut Context<Self>) {
        let Some(ticker) = &mut self.ticker else {
            return;
        };
        ticker.subject = subject;
        // Another core may be connected by now, and more tapes held.
        ticker.worth = Arc::default();
        self.read_ticker_candles(cx);
    }

    /// Read the candles of the period.
    pub(super) fn read_ticker_candles(&mut self, cx: &mut Context<Self>) {
        let cache = (self.backend.read(cx).session.market_source()).kline_cache();
        let Some(ticker) = &mut self.ticker else {
            return;
        };
        let subject = ticker.subject.clone();
        // A read of the period before is of no use, and what it feeds would be neither.
        ticker.feeding = None;
        ticker.reading = Some(cx.spawn(async move |this, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            let read = executor
                .spawn(async move {
                    let Some(cache) = cache else {
                        return Some(PeriodCandles::default());
                    };
                    let (exchange, market) = (&subject.exchange_key, &subject.market);
                    PeriodCandles::read(&cache, exchange, market, subject.period)
                })
                .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    if let Some(ticker) = &mut this.ticker {
                        ticker.reading = None;
                        ticker.candles_unread = read.is_none();
                        match read {
                            Some(mut read) => {
                                if let Some(before) = &ticker.candles {
                                    read.keep_folded(before, &ticker.subject.held);
                                }
                                ticker.candles = Some(Arc::new(read));
                            }
                            // Those of before are better than none, and are asked for again when
                            // the chart is next moved.
                            None => {
                                ticker.candles.get_or_insert_default();
                            }
                        }
                        ticker.stale = true;
                    }
                    cx.emit(TickerEvent::Candles);
                    this.follow_view(cx);
                    this.feed_chart(cx);
                    this.fold_prints(cx);
                });
            });
        }));
    }

    /// Fold the held prints that are not folded yet: they stand where the terminal has no candle.
    fn fold_prints(&mut self, cx: &mut Context<Self>) {
        let Some(ticker) = &mut self.ticker else {
            return;
        };
        let Some(candles) = &ticker.candles else {
            return;
        };
        let held = ticker.subject.held.clone();
        let owed = candles.unfolded(&held);
        // What came under a fold is folded after it.
        if owed.is_empty() || ticker.folding.is_some() {
            return;
        }
        let prints = Prints::of(ticker, cx, &self.backend);
        ticker.folding = Some(cx.spawn(async move |this, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            let (mut rows, mut of) = (Vec::new(), Coverage::none());
            // By pieces: the folding need not hold the prints of all the tapes at once, and a ticker
            // left meanwhile is folded no further.
            for piece in feed::pieces(&owed) {
                let prints = prints.clone();
                let fold = async move {
                    let read = prints.over(&Coverage::one(piece))?;
                    Some(feed::fold(&read.ticks, read.sized))
                };
                if let Some(read) = executor.spawn(fold).await {
                    rows.extend(read);
                    of.add(piece);
                }
            }
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    let Some(ticker) = &mut this.ticker else {
                        return;
                    };
                    ticker.folding = None;
                    if let Some(candles) = ticker.candles.as_mut().filter(|_| !rows.is_empty()) {
                        Arc::make_mut(candles).take_folded(rows, &of, &ticker.subject.held);
                        ticker.stale = true;
                        cx.emit(TickerEvent::Candles);
                        this.feed_chart(cx);
                    }
                    if this
                        .ticker
                        .as_ref()
                        .is_some_and(|ticker| ticker.subject.held != held)
                    {
                        this.fold_prints(cx);
                    }
                });
            });
        }));
    }

    /// Look at an interval the owner names.
    ///
    /// Args:
    ///     pad: The share of the plot left empty on each side of it.
    pub(crate) fn show_span(&mut self, span: Span, pad: f32, cx: &mut Context<Self>) {
        if let Some(ticker) = &mut self.ticker {
            ticker.whole = None;
        }
        self.look_at(span, pad, true, cx);
    }

    /// The reader moves the chart by something beside it.
    ///
    /// Args:
    ///     refit: Fit the prices anew: the interval was jumped to, not dragged to.
    pub(crate) fn move_to(&mut self, to: Span, refit: bool, cx: &mut Context<Self>) {
        self.look_at(to, 0.0, refit, cx);
    }

    fn look_at(&mut self, (from, to): Span, pad: f32, refit: bool, cx: &mut Context<Self>) {
        self.panel.update(cx, |panel, pcx| {
            panel.show_time_range(from, to, pad);
            if refit {
                panel.force_scale(panel.scale(), pcx);
            }
            pcx.notify();
        });
        self.follow_view(cx);
    }

    /// Look at the whole period, or go back to where the chart was before.
    pub(super) fn toggle_period(&mut self, cx: &mut Context<Self>) {
        let Some(ticker) = &mut self.ticker else {
            return;
        };
        let shown = ticker.shown;
        if let Some(whole) = ticker.whole.take() {
            let focus = ticker.focus.map(|focus| focus.span);
            let (span, pad) = whole.way_back(shown, focus);
            self.look_at(span, pad, true, cx);
            if let Some((center, range)) = whole.prices.filter(|_| span == whole.before) {
                self.panel
                    .update(cx, |panel, pcx| panel.set_price_window(center, range, pcx));
            }
        } else {
            let period = ticker.subject.period;
            let prices = self.panel.read(cx).price_window_by_hand();
            self.look_at(period, 0.0, true, cx);
            if let Some(ticker) = &mut self.ticker {
                ticker.whole = shown.map(|before| Whole {
                    before,
                    prices,
                    left_at: ticker.shown,
                });
            }
        }
        cx.notify();
    }

    /// Draw trades over the ticker.
    ///
    /// Args:
    ///     focus: The one in focus.
    pub(crate) fn set_ticker_trades(
        &mut self,
        trades: Vec<OverlayTrade>,
        focus: Option<TickerFocus>,
        cx: &mut Context<Self>,
    ) {
        let Some(ticker) = &mut self.ticker else {
            return;
        };
        ticker.focus = focus;
        let overlay = FrozenOverlay {
            bands: Vec::new(),
            trades,
        };
        self.panel.update(cx, |panel, pcx| {
            panel.attach_frozen_overlay(Some(Rc::new(overlay)), pcx);
        });
        self.fit_ticker(cx);
    }

    /// The chart was moved or may have been, by whomever: tell the owner, keep the geometry even,
    /// and read what suits the interval. Costs a compare when it was not, which is most of the time:
    /// this runs on every notification of the panel and every render.
    pub(super) fn follow_view(&mut self, cx: &mut Context<Self>) {
        let Some(ticker) = &mut self.ticker else {
            return;
        };
        let shown = self.panel.read(cx).shown_time_range();
        let shown = shown.map(|(from, to)| (from.round() as i64, to.round() as i64));
        let Some(shown) = shown.filter(|&shown| ticker.shown != Some(shown)) else {
            return;
        };
        ticker.shown = Some(shown);
        let owes_candles = ticker.candles_unread && ticker.reading.is_none();
        self.panel
            .update(cx, |panel, pcx| panel.keep_epoch_near(pcx));
        cx.emit(TickerEvent::Shown);
        cx.notify();
        if owes_candles {
            self.read_ticker_candles(cx);
        }
        self.feed_chart(cx);
        self.fit_ticker(cx);
    }

    /// Read what suits the interval on screen, unless it is on the chart or being read.
    fn feed_chart(&mut self, cx: &mut Context<Self>) {
        let Some(ticker) = &mut self.ticker else {
            return;
        };
        let (Some(shown), Some(candles), None) = (ticker.shown, &ticker.candles, &ticker.feeding)
        else {
            return;
        };
        let want = Want::of(shown, &ticker.subject.held, candles);
        let suits = |(fed, _): &(Fed, _)| fed.suits(&want, shown);
        if !ticker.stale && ticker.fed.as_ref().is_some_and(suits) {
            return;
        }
        ticker.stale = false;
        ticker.series += 1;
        let made = Making {
            prints: Prints::of(ticker, cx, &self.backend),
            venue: ticker.subject.venue,
            period: ticker.subject.period,
            candles: Arc::clone(candles),
            want,
            shown,
            identity: self
                .identity
                .wrapping_add(ticker.series.wrapping_mul(0x9E37_79B9_7F4A_7C15)),
        };
        ticker.feeding = Some(cx.spawn(async move |this, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            let (series, fed, unread) = executor.spawn(async move { made.make() }).await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    if let Some(ticker) = &mut this.ticker {
                        ticker.feeding = None;
                        ticker.prints_unread = unread;
                        ticker.fed = Some((fed, Rc::new(series)));
                    }
                    this.draw_fed(cx);
                    this.follow_view(cx);
                    // The view may have gone elsewhere meanwhile.
                    this.feed_chart(cx);
                });
            });
        }));
    }

    /// Put what was read on the chart.
    fn draw_fed(&mut self, cx: &mut Context<Self>) {
        let Some((_, series)) = self.ticker.as_ref().and_then(|ticker| ticker.fed.clone()) else {
            return;
        };
        let view = self.drawn_candles(self.candles_followed);
        self.panel.update(cx, |panel, pcx| {
            panel.set_candle_view(Some(view), pcx);
            panel.attach_trade_replay(Some(series), pcx);
        });
        self.fit_ticker(cx);
        cx.notify();
    }

    /// Keep the candles on screen and the trade in focus on the plot. The chart fits its prices to
    /// the prints alone where it has any, and a ticker has them in stretches.
    fn fit_ticker(&mut self, cx: &mut Context<Self>) {
        let Some(ticker) = &mut self.ticker else {
            return;
        };
        let (Some(shown), Some((fed, series))) = (ticker.shown, &ticker.fed) else {
            return;
        };
        let rows = feed::rows_in(&series.candles, fed.of.tf_ms, shown);
        ticker.has_candles = !rows.is_empty();
        ticker.has_prints = !series.covered.clip(&Coverage::one(shown)).is_empty();
        let fit = (rows.iter().map(|row| (row.low, row.high)))
            .chain(ticker.focus.map(|focus| focus.prices))
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
        if ticker.fit == fit {
            return;
        }
        ticker.fit = fit;
        self.panel.update(cx, |panel, pcx| {
            panel.attach_frozen_orders(None, fit, pcx);
        });
        cx.notify();
    }
}

/// The held prints of a ticker.
#[derive(Clone)]
struct Prints {
    exchange_key: Arc<str>,
    market: Arc<str>,
    /// What a contract of the market is worth: as the core says, and with what the market's own tapes
    /// add. That may read them all, so it is asked once for a subject.
    value: TickValue,
    worth: Arc<OnceLock<TickValue>>,
}

impl Prints {
    fn of(ticker: &Ticker, cx: &App, backend: &Entity<Backend>) -> Self {
        Self {
            exchange_key: Arc::clone(&ticker.subject.exchange_key),
            market: Arc::clone(&ticker.subject.market),
            value: ticker.subject.told(cx, backend),
            worth: Arc::clone(&ticker.worth),
        }
    }

    /// Those of some held stretches; `None` when they did not come. Blocks: off the UI thread only.
    fn over(&self, stretches: &Coverage) -> Option<TickAnswer> {
        let (exchange_key, market) = (&self.exchange_key, &self.market);
        // What a core says by now goes before what was found without it.
        let found = self.worth.get().filter(|_| !units::tells_all(self.value));
        let worth = match found {
            Some(&worth) => worth,
            None => {
                let worth = worth_of(exchange_key, market, self.value).ok()?;
                // Whichever read found it first: they are told the same.
                let _ = self.worth.set(worth);
                worth
            }
        };
        prints_over(exchange_key, market, stretches, worth).ok()
    }
}

/// One read for the chart.
struct Making {
    prints: Prints,
    venue: Option<Venue>,
    period: Span,
    candles: Arc<PeriodCandles>,
    want: Want,
    shown: Span,
    identity: u64,
}

impl Making {
    /// Read the prints and lay out the candles. Blocks: off the UI thread only.
    ///
    /// Returns:
    ///     The rows, what they are, and whether the prints asked for did not come.
    fn make(self) -> (TradeReplaySeries, Fed, bool) {
        let read = match self.want.prints.is_empty() {
            true => Some(TickAnswer::default()),
            false => self.prints.over(&self.want.prints),
        };
        let unread = read.is_none();
        let TickAnswer { ticks, sized, .. } = read.unwrap_or_default();
        // Where the prints did not come the candles stand.
        let covered = if ticks.is_empty() {
            Coverage::none()
        } else {
            self.want.prints.clone()
        };
        let tf_ms = self.want.tf_ms;
        let candles = feed::clear_of(self.candles.beside(tf_ms, &covered), tf_ms, &covered);
        // Contracts nobody told the worth of are drawn, and no volume is stated of them.
        let side_slots = match sized {
            true => side_slots_of_ticks(&ticks),
            false => Vec::new(),
        };
        let (from, to) = self.shown;
        let (ticks, thinning) = fit_for_chart(ticks, from, to, TICK_BUDGET);
        let fed = Fed {
            of: self.want,
            thinned: thinning != TickThinning::Raw,
        };
        let (from_ms, to_ms) = self.period;
        let series = TradeReplaySeries {
            source: if ticks.is_empty() {
                TradeReplaySource::Klines1m
            } else {
                TradeReplaySource::Ticks
            },
            venue: self.venue,
            window: ReplayWindow::symmetric(from_ms, to_ms, 0, i64::MAX),
            tf_ms,
            candles,
            ticks,
            identity: self.identity,
            tick_status: TickStatus::Served,
            thinning,
            partial: covered.is_split(),
            side_slots,
            covered,
        };
        (series, fed, unread)
    }
}

#[cfg(test)]
mod tests;
