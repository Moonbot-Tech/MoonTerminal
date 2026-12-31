//! Precision and denomination must survive even when the element is too narrow to draw them.

use super::{Display, Face, Number, Reader, Unit, plot};
use gpui::{TestAppContext, VisualTestContext, Window, div, prelude::*, px, size};
use moon_core::{
    config::presets::library::{CoinPeriod, Figure, Tile},
    db::QuoteCurrency,
};
use moon_ui::MoonPalette;
use rust_i18n::t;
use std::time::Duration;

impl Face {
    /// Paint settled report ratios and a public coin change without starting a reader.
    pub(crate) fn ratio_fixture(second: bool, cx: &gpui::App) -> gpui::AnyElement {
        use moon_core::config::presets::library::{ReportMetric, TilePeriod};
        let report = |metric| Figure::Report {
            metric,
            period: TilePeriod::Days7,
        };
        let figures = [
            (
                report(ReportMetric::WinRate),
                Unit::Percent,
                if second { 91.5 } else { 4.5 },
            ),
            (
                report(ReportMetric::ProfitFactor),
                Unit::Ratio,
                if second { 12.63 } else { 0.32 },
            ),
            (
                Figure::CoinChange {
                    coin: "XALPHA".into(),
                    period: CoinPeriod::Hour1,
                },
                Unit::Percent,
                6.75,
            ),
        ];
        let mut row = moon_ui::h_flex();
        for (i, (figure, unit, value)) in figures.into_iter().enumerate() {
            let tile = Tile {
                figure,
                ..Default::default()
            };
            for card in [None, Some(230.)] {
                let display = Display {
                    number: Some(Number::new(value, unit).unwrap()),
                    detail: String::new(),
                    points: Some(vec![Some(1.), Some(value), Some(5.)]),
                };
                let id = format!("ratio-{i}-{}", card.is_some());
                row = row.child(div().w(px(230.)).h(px(140.)).child(display.draw(
                    id.into(),
                    &tile,
                    card,
                    cx,
                )));
            }
        }
        row.into_any_element()
    }
}

/// Use the actual container layout, without a database read or any fabricated market activity.
struct Example(Option<f64>);

impl Render for Example {
    /// Alternate between a reported loss and its unavailable state.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tile = Tile::default();
        let display = Display {
            number: self
                .0
                .map(|amount| Number::new(amount, Unit::Money(QuoteCurrency::usdt())).unwrap()),
            detail: if self.0.is_some() {
                t!("orders.all_cores").to_string()
            } else {
                t!("own_button.offline").to_string()
            },
            points: self.0.map(|amount| vec![Some(-2.), Some(amount)]),
        };
        div()
            .w(px(120.))
            .h(px(60.))
            .debug_selector(|| "own-minimum".into())
            .child(display.draw("min-tile".into(), &tile, None, cx))
    }
}

/// The complete amount may be visible only in this tooltip. It must not outlive the reading.
#[test]
fn open_amount_tooltip_replaces_the_old_amount_with_the_gap() {
    use crate::test_support::fixtures;
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::open_amount_tooltip_replaces_the_old_amount_with_the_gap"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _en = crate::test_locale::force("en");
                let mut app = fixtures::visual_app();
                let window = app.open_window(size(px(520.), px(240.)), |_, _| {
                    Example(Some(-1234567890123456.))
                });
                let mut v = VisualTestContext::from_window(window.into(), &app);
                let draw = |v: &mut VisualTestContext| {
                    v.update(|w, c| {
                        w.refresh();
                        let _ = w.draw(c);
                    })
                };
                draw(&mut v);
                let at = v.debug_bounds("tile-value").unwrap().center();
                v.simulate_mouse_move(at, None, gpui::Modifiers::none());
                draw(&mut v);
                app.executor().advance_clock(Duration::from_millis(900));
                draw(&mut v);
                let old = "value-tooltip:Profit · -1234567890123456.00 USDT · All cores";
                assert!(v.debug_bounds(old).is_some());
                window
                    .update(&mut app, |view, _, cx| {
                        view.0 = None;
                        cx.notify();
                    })
                    .unwrap();
                draw(&mut v);
                assert!(v.debug_bounds(old).is_none());
                assert!(
                    v.debug_bounds("value-tooltip:Profit · — · No connection")
                        .is_some()
                );
                app.quit();
            });
        },
    );
}

