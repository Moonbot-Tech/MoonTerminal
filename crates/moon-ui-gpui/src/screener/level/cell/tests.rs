//! A cell on its own: when it repaints, what it keeps, and what it opens.
//!
//! The stand — [`cell`] over a [`Desk`] in place of the terminal — also serves the tests of its
//! header, of its tools and of pointing at its lines.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, TestAppContext,
    VisualTestContext, Window, div, px, size,
};
use moon_chart::auto_figures::scan::{ScanResult, Sought};
use moon_core::config::auto_figures::TfId;
use moon_core::config::{ChartTheme, RulerDrag, WindowLayout};
use moon_core::feed::ExchangeId;
use moon_core::figures::tools::HLine;
use moon_core::figures::{DrawStyle, Figure, FigureKind, Grab, drag_figure};
use moon_core::market::ChartCandle;
use moon_core::market::mini_bars::MarketRows;
use moon_core::market::{MarketDataSource, MarketStore};
use moon_core::session::CoreId;

use super::super::armed::Armed;
use super::super::host::{AlertLine, CellHost};
use super::super::load::Loaded;
use super::super::scan::TfRows;
use super::super::select::MarketId;
use super::{CLOSE_LAG_MS, CellPlace, CellStyle, LevelCell, OWED_MS, RETRY_MS, Shown};
use crate::test_locale;

const M5: i64 = 300_000;
/// 2024-01-01 00:00 UTC.
pub(super) const T0: i64 = 1_704_067_200_000;

/// A grid cell with the public caption of a directory exchange.
pub(super) fn shown(market: &str, tf: TfId) -> Shown {
    Shown {
        id: MarketId::new(ExchangeId { code: 4, dex: 0 }, market.into()),
        core: 1,
        coin: market.to_string().into(),
        venue: "Binance Futures".into(),
        private_venue: false,
        brand: None,
        tf,
    }
}

fn rows(tf: TfId) -> Arc<TfRows> {
    looking_for(tf, None)
}

fn looking_for(tf: TfId, event: Option<Sought>) -> Arc<TfRows> {
    let figures = WindowLayout::default().picking_figures();
    Arc::new(TfRows::new(&figures, tf, event))
}

/// `n` five-minute bars read at the end of the last one.
pub(super) fn loaded(n: i64) -> Loaded {
    let real = (0..n)
        .map(|i| ChartCandle {
            t_open_ms: (T0 + i * M5) as f64,
            open: 100.0,
            high: 101.0,
            low: 99.0,
            close: 100.5,
            volume: 1.0,
            quote_volume: 1.0,
        })
        .collect();
    let read = MarketRows {
        real,
        ..MarketRows::default()
    };
    Loaded {
        bars: read.bars(&read.base(), M5, T0, T0 + n * M5 - 1),
        ..Loaded::default()
    }
}

/// The terminal of a test: what a cell opened and set, and whether its core is there.
#[derive(Default)]
pub(super) struct Desk {
    pub(super) opened: RefCell<Vec<String>>,
    /// The timeframe the last of them was opened on.
    opened_on: Cell<Option<TfId>>,
    /// The alerts by market.
    pub(super) alerts: RefCell<Vec<(String, AlertLine)>>,
    rev: Cell<u64>,
    /// How often the alert lines were read.
    pub(super) reads: Cell<usize>,
    pub(super) core_ready: Cell<bool>,
    /// How often the core was told a line had moved.
    pub(super) moves: Cell<usize>,
}

impl Desk {
    /// Any figure of any market changed.
    pub(super) fn bump(&self) {
        self.rev.set(self.rev.get() + 1);
    }

    /// The prices alerts stand at on `market`.
    pub(super) fn prices(&self, market: &str) -> Vec<f64> {
        let alerts = self.alerts.borrow();
        let on = alerts.iter().filter(|(on, _)| on == market);
        on.filter_map(|(_, line)| match &line.figure.kind {
            FigureKind::HLine(at) => Some(at.price),
            _ => None,
        })
        .collect()
    }
}

impl CellHost for Rc<Desk> {
    fn open(&self, _: CoreId, market: String, tf: TfId, _: &mut App) {
        self.opened.borrow_mut().push(market);
        self.opened_on.set(Some(tf));
    }

    fn figures_rev(&self, _: &App) -> u64 {
        self.rev.get()
    }

