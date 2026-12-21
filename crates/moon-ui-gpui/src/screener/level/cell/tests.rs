//! A cell on its own: when it repaints, what it keeps, and what it opens.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use moon_core::config::ChartTheme;
use moon_core::config::auto_figures::{AutoFiguresCfg, TfId};
use moon_core::feed::ExchangeId;
use moon_core::market::ChartCandle;
use moon_core::market::mini_bars::MarketRows;
use moon_core::market::{MarketDataSource, MarketStore};

use super::super::load::Loaded;
use super::super::scan::TfRows;
use super::super::select::MarketId;
use super::{Asked, CellStyle, LevelCell, RETRY_MS, SHOWN_BARS, Shown, distance_text};
use crate::test_locale;

const M5: i64 = 300_000;
/// 2024-01-01 00:00 UTC.
const T0: i64 = 1_704_067_200_000;

fn shown(market: &str, tf: TfId) -> Shown {
    Shown {
        id: MarketId::new(ExchangeId { code: 4, dex: 0 }, market.into()),
        core: 1,
        coin: market.to_string().into(),
        venue: "Binance Futures".into(),
        brand: None,
        tf,
    }
}

fn rows(tf: TfId) -> Arc<TfRows> {
    Arc::new(TfRows::new(&AutoFiguresCfg::shipped_level_grid(), tf))
}

/// `n` five-minute bars read at the end of the last one.
fn loaded(n: i64) -> Loaded {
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

/// The coins a test's cell opened.
type Opened = Rc<RefCell<Vec<String>>>;

/// A cell showing SOL on five minutes, and how often it asked to be repainted.
fn cell(cx: &mut VisualTestContext) -> (Entity<LevelCell>, Rc<RefCell<usize>>, Opened) {
    let opened = Opened::default();
    let open = {
        let opened = opened.clone();
        Rc::new(move |(_, market): (_, String), _: &mut gpui::App| opened.borrow_mut().push(market))
    };
    let style = Rc::new(CellStyle {
        theme: ChartTheme::default(),
        figures: AutoFiguresCfg::shipped_level_grid(),
        volume_bars: true,
        logos_ready: false,
        locale: "en".into(),
    });
    let source = MarketDataSource::new(MarketStore::shared(0.0));
    let cell = cx.update(|_, cx| {
        cx.new(|_| LevelCell::new(open, source, style, rows(TfId::M5), Asked::default()))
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
    (cell, repaints, opened)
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

/// A coin counts as asked about once a read has happened, not when it is put in the cell: a read
/// that did not happen, or was dropped for another coin, asked nothing and leaves it to the next.
/// From then on neither the cell nor another one of the page asks again.
///
/// Breakage: marking it early — a coin put in while its exchange is still connecting would keep
/// bars without bodies for as long as the window is open.
#[gpui::test]
fn a_coin_is_asked_about_by_a_read_that_happened(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    let cx = cx.add_empty_window();
    let (cell, _, _) = cell(cx);
    cx.update(|_, cx| {
        cell.update(cx, |cell, cx| {
            cell.take(None, T0, cx);
            assert!(cell.asked.borrow().is_empty());
            assert_eq!(cell.due_ms, T0 + RETRY_MS);
            cell.show(Some(shown("DOGE", TfId::M5)), cell.rows.clone(), cx);
            cell.take(Some(loaded(10)), T0, cx);
            assert!(
                cell.due_ms > T0 + M5,
                "the next read waits for the bar to close"
            );
            let asked = cell.asked.borrow();
            assert_eq!(asked.len(), 1);
            assert!(asked.contains(&(shown("DOGE", TfId::M5).id, TfId::M5)));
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
            assert!(fresh.shown() > SHOWN_BARS && fresh.right() > 0.0);
            cell.take(Some(loaded(201)), T0, cx);
            assert_eq!(cell.view, fresh);
            let back = cell.view.pan(60.0, 201.0);
            cell.look(back, cx);
            cell.take(Some(loaded(203)), T0, cx);
            assert_eq!(cell.view.right(), back.right() - 2.0);
            assert_eq!(cell.view.shown(), back.shown());
            cell.show(Some(shown("DOGE", TfId::M5)), cell.rows.clone(), cx);
            assert!(
                cell.loaded.bars.bars.is_empty(),
                "SOL's bars under DOGE's name"
            );
            cell.take(Some(loaded(200)), T0, cx);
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
            cell.rest();
            assert!(cell.loading.is_none() && cell.press.is_none());
        });
    });
    *repaints.borrow_mut() = 0;
    cx.run_until_parked();
    assert_eq!(*repaints.borrow(), 0, "the dropped read must not land");
}

/// A ranking puts DOGE into the cell while the button is held on SOL: SOL opens.
#[gpui::test]
fn a_release_opens_the_coin_that_was_pressed(cx: &mut TestAppContext) {
    let _locale = test_locale::force("en");
    let cx = cx.add_empty_window();
    let (cell, _, opened) = cell(cx);
    cx.update(|_, cx| {
        cell.update(cx, |cell, cx| {
            cell.press_down(&gpui::MouseDownEvent::default());
            cell.show(Some(shown("DOGE", TfId::M5)), cell.rows.clone(), cx);
            cell.press_up(cx);
            // A release without a press of its own opens nothing.
            cell.press_up(cx);
        });
    });
    assert_eq!(opened.take(), ["SOL"]);
}

/// The distance is a size: which side the level is on is on the chart.
#[test]
fn the_distance_is_printed_without_a_sign() {
    let _locale = test_locale::force("en");
    assert_eq!(
        distance_text((-0.42, Some(-1.337))).as_deref(),
        Some("0.42% · 1.34 ATR")
    );
    assert_eq!(distance_text((0.0, None)).as_deref(), Some("0.00%"));
    assert_eq!(distance_text((f64::NAN, None)), None);
}