/// A full gallery slot gives the amount its own hierarchy without stretching a short series.
struct Gallery;

impl Render for Gallery {
    /// Use a real amount and a separate unit on a 224-pixel column.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let display = Display {
            number: Number::new(1.25, Unit::Money(QuoteCurrency::usdt())).ok(),
            detail: t!("orders.all_cores").to_string(),
            points: Some(vec![Some(-2.), Some(1.25)]),
        };
        div()
            .w(px(224.))
            .h(px(160.))
            .debug_selector(|| "gallery".into())
            .child(display.draw("gallery-tile".into(), &Tile::default(), None, cx))
    }
}

/// Check rendered baselines and insets, including the line cap in a tall slot.
#[test]
fn wide_tile_separates_the_unit_and_caps_its_plot() {
    crate::test_support::fixtures::on_visual_stack(|| {
        let mut app = crate::test_support::fixtures::visual_app();
        let handle = app.open_window(size(px(520.), px(400.)), |_, _| Gallery);
        let mut v = VisualTestContext::from_window(handle.into(), &app);
        for zoom in [1., 2.] {
            v.update(|w, c| w.set_content_zoom(zoom, c));
            v.simulate_frame();
            let slot = v.debug_bounds("gallery").unwrap();
            let title = v.debug_bounds("tile-title").unwrap();
            assert_eq!(title.left() - slot.left(), px(12.));
            assert_eq!(title.top() - slot.top(), px(10.));
            let n = v.debug_bounds("tile-digits").unwrap();
            let unit = v.debug_bounds("tile-unit").unwrap();
            assert!(n.size.height >= px(24.) && unit.size.height <= px(16.));
            assert!(n.right() < unit.left() && unit.right() <= title.right());
            let detail = v.debug_bounds("tile-detail").unwrap();
            let plot = v.debug_bounds("tile-plot").unwrap();
            assert!(title.bottom() <= n.top() && n.bottom() <= detail.top());
            assert_eq!(plot.top() - detail.bottom(), px(5.));
            assert_eq!(plot.size.height, px(34.));
        }
        app.quit();
    });
}

/// The real 120 by 60 minimum must leave the same three baselines with or without a series.
#[test]
fn minimum_tile_keeps_its_caption_amount_and_reason_on_the_same_rows() {
    crate::test_support::fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::minimum_tile_keeps_its_caption_amount_and_reason_on_the_same_rows"
        ),
        || {
            crate::test_support::fixtures::on_visual_stack(|| {
                let mut app = crate::test_support::fixtures::visual_app();
                let window = app.open_window(size(px(320.), px(180.)), |_, _| Example(None));
                let mut v = VisualTestContext::from_window(window.into(), &app);
                for mode in [
                    moon_core::config::UiThemeMode::Light,
                    moon_core::config::UiThemeMode::Dark,
                ] {
                    v.update(|w, cx| {
                        moon_ui::MoonTheme::install_config(
                            crate::startup::moon_theme_config_for_presentation(mode, 2.),
                            cx,
                        );
                        w.set_content_zoom(2., cx);
                    });
                    for lang in moon_core::config::Language::ALL {
                        rust_i18n::set_locale(lang.code());
                        let mut before = None;
                        for measured in [Some(-1.25), Some(-1234567890123456.), None] {
                            window
                                .update(&mut app, |example, _, cx| {
                                    example.0 = measured;
                                    cx.notify();
                                })
                                .unwrap();
                            v.simulate_frame();
                            let outer = v.debug_bounds("own-minimum").unwrap();
                            let rows = ["tile-title", "tile-value", "tile-detail"]
                                .map(|id| v.debug_bounds(id).unwrap());
                            for row in rows {
                                assert!(
                                    !row.is_empty() && outer.intersect(&row) == row,
                                    "{row:?} outside {outer:?}"
                                );
                            }
                            assert!(
                                rows[0].bottom() <= rows[1].top()
                                    && rows[1].bottom() <= rows[2].top()
                            );
                            v.update(|w, cx| {
                                let text = measured.map_or_else(
                                    || "—".to_owned(),
                                    |value| format!("{value:.2} USDT"),
                                );
                                let line = plot::fitting_line(
                                    &text,
                                    measured.is_some(),
                                    0,
                                    rows[1].size,
                                    w,
                                    cx,
                                );
                                let narrow = measured.is_some_and(|n| n < -100.);
                                assert_eq!(line.is_none(), narrow, "{text} at {lang:?}");
                                if let Some(line) = line {
                                    assert!(line.width() <= rows[1].size.width);
                                    assert!(line.ascent + line.descent <= rows[1].size.height);
                                    assert_eq!(line.text.as_ref(), text.as_str());
                                }
                                let phrase = if measured.is_some() {
                                    t!("orders.all_cores")
                                } else {
                                    t!("own_button.offline")
                                };
                                let detail = plot::detail_line(
                                    &phrase,
                                    narrow,
                                    0,
                                    rows[2].size.width,
                                    w,
                                    cx,
                                );
                                assert!(
                                    detail.width() <= rows[2].size.width
                                        && detail.ascent + detail.descent <= rows[2].size.height,
                                    "{lang:?}: {} at {:?}",
                                    detail.text,
                                    rows[2]
                                );
                                if narrow {
                                    assert_eq!(
                                        detail.text.as_ref(),
                                        t!("editor.tile.narrow").as_ref()
                                    );
                                }
                            });
                            if let Some(full) = before {
                                assert_eq!(rows, full);
                            }
                            before = Some(rows);
                        }
                    }
                }
            });
        },
    );
}