    fn alert_lines(&self, id: &MarketId, _: &App) -> Vec<AlertLine> {
        self.reads.set(self.reads.get() + 1);
        let alerts = self.alerts.borrow();
        let on = alerts.iter().filter(|(on, _)| *on == id.market);
        on.map(|(_, line)| line.clone()).collect()
    }

    fn can_command(&self, _: CoreId, _: &App) -> bool {
        self.core_ready.get()
    }

    fn place_alert(&self, core: CoreId, market: &str, price: f64, _: &mut App) {
        if !self.core_ready.get() {
            return;
        }
        self.bump();
        let line = FigureKind::HLine(HLine { price });
        let mut figure = Figure::new(line, DrawStyle::default(), 0.0);
        (figure.id, figure.alert) = (self.rev.get(), true);
        figure.alert_state = moon_core::figures::AlertState::Sent;
        let line = AlertLine { core, figure };
        self.alerts.borrow_mut().push((market.to_string(), line));
    }

    fn move_alert(&self, line: &AlertLine, market: &str, (ms, price): (f64, f64), _: &mut App) {
        self.bump();
        self.moves.set(self.moves.get() + 1);
        for (on, held) in self.alerts.borrow_mut().iter_mut() {
            if on == market && held.figure.id == line.figure.id {
                drag_figure(&mut held.figure, Grab::Body, ms, price);
            }
        }
    }

    fn remove_alert(&self, line: &AlertLine, market: &str, _: &mut App) {
        self.bump();
        let kept = |(on, held): &(String, AlertLine)| on != market || held != line;
        self.alerts.borrow_mut().retain(kept);
    }
}

/// A cell of the grid showing SOL on five minutes, and how often it asked to be repainted.
pub(super) fn cell(
    cx: &mut VisualTestContext,
) -> (Entity<LevelCell>, Rc<RefCell<usize>>, Rc<Desk>) {
    cell_on(CellPlace::Grid, cx)
}

/// The same cell standing in `place`.
pub(super) fn cell_on(
    place: CellPlace,
    cx: &mut VisualTestContext,
) -> (Entity<LevelCell>, Rc<RefCell<usize>>, Rc<Desk>) {
    let desk = Rc::new(Desk::default());
    desk.core_ready.set(true);
    let host: Rc<dyn CellHost> = Rc::new(desk.clone());
    let style = Rc::new(CellStyle {
        theme: ChartTheme::default(),
        figures: WindowLayout::default().picking_figures(),
        volume_bars: true,
        ruler_drag: RulerDrag::Shift,
        logos_ready: false,
        locale: "en".into(),
    });
    let source = MarketDataSource::new(MarketStore::shared(0.0));
    let cell = cx.update(|_, cx| {
        let page = cx.focus_handle();
        let armed = cx.new(|_| Armed::new(page));
        let rows = rows(TfId::M5);
        cx.new(|cx| LevelCell::new(place, host, armed, source, style, rows, cx))
    });
    cx.update(|_, cx| {
        cell.update(cx, |cell, cx| {
            cell.show(Some(shown("SOL", TfId::M5)), rows(TfId::M5), cx);
        });
    });
    let repaints = Rc::new(RefCell::new(0));
    cx.update(|_, cx| {
        let repaints = repaints.clone();
        cx.observe(&cell, move |_, _| *repaints.borrow_mut() += 1)
            .detach();
    });
    cx.run_until_parked();
    *repaints.borrow_mut() = 0;
    (cell, repaints, desk)
}

/// The same bars read again repaint nothing; a new bar repaints the cell once.
///
/// Breakage: repainting on every read — each closed bar, each landed top-up of any coin.
#[gpui::test]
fn a_read_that_brought_nothing_new_repaints_nothing(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    let cx = cx.add_empty_window();
    let (cell, repaints, _) = cell(cx);
    let take = |n: i64, cx: &mut VisualTestContext| {
        cx.update(|_, cx| cell.update(cx, |cell, cx| cell.take(Some(loaded(n)), T0, cx)));
        cx.run_until_parked();
        std::mem::take(&mut *repaints.borrow_mut())
    };
    assert_eq!(take(200, cx), 1);
    assert_eq!(take(200, cx), 0);
    assert_eq!(take(201, cx), 1);
}