/// MANUAL membership can leave a gap. A deliberate rail selection instead narrows the request.
#[test]
fn live_and_report_explain_the_same_partial_explicit_scope() {
    use crate::test_support::fixtures;
    use moon_core::config::{
        WorkspaceMembership, WorkspaceMode, presets::sections::blocks::TableCores,
    };
    fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::live_and_report_explain_the_same_partial_explicit_scope"
        ),
        2,
        |backend, app| {
            let _en = crate::test_locale::force("en");
            backend.update(app, |b, _| {
                b.opening_group_windows.insert("UNIT_01".into());
                *b.session.store_mut() = fixtures::core_store(2, 0, 0, 0, 0);
                b.config.servers[1].workspace_membership = WorkspaceMembership::AutoOnly;
                let wallet = &mut b.session.store_mut().core_mut(1).unwrap().assets.global;
                wallet.usd_rate_known = true;
                wallet.free_usdt = 37.;
            });
            for figure in [Figure::FreeBalance, Tile::default().figure] {
                let face = Face {
                    id: "partial".into(),
                    backend: backend.clone(),
                    group: "UNIT_01".into(),
                    tile: Tile {
                        figure,
                        cores: TableCores::Uids(vec![1, 2]),
                        ..Default::default()
                    },
                    card: None,
                };
                let reader = app.new(|cx| Reader::new(face, None, cx));
                let display = &reader.read(app).display;
                if let Some(number) = display.number {
                    assert_eq!(number.value, 37.);
                }
                assert!(
                    display.detail.contains("CORE_A") && !display.detail.contains("CORE_B"),
                    "{}",
                    display.detail
                );
                assert!(display.detail.contains("1/2"), "{}", display.detail);
                backend.update(app, |b, c| {
                    assert!(b.set_workspace_mode("UNIT_01", WorkspaceMode::AutoTrading, c));
                    b.select_auto_workspace_core("UNIT_01", Some(1), c);
                });
                reader.update(app, Reader::refresh);
                let detail = &reader.read(app).display.detail;
                assert!(
                    detail.contains("CORE_A") && !detail.contains("CORE_B"),
                    "{detail}"
                );
                assert!(!detail.contains("1/2"), "{detail}");
                backend.update(app, |b, c| {
                    assert!(b.set_workspace_mode("UNIT_01", WorkspaceMode::Classic, c));
                });
            }
        },
    );
}