/// The cell asks until the service has answered: a read that did not happen, a queue without room
/// and a request that was given up leave the history owed, and the cell looks again in the
/// service's own time, not at the end of a four-hour bar. Answered, it asks no more — the quiet
/// hours of the coin that come later are not holes.
///
/// Breakage: taking the first read that happened for the answer. A grid of twenty-four that switched
/// timeframes beside open charts then kept bars without bodies until the window was reopened.
#[gpui::test]
fn a_coin_is_asked_about_until_it_is_answered(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    let cx = cx.add_empty_window();
    let (cell, _, _) = cell(cx);
    let read = |settled| {
        Some(Loaded {
            settled,
            ..loaded(10)
        })
    };
    cx.update(|_, cx| {
        cell.update(cx, |cell, cx| {
            let asks = |cell: &LevelCell| cell.job(T0).expect("a coin in the cell").ask;
            cell.take(None, T0, cx);
            assert!(asks(cell));
            assert_eq!(cell.due_ms, T0 + RETRY_MS);
            for _ in 0..3 {
                cell.take(read(false), T0, cx);
                assert!(asks(cell));
                assert_eq!(cell.due_ms, T0 + OWED_MS);
            }
            cell.take(read(true), T0, cx);
            assert!(!asks(cell));
            assert_eq!(cell.due_ms, T0 + M5 + CLOSE_LAG_MS);
            // The same coin put in again by the next ranking owes nothing; another one does.
            cell.show(Some(shown("SOL", TfId::M5)), cell.rows.clone(), cx);
            assert!(!asks(cell));
            cell.show(Some(shown("DOGE", TfId::M5)), cell.rows.clone(), cx);
            assert!(asks(cell));
        });
    });
}

/// The change in the header is over the last 24 hours at any moment between two reads, not over the
/// 24 hours before the last one: on a four-hour cell the two are hours apart.
#[test]
fn a_price_a_day_ago_moves_with_the_clock() {
    let day = 86_400_000;
    let mut read = loaded(3);
    read.day_ago = read
        .bars
        .bars
        .iter()
        .enumerate()
        .map(|(n, b)| ChartCandle {
            close: 100.0 + n as f32,
            ..*b
        })
        .collect();
    assert_eq!(read.price_a_day_ago(T0 + day + M5), Some(100.0));
    assert_eq!(read.price_a_day_ago(T0 + day + 2 * M5), Some(101.0));
}

/// Until the trader touches it the chart stays on the newest bars; once he has, a new bar leaves
/// the bars he looks at where they are. Another coin starts from the beginning.
#[gpui::test]
fn the_view_is_the_traders_once_he_moved_it(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    let cx = cx.add_empty_window();
    let (cell, _, _) = cell(cx);
    cx.update(|_, cx| {
        cell.update(cx, |cell, cx| {
            cell.take(Some(loaded(200)), T0, cx);
            let fresh = cell.view;
            assert!(
                fresh.shown() > 200.0 && fresh.right() > 0.0,
                "no level: all it has"
            );
            cell.take(Some(loaded(201)), T0, cx);
            assert!(cell.view.shown() > fresh.shown() && cell.view.right() > 0.0);
            let fresh = cell.view;
            let back = cell.view.pan(60.0, 201.0);
            cell.look(back, cx);
            cell.take(Some(loaded(203)), T0, cx);
            assert_eq!(cell.view.right(), back.right() - 2.0);
            assert_eq!(cell.view.shown(), back.shown());
            // The grid started over with the coin in the same cell.
            cell.reset_view(cx);
            assert!(cell.view.shown() > fresh.shown(), "two bars more than then");
            assert!(cell.view.right() > 0.0 && !cell.loaded.bars.bars.is_empty());
            cell.look(back, cx);
            cell.show(Some(shown("DOGE", TfId::M5)), cell.rows.clone(), cx);
            assert!(
                cell.loaded.bars.bars.is_empty(),
                "SOL's bars under DOGE's name"
            );
            cell.take(Some(loaded(201)), T0, cx);
            assert_eq!(cell.view, fresh);
        });
    });
}

/// Behind another tab a cell drops its read and its press, and does nothing until it is asked again.
#[gpui::test]
fn a_resting_cell_holds_nothing(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    let cx = cx.add_empty_window();
    let (cell, repaints, _) = cell(cx);
    cx.update(|_, cx| {
        cell.update(cx, |cell, cx| {
            cell.due_ms = 0;
            cell.pulse(cx);
            assert!(cell.loading.is_some());
            cell.rest(cx);
            assert!(cell.loading.is_none() && cell.press.is_none());
        });
    });
    *repaints.borrow_mut() = 0;
    cx.run_until_parked();
    assert_eq!(*repaints.borrow(), 0, "the dropped read must not land");
}