/// Orders can publish a replacement mark before the next shared sample tick.
#[test]
fn open_pnl_refreshes_on_the_orders_table_publication() {
    use crate::test_support::fixtures;
    use moon_core::feed::FeedMsg;
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::open_pnl_refreshes_on_the_orders_table_publication"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend_with_cores(1, cx));
                backend.update(&mut app, |b, _| {
                    b.opening_group_windows.insert("UNIT_01".into());
                    *b.session.store_mut() = fixtures::core_store(1, 0, 0, 0, 0);
                    b.session
                        .store_mut()
                        .core_mut(1)
                        .unwrap()
                        .apply(FeedMsg::OrdersConfirmed);
                });
                let publish = |app: &mut TestAppContext, price| {
                    backend.update(app, |b, cx| {
                        let mut row = fixtures::order_row(0, &[]);
                        row.emulator = false;
                        row.price = price;
                        b.session
                            .store_mut()
                            .core_mut(1)
                            .unwrap()
                            .apply(FeedMsg::Orders(vec![row].into()));
                        cx.notify();
                    })
                };
                publish(&mut app, 13.);
                let reader = app.update(|app| {
                    app.new(|cx| {
                        Reader::new(
                            Face {
                                id: "mark".into(),
                                backend: backend.clone(),
                                group: "UNIT_01".into(),
                                tile: Tile {
                                    figure: Figure::OpenPnl,
                                    ..Default::default()
                                },
                                card: None,
                            },
                            None,
                            cx,
                        )
                    })
                });
                assert_eq!(
                    reader.read_with(&app, |r, _| r.display.number.unwrap().value),
                    3.
                );
                publish(&mut app, 8.);
                app.run_until_parked();
                assert_eq!(
                    reader.read_with(&app, |r, _| r.display.number.unwrap().value),
                    -2.
                );
                app.quit();
            });
        },
    );
}

/// Scrolling clips the thumbnail but leaves its layout mounted in the library.
struct Viewport {
    face: Face,
    top: f32,
}

impl Render for Viewport {
    /// Keep a full-width card in the tree while moving it through a shorter viewport.
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .w(px(150.))
            .h(px(100.))
            .overflow_hidden()
            .child(
                div()
                    .absolute()
                    .top(px(self.top))
                    .w_full()
                    .child(self.face.clone()),
            )
    }
}

/// No initial read, clock or outstanding query should survive wholly outside the clip.
#[test]
fn a_clipped_library_card_neither_starts_nor_keeps_a_reader() {
    use crate::test_support::fixtures;
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::a_clipped_library_card_neither_starts_nor_keeps_a_reader"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend_with_cores(1, cx));
                let face = Face {
                    id: "clipped".into(),
                    backend,
                    group: "UNIT_01".into(),
                    tile: Tile {
                        figure: Figure::FreeBalance,
                        ..Default::default()
                    },
                    card: Some(150.),
                };
                let window = app.open_window(size(px(320.), px(240.)), |_, _| Viewport {
                    face,
                    top: 110.,
                });
                let mut v = VisualTestContext::from_window(window.into(), &app);
                for (top, visible) in [
                    (110., false),
                    (90., true),
                    (-180., false),
                    (0., true),
                    (100., false),
                ] {
                    window
                        .update(&mut app, |view, _, cx| {
                            view.top = top;
                            cx.notify();
                        })
                        .unwrap();
                    v.simulate_frame();
                    app.run_until_parked();
                    let active = app.update(|cx| {
                        cx.try_global::<super::Ticks>()
                            .and_then(|ticks| ticks.0.upgrade())
                            .is_some()
                    });
                    assert_eq!(active, visible, "top {top}");
                }
                app.quit();
            });
        },
    );
}

/// A feed burst does not repaint either face. A shared tick publishes a changed reading,
/// including loss of coverage, and the final subscriber releases the single timer.
#[test]
fn clock_is_shared_and_notifies_only_for_changed_displayed_readings() {
    use crate::test_support::fixtures;
    use moon_core::feed::{ConnStatus, FeedMsg};
    use std::{cell::Cell, rc::Rc};
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::clock_is_shared_and_notifies_only_for_changed_displayed_readings"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _en = crate::test_locale::force("en");
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend_with_cores(3, cx));
                backend.update(&mut app, |b, _| {
                    b.opening_group_windows.insert("UNIT_01".into());
                    *b.session.store_mut() = fixtures::core_store(3, 0, 0, 0, 0);
                    for id in 1..=3 {
                        let wallet = &mut b.session.store_mut().core_mut(id).unwrap().assets.global;
                        wallet.usd_rate_known = true;
                        wallet.free_usdt = 10.;
                    }
                });
                let make = |card| {
                    app.update(|cx| {
                        let face = Face {
                            id: "reader".into(),
                            backend: backend.clone(),
                            group: "UNIT_01".into(),
                            tile: Tile {
                                figure: Figure::FreeBalance,
                                ..Default::default()
                            },
                            card,
                        };
                        cx.new(|cx| Reader::new(face, None, cx))
                    })
                };
                let dock = make(None);
                let card = make(Some(110.));
                let clock = app.update(|cx| {
                    assert_eq!(dock.read(cx)._clock, card.read(cx)._clock);
                    assert_eq!(dock.read(cx).display.number.unwrap().value, 30.);
                    dock.read(cx)._clock.downgrade()
                });
                let changes = Rc::new(Cell::new(0));
                let subscriptions = [&dock, &card].map(|reader| {
                    let count = changes.clone();
                    app.update(|cx| cx.observe(reader, move |_, _| count.set(count.get() + 1)))
                });
                app.run_until_parked();
                let tick = |app: &TestAppContext| {
                    app.executor().advance_clock(Duration::from_secs(1));
                    app.run_until_parked();
                };
                for _ in 0..10 {
                    backend.update(&mut app, |_, c| c.notify());
                }
                tick(&app);
                assert_eq!(changes.get(), 0);
                backend.update(&mut app, |b, c| {
                    b.session
                        .store_mut()
                        .core_mut(3)
                        .unwrap()
                        .apply(FeedMsg::Status(ConnStatus::Disconnected));
                    c.notify();
                });
                assert_eq!(changes.get(), 0);
                tick(&app);
                assert_eq!(changes.get(), 2);
                for reader in [&dock, &card] {
                    app.update(|cx| {
                        let display = &reader.read(cx).display;
                        assert!(display.number.is_none());
                        assert!(display.detail.starts_with("Stale data"));
                    });
                }
                tick(&app);
                assert_eq!(changes.get(), 2);
                // GPUI releases the reader entities and their child clock at the end of an update.
                app.update(|_| drop((subscriptions, card, dock)));
                app.run_until_parked();
                assert!(clock.upgrade().is_none());
                app.quit();
            });
        },
    );
}

/// Only a monetary gain/loss is allowed to tint the line. A coin movement tints its number.
#[test]
fn sign_colors_do_not_turn_a_coin_line_into_money() {
    let app = crate::test_support::fixtures::visual_app();
    app.update(|cx| {
        let p = MoonPalette::active(cx);
        let coin = Figure::CoinChange {
            coin: "XALPHA".into(),
            period: CoinPeriod::Hour1,
        };
        for (value, ink) in [(0.8, p.green), (-0.2, p.red)] {
            let movement = Number::new(value, Unit::Percent).unwrap();
            let money = Number::new(value, Unit::Money(QuoteCurrency::usdt())).unwrap();
            assert_eq!(movement.colors(&coin, p), (ink, p.text_muted));
            assert_eq!(money.colors(&Figure::OpenPnl, p), (ink, ink));
            assert_eq!(
                money.colors(&Figure::FreeBalance, p),
                (p.text, p.text_muted)
            );
        }
    });
}
/// A fraction of a unit is money, not a percent. A coin movement is signed even on a grey line.
#[test]
fn whole_text_keeps_monetary_units_and_signed_percentages() {
    let amount = Number::new(1.25, Unit::Money(QuoteCurrency::usdt())).unwrap();
    assert_eq!(amount.text(&Figure::OpenPnl), "+1.25 USDT");
    assert_eq!(amount.text(&Figure::FreeBalance), "1.25 USDT");
    let coin = Figure::CoinChange {
        coin: "XALPHA".into(),
        period: CoinPeriod::Hours24,
    };
    let movement = Number::new(0.5, Unit::Percent).unwrap();
    assert_eq!(movement.text(&coin), "+0.50%");
    assert_eq!(
        Number::new(0., Unit::Count)
            .unwrap()
            .text(&Figure::OpenOrders),
        "0"
    );
}

/// A request for all cores is not a measured scope when the workspace has none.
#[test]
fn a_tile_without_a_core_shows_only_the_gap_and_its_period() {
    crate::test_support::fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::a_tile_without_a_core_shows_only_the_gap_and_its_period"
        ),
        0,
        |backend, app| {
            let _ru = crate::test_locale::force("ru");
            for (figure, expected) in [
                (Tile::default().figure, "Нет ядра · Сегодня"),
                (Figure::OpenOrders, "Нет ядра"),
            ] {
                let face = Face {
                    id: "empty-workspace".into(),
                    backend: backend.clone(),
                    group: "UNIT_01".into(),
                    tile: Tile {
                        figure,
                        ..Default::default()
                    },
                    card: None,
                };
                let reader = app.new(|cx| Reader::new(face, None, cx));
                let display = &reader.read(app).display;
                assert!(display.number.is_none());
                assert_eq!(display.detail, expected);
            }
        },
    );
}