/// A ranking puts DOGE into the cell while the button is held on SOL: SOL opens, on the timeframe it
/// was shown on.
#[gpui::test]
fn a_release_opens_the_coin_that_was_pressed(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    let cx = cx.add_empty_window();
    let (cell, _, desk) = cell(cx);
    cx.update(|_, cx| {
        cell.update(cx, |cell, cx| {
            cell.press_down(&gpui::MouseDownEvent::default(), cx);
            cell.show(Some(shown("DOGE", TfId::H4)), cell.rows.clone(), cx);
            cell.press_up(cx);
            // A release without a press of its own opens nothing.
            cell.press_up(cx);
        });
    });
    assert_eq!(desk.opened.take(), ["SOL"]);
    assert_eq!(desk.opened_on.get(), Some(TfId::M5));
}

/// `n` bars at 100.5 under two spikes, the higher first — a later wick past a level ends it — then one
/// that closes above the lower and near the higher, with the lines found on them.
pub(super) fn near_levels(n: usize) -> Loaded {
    let mut read = loaded(n as i64);
    let mut real: Vec<ChartCandle> = read.bars.bars.to_vec();
    (real[n - 61].high, real[n - 31].high) = (106.2, 105.0);
    (real[n - 1].close, real[n - 1].high) = (106.0, 106.1);
    let rows = MarketRows {
        real,
        ..MarketRows::default()
    };
    let now_ms = T0 + n as i64 * M5;
    let mut result = ScanResult::default();
    looking_for(TfId::M5, Some(Sought::Breakout)).scan(
        &rows,
        now_ms,
        (Some(106.0), None),
        None,
        &mut result,
    );
    read.lines = result.market_lines();
    read.bars = rows.bars(&rows.base(), M5, T0, now_ms - 1);
    read.price = Some(106.0);
    read
}

impl LevelCell {
    /// Cache real scanned levels with private names before the report arms the window.
    pub(in crate::screener::level) fn named_levels(
        &mut self,
        suffix: char,
        cx: &mut Context<Self>,
    ) {
        use moon_core::config::auto_figures::CaptionPart;
        let style = Rc::make_mut(&mut self.style);
        for row in &mut style.figures.rows {
            row.name = format!("LINE_{suffix}");
            row.caption.parts = vec![CaptionPart::RowName];
        }
        self.take(Some(near_levels(400)), T0, cx);
    }
}

/// The chart opens on the level the coin stands here for and keeps that width while the coin is in
/// the cell: a level that comes nearer does not zoom it. The grid laid out anew looks again.
///
/// Breakage: judging the level on every read — each closed bar may re-zoom the chart being watched.
#[gpui::test]
fn the_opening_view_is_held_while_the_coin_stays(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    let cx = cx.add_empty_window();
    let (cell, _, _) = cell(cx);
    let settled = |read: Loaded| {
        Some(Loaded {
            settled: true,
            ..read
        })
    };
    cx.update(|_, cx| {
        cell.update(cx, |cell, cx| {
            // Still without its whole history: the view follows what is known.
            cell.take(Some(loaded(400)), T0, cx);
            assert_eq!(cell.opening, 533.0);
            cell.take(settled(near_levels(400)), T0, cx);
            let opened = cell.view;
            assert_eq!(
                cell.opening, 80.0,
                "both levels are younger than the least view"
            );
            assert!(opened.shown() < 200.0);
            cell.take(settled(loaded(400)), T0, cx);
            assert_eq!(cell.view, opened);
            cell.reset_view(cx);
            assert_eq!(cell.opening, 533.0);
            assert!(cell.view.shown() > 400.0);
            cell.take(settled(near_levels(400)), T0, cx);
            assert_eq!(cell.opening, 533.0, "judged by the reset, held again");
            cell.show(Some(shown("DOGE", TfId::M5)), cell.rows.clone(), cx);
            cell.take(settled(near_levels(400)), T0, cx);
            assert_eq!(cell.opening, 80.0);
        });
    });
}

/// The preview opens on the last bars with room for where the price goes, whatever level the coin
/// stands at, and a level that is found later moves nothing.
///
/// Mutation: open the preview by the level as the grid does, and running through the rows shows every
/// coin in another zoom.
#[gpui::test]
fn the_preview_opens_on_the_last_bars(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    let cx = cx.add_empty_window();
    let (cell, _, _) = cell_on(CellPlace::Preview, cx);
    cx.update(|_, cx| {
        cell.update(cx, |cell, cx| {
            cell.take(Some(loaded(400)), T0, cx);
            let opened = cell.view;
            assert!((opened.right() / opened.shown() - 0.4).abs() < 1e-9);
            assert!((opened.shown() - opened.right() - 200.0).abs() < 1e-9);
            cell.take(Some(near_levels(400)), T0, cx);
            assert_eq!(cell.view, opened);
        });
    });
}

/// A blink belongs to the coin that has come: it runs for one cell, ends by itself, and another coin
/// in the cell, or another tab, ends it at once. After it nothing wakes the cell.
///
/// Breakage: a timer that does not ask whether anything still blinks — ten repaints a second forever.
#[gpui::test]
fn a_blink_ends_and_leaves_no_timer(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    let cx = cx.add_empty_window();
    let (cell, repaints, _) = cell(cx);
    let tick = |cx: &mut VisualTestContext| {
        cx.executor().advance_clock(crate::pulse::PULSE_TICK);
        cx.run_until_parked();
        std::mem::take(&mut *repaints.borrow_mut())
    };
    let palette = |cx: &mut VisualTestContext| cx.update(|_, cx| moon_ui::MoonPalette::active(cx));
    let p = palette(cx);
    let blinks = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| cell.read(cx).arrival.frame(p, gpui::px(4.0)).is_some())
    };
    assert!(!blinks(cx));
    assert_eq!(tick(cx), 0, "a still cell has no timer");
    cx.update(|_, cx| cell.update(cx, |cell, cx| cell.arrive(cx)));
    assert!(blinks(cx));
    assert!(tick(cx) > 0 && tick(cx) > 0);
    // The rhythm is told by the wall clock, which a test does not turn: the tab goes away instead.
    cx.update(|_, cx| cell.update(cx, |cell, cx| cell.rest(cx)));
    assert!(!blinks(cx));
    assert_eq!(tick(cx), 1, "the frame is taken off");
    assert_eq!(tick(cx), 0);
    cx.update(|_, cx| {
        cell.update(cx, |cell, cx| {
            cell.arrive(cx);
            cell.show(Some(shown("DOGE", TfId::M5)), cell.rows.clone(), cx);
        });
    });
    assert!(!blinks(cx), "SOL's blink around DOGE");
}

/// Another event is asked for and the coin keeps its cell: the line it stands there for is told by
/// the new event at once. The lines read next may be the ones it has — its rows kept broken lines
/// before — and a read that brings nothing new draws nothing.
#[gpui::test]
fn another_event_is_another_line_at_once(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    let cx = cx.add_empty_window();
    let (cell, _, _) = cell(cx);
    let read = near_levels(201);
    let broken = |l: &moon_chart::auto_figures::scan::MarketLine| {
        l.events
            .contains(moon_core::config::auto_figures::AutoEvent::Breakout)
    };
    assert!(read.lines.iter().any(broken), "{:?}", read.lines);
    cx.update(|_, cx| {
        cell.update(cx, |cell, cx| {
            cell.take(Some(read), T0, cx);
            let stands_for = |cell: &LevelCell| cell.near.and_then(|n| n.price(106.0, 0.0));
            assert_eq!(stands_for(cell).map(|p| p.round()), Some(106.0));
            let rows = looking_for(TfId::M5, Some(Sought::Breakout));
            cell.show(Some(shown("SOL", TfId::M5)), rows, cx);
            assert_eq!(stands_for(cell), Some(105.0));
        });
    });
}

struct Frame(Entity<LevelCell>);

impl Render for Frame {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(400.0)).h(px(300.0)).child(self.0.clone())
    }
}

/// A cell on screen with bars and levels in it, and the window it is in.
pub(super) fn on_screen(
    cx: &mut TestAppContext,
) -> (Entity<LevelCell>, Rc<Desk>, VisualTestContext) {
    cx.update(moon_ui::init);
    let empty = cx.add_empty_window();
    let (cell, _, desk) = cell(empty);
    empty.update(|_, cx| {
        cell.update(cx, |cell, cx| cell.take(Some(near_levels(400)), T0, cx));
    });
    let shown = cell.clone();
    let window = empty.open_window(size(px(900.0), px(600.0)), |_, _| Frame(shown));
    let mut cx = VisualTestContext::from_window(window.into(), empty);
    draw(&mut cx);
    (cell, desk, cx)
}

pub(super) fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
}
