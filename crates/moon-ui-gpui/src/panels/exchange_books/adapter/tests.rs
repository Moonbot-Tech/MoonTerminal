//! Subscription balance, isolated book reads and stale gesture rejection.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{Modifiers, MouseButton, MouseDownEvent};
use moon_core::config::{GestureSlot, HotkeysConfig, KeySlot, MouseGestureBinding, Placement};
use moon_core::feed::{ConnStatus, ExchangeId, Level, OrderBook};
use moon_core::market::{MarketDataSource, MarketLabel, MarketStore};
use moon_core::session::CoreId;
use moon_core::venue::CoreVenue;

use super::super::access::CoreAccess;
use super::super::columns::{ChartMarket, CoreFacts, Listing, PanelState, build_columns};
use super::super::grid;
use super::super::lifecycle::{OrderStatus, SentOrder};
use super::super::panel::{book_placement, press_count};
use super::{
    BookColumn, BookState, BooksViewModel, Catalog, Change, Feedback, Grid, Instrument, Ledger,
    OrderTarget, RowBinding, fresh_midpoint, read_levels, select_columns, venue_key, venue_pending,
};
use crate::panels::chart::TradeMouseButton;
use crate::panels::chart::click_series::{ClickSeries, CloseMarks};

impl BookColumn {
    /// Freeze or empty a synthetic column as the live sampler would.
    pub(in crate::panels::exchange_books) fn state_fixture(&mut self, book: BookState) {
        self.book = book;
        if matches!(book, BookState::Loading | BookState::Empty) {
            self.rows.clear();
        }
    }

    /// Give a synthetic layout real mouse bindings without constructing a trading backend.
    pub(in crate::panels::exchange_books) fn bind_fixture(
        &mut self,
        instrument: &Instrument,
        grid: Grid,
        col_tick: f64,
    ) {
        let core = self.selected.core;
        self.binding = Some(Rc::new(OrderTarget {
            instrument: instrument.clone(),
            venue: self.selected.venue.clone(),
            core,
            market: self.market().expect("listed fixture").to_owned(),
            incarnation: 1,
            route: (core, 1),
            size: self.selected.size_usdt,
            local_center: grid.band.is_none().then_some(grid.center),
            band: grid.band,
            grid_tick: grid.tick,
            col_tick,
        }));
    }
}

impl OrderTarget {
    /// The amount the trader saw, as the order dispatch would check it.
    pub(in crate::panels::exchange_books) fn size_fixture(&self) -> Option<f64> {
        self.size
    }
}

/// Two venues with distinct canonical keys on each consumer expose accidental market reuse.
fn model(chart: CoreId, coin: &str, pick: Option<CoreId>) -> BooksViewModel {
    let venue = venue_key(&CoreVenue::from_id(ExchangeId::new(2)));
    let picks = pick.map(|id| (venue, id)).into_iter().collect();
    model_with(chart, coin, &picks)
}

/// The same fleet under any set of picked cores.
fn model_with(
    chart: CoreId,
    coin: &str,
    picks: &HashMap<super::VenueKey, CoreId>,
) -> BooksViewModel {
    let venues = HashMap::from([
        (1, CoreVenue::from_id(ExchangeId::new(1))),
        (2, CoreVenue::from_id(ExchangeId::new(2))),
        (3, CoreVenue::from_id(ExchangeId::new(2))),
    ]);
    let facts: Vec<_> = (1..=3)
        .map(|core| CoreFacts {
            core,
            name: format!("CORE_{core}"),
            order: core as usize,
            venue: venue_key(&venues[&core]),
            connected: true,
            access: CoreAccess::Trade,
            listing: Listing::Listed {
                market: format!("{coin}-{core}"),
                coin: coin.to_string(),
                quote: "USDT".into(),
            },
            size_usdt: Some(50.0),
        })
        .collect();
    let instrument = Instrument {
        chart: ChartMarket {
            core: chart,
            venue: venue_key(&venues[&chart]),
            coin: coin.to_string(),
            quote: "USDT".into(),
        },
        market: format!("{coin}-{chart}"),
    };
    let (specs, state) = build_columns(
        &instrument.chart,
        &facts,
        &HashSet::from([instrument.chart.venue.clone()]),
    );
    BooksViewModel {
        columns: select_columns(&specs, &facts, picks, &venues),
        instrument: Some(instrument),
        state,
        ..Default::default()
    }
}

impl BooksViewModel {
    /// The chart is sixteen ticks above the only displayed venue. Read both through their
    /// provider routes so a chart-only window loses all the bids despite a two-sided feed.
    fn routed_source() -> (Self, MarketDataSource) {
        let store = MarketStore::shared(0.0);
        let source = MarketDataSource::new(store.clone());
        source.set_provider_map(&HashMap::from([(1, 7), (2, 8), (3, 9)]));
        let mut books = model(1, "XALPHA", None);
        books.pair = "XALPHA-USDT".into();
        let instrument = books.instrument.as_ref().expect("chart");
        let column = &books.columns[0];
        let market = column.market().expect("listed");
        for (provider, key, mid) in [
            (7, instrument.market.as_str(), 646),
            (8, market, 630),
            (9, "XALPHA-3", 650),
        ] {
            let side = |sign: i32| {
                (1..=40)
                    .map(|i| Level {
                        price: (mid + sign * i) as f32,
                        qty: (i % 7 + 1) as f32,
                    })
                    .collect()
            };
            let mut store = store.write().expect("market store");
            store.reset(provider, key);
            store.apply_book(
                provider,
                key,
                &OrderBook {
                    bids: side(-1),
                    asks: side(1),
                },
            );
        }
        (books, source)
    }

    /// Only client metadata and time are supplied locally. Run the entire production poll sample.
    fn sample_fixture(&mut self, source: &MarketDataSource, half_rows: i64, now: i64) {
        self.sample_band(source, half_rows, now, None);
    }

    /// Feed the same synthetic book through the live sampling path at a given zoom.
    fn sample_band(
        &mut self,
        source: &MarketDataSource,
        half_rows: i64,
        now: i64,
        band: Option<super::Band>,
    ) {
        let store = crate::test_support::fixtures::core_store(3, 0, 0, 0, 0);
        let mut previous = self.instrument.clone().zip(self.grid);
        self.sample(
            &super::BookFeed {
                store: &store,
                source,
                price_tick: |_, _, _| Some(1.0),
                now,
            },
            &mut previous,
            half_rows,
            true,
            band,
        );
    }

    /// Prepare a single displayed venue for native rendering and GPU capture.
    pub(in crate::panels::exchange_books) fn routed_fixture(half_rows: i64) -> Self {
        let (mut books, source) = Self::routed_source();
        books.sample_fixture(&source, half_rows, super::now_unix_ms_i64());
        books
    }

    /// The same routed book on a core that this window only views.
    pub(in crate::panels::exchange_books) fn viewed_fixture(half_rows: i64) -> Self {
        let (mut books, source) = Self::routed_source();
        books.columns[0].selected.access = CoreAccess::View;
        books.sample_fixture(&source, half_rows, super::now_unix_ms_i64());
        books
    }

    /// The chart can be panned far away from the venue midpoint.
    pub(in crate::panels::exchange_books) fn aligned_fixture(band: super::Band) -> Self {
        let (mut books, source) = Self::routed_source();
        books.sample_band(&source, 14, super::now_unix_ms_i64(), Some(band));
        books
    }
}

/// The same venue and tick remain live across a retained chart pan.
#[test]
fn aligned_press_is_invalid_after_a_pan() {
    let (mut books, source) = BooksViewModel::routed_source();
    let mut band = super::Band {
        axis: moon_chart::price_level::PriceRows {
            top: 0.,
            bottom: 400.,
            view_price0: 620.,
            price_to_px: 20.,
        },
        scale: 1.,
        min_row_px: 17.,
        top: 0.,
        bottom: 0.,
    };
    let store = crate::test_support::fixtures::core_store(3, 0, 0, 0, 0);
    let feed = super::BookFeed {
        store: &store,
        source: &source,
        price_tick: |_, _, _| Some(1.),
        now: super::now_unix_ms_i64(),
    };
    let mut previous = None;
    books.sample(&feed, &mut previous, 14, true, Some(band));
    let before = books.columns[0].depth_binding().expect("target");
    let press = RowBinding::at_y(&before, band, 200.).expect("price");
    assert!(press.price(Some(&before), false).is_some());
    band.axis.view_price0 += 0.1;
    books.sample(&feed, &mut previous, 14, true, Some(band));
    let after = books.columns[0].depth_binding().expect("same venue");
    let mut unchanged = (*after).clone();
    unchanged.band = before.band;
    assert_eq!(&unchanged, before.as_ref());
    assert!(press.stale_target(Some(&after)));
    assert!(press.stale_target(None));
    assert!(press.price(Some(&after), false).is_none());
    assert!(press.price(Some(&after), true).is_none());
    for short in [false, true] {
        assert!(
            press
                .submit_market(Some(&after), "GROUP_A", short, |_, _, _| {
                    panic!("a market gesture bypassed the changed axis");
                })
                .is_none()
        );
    }

    // A repaint can move a row by less than half a tick. The second press still
    // addresses the same cell, but only its new axis may authorize the order.
    let second = RowBinding::at_y(&after, band, 200.).expect("same price");
    assert_eq!(press.price_ticks, second.price_ticks);
    let mut series = ClickSeries::default();
    let mut previous = None;
    for (count, row) in [(1, &press), (2, &second)] {
        let event = MouseDownEvent {
            button: MouseButton::Left,
            click_count: count,
            ..Default::default()
        };
        assert_eq!(
            press_count(
                &mut series,
                &mut previous,
                row,
                &event,
                50.,
                (10., 20.),
                &mut Default::default()
            ),
            Some(count)
        );
    }
    assert!(second.price(Some(&after), false).is_some());
}

/// Zoom must preserve native notionals without making rounded bucket labels actionable.
#[test]
fn exchange_books_zoom_keeps_coarse_venue_levels() {
    let mut books = model(1, "XALPHA", None);
    let store = MarketStore::shared(0.);
    let source = MarketDataSource::new(store.clone());
    source.set_provider_map(&HashMap::from([(2, 8)]));
    let market = books.columns[0].market().expect("listed");
    {
        let mut store = store.write().expect("market store");
        store.reset(8, market);
        store.apply_book(
            8,
            market,
            &OrderBook {
                bids: vec![Level {
                    price: 100.10,
                    qty: 2.,
                }],
                asks: vec![
                    Level {
                        price: 100.20,
                        qty: 1.,
                    },
                    Level {
                        price: 100.30,
                        qty: 3.,
                    },
                ],
            },
        );
    }
    let cores = crate::test_support::fixtures::core_store(3, 0, 0, 0, 0);
    let feed = super::BookFeed {
        store: &cores,
        source: &source,
        price_tick: |_, core, _| Some(if core == 1 { 0.01 } else { 0.10 }),
        now: super::now_unix_ms_i64(),
    };
    for (zoom, step) in [(1000., 2), (500., 4), (90., 20)] {
        let band = super::Band {
            axis: moon_chart::price_level::PriceRows {
                top: 0.,
                bottom: 400.,
                view_price0: 100.,
                price_to_px: zoom,
            },
            scale: 1.,
            min_row_px: 17.,
            top: 0.,
            bottom: 0.,
        };
        books.sample(&feed, &mut None, 14, true, Some(band));
        assert_eq!(books.grid.expect("grid").step, step);
        let rows = &books.columns[0].rows;
        let bids = rows.iter().map(|r| r.bid_value).sum::<f64>();
        let asks = rows.iter().map(|r| r.ask_value).sum::<f64>();
        assert!((bids - 200.20).abs() < 1e-8, "step {step}: {bids}");
        assert!((asks - 401.10).abs() < 1e-8, "step {step}: {asks}");
        if step == 4 {
            let bid = rows.iter().find(|r| r.bid_value > 0.).expect("bid");
            assert!(!bid.buy && !bid.sell);
            assert!(books.columns[0].bind(bid).is_none());
            assert!(
                rows.iter()
                    .any(|r| r.price_ticks == 10020 && r.buy && r.sell)
            );
        }
    }
}

/// A venue ten times coarser than the chart beside four-tick rows: 610 and 650 fall inside a
/// bucket. A bid belongs to the row below it and an ask to the row above, as in the chart's own
/// ladder. Nearest rounding would show the bid above its price.
#[test]
fn coarse_venue_levels_round_outward_when_rows_aggregate() {
    let store = MarketStore::shared(0.);
    let source = MarketDataSource::new(store.clone());
    source.set_provider_map(&HashMap::from([(2, 8)]));
    let mut books = model(1, "XALPHA", None);
    let market = books.columns[0].market().expect("listed").to_owned();
    let side = |prices: [f32; 2]| prices.map(|price| Level { price, qty: 1. }).to_vec();
    {
        let mut store = store.write().expect("market store");
        store.reset(8, &market);
        store.apply_book(
            8,
            &market,
            &OrderBook {
                bids: side([620., 610.]),
                asks: side([640., 650.]),
            },
        );
    }
    let band = super::Band {
        axis: moon_chart::price_level::PriceRows {
            top: 0.,
            bottom: 400.,
            view_price0: 590.,
            price_to_px: 5.,
        },
        scale: 1.,
        min_row_px: 17.,
        top: 0.,
        bottom: 0.,
    };
    let cores = crate::test_support::fixtures::core_store(3, 0, 0, 0, 0);
    let feed = super::BookFeed {
        store: &cores,
        source: &source,
        price_tick: |_, core, _| Some(if core == 2 { 10. } else { 1. }),
        now: super::now_unix_ms_i64(),
    };
    books.sample(&feed, &mut None, 14, true, Some(band));
    assert_eq!(books.grid.expect("grid").step, 4);
    let rows = &books.columns[0].rows;
    let depth: Vec<_> = rows
        .iter()
        .filter(|row| row.bid_value > 0. || row.ask_value > 0.)
        .map(|row| (row.price_ticks, row.bid_value, row.ask_value))
        .collect();
    assert_eq!(
        depth,
        [
            (652, 0., 650.),
            (640, 0., 640.),
            (620, 620., 0.),
            (608, 610., 0.),
        ]
    );
    // The bucket's own price is still no price of this venue, so it takes no order.
    let clickable = |ticks| {
        let row = rows.iter().find(|row| row.price_ticks == ticks);
        row.is_some_and(|row| row.buy || row.sell)
    };
    assert!(clickable(620) && clickable(640));
    assert!(!clickable(608) && !clickable(652));
}

/// A broad chart range must expose all available price buckets, with no synthetic
/// liquidity in the outer rows when the provider supplies a shorter book.
#[test]
fn exchange_books_full_plot_depends_on_provider_depth() {
    let (mut books, source) = BooksViewModel::routed_source();
    for (bottom, px_per_price, expected) in [(586., 10., 40), (540., 5., 22)] {
        let band = super::Band {
            axis: moon_chart::price_level::PriceRows {
                top: 0.,
                bottom: 880.,
                view_price0: bottom,
                price_to_px: px_per_price,
            },
            scale: 1.,
            min_row_px: 17.,
            top: 0.,
            bottom: 0.,
        };
        books.sample_band(&source, 4, super::now_unix_ms_i64(), Some(band));
        let rows = &books.columns[0].rows;
        let filled = rows
            .iter()
            .filter(|r| r.bid_value + r.ask_value > 0.)
            .count();
        assert_eq!(filled, expected);
        let total: f64 = (1..=40).map(|i| f64::from((i % 7 + 1) * 1260)).sum();
        assert_eq!(
            rows.iter().map(|r| r.bid_value + r.ask_value).sum::<f64>(),
            total
        );
    }
}

/// Removing the neighbouring chart must discard its offset and restore the local spread.
#[test]
fn panned_plot_does_not_move_the_fallback_anchor() {
    let (mut books, source) = BooksViewModel::routed_source();
    let now = super::now_unix_ms_i64();
    let band = super::Band {
        axis: moon_chart::price_level::PriceRows {
            top: 0.,
            bottom: 400.,
            view_price0: 652.,
            price_to_px: 10.,
        },
        scale: 1.,
        min_row_px: 17.,
        top: 0.,
        bottom: 0.,
    };
    books.sample_band(&source, 14, now, Some(band));
    let column = &books.columns[0];
    let row = column
        .rows
        .iter()
        .find(|r| r.price_ticks == 666)
        .expect("visible");
    let click = column.bind(row).expect("live");
    assert_eq!(click.price(Some(&click.target), false), Some(666.));
    let depth = RowBinding::at_y(&column.depth_binding().expect("live"), band, 250.)
        .expect("between labels");
    assert_eq!(depth.price(Some(&depth.target), true), Some(667.));
    books.sample_fixture(&source, 14, now);
    assert_eq!(books.grid.expect("local").rows(), 616..=644);

    // Zoom beyond the coarsest ladder step. A live adjacent chart still exists,
    // but the local grid is the authority on both paint and press.
    let mut tiny = band;
    tiny.axis.price_to_px = 0.00000001;
    books.sample_band(&source, 14, now, Some(tiny));
    let local = books.columns[0].depth_binding().expect("fallback target");
    assert!(local.band.is_none());
    let row = books.columns[0]
        .rows
        .iter()
        .find(|r| r.price_ticks == 629)
        .expect("bid");
    let press = books.columns[0].bind(row).expect("local press");
    assert!(!press.stale_target(Some(&local)));
    assert!(press.stale_target(Some(&click.target)));
}

/// The trader picks the second core of an exchange and the panel is rebuilt from the saved
/// layout: the column and its click target are on that core. While the core is gone the first
/// one takes over, and the pick applies again when it returns, under any name.
#[test]
fn a_picked_core_survives_a_new_panel_and_takes_the_click() {
    let mut servers = crate::test_support::fixtures::app_config(3).servers;
    for server in &mut servers {
        server.uid = server.id + 100;
    }
    let venue = venue_key(&CoreVenue::from_id(ExchangeId::new(2)));
    let mut layout = moon_core::config::WindowLayout::default();
    layout.set_book_core("GROUP", venue, 103);
    let text = serde_json::to_string(&layout).expect("save");
    drop(layout);
    let layout: moon_core::config::WindowLayout = serde_json::from_str(&text).expect("restart");

    let (_, source) = BooksViewModel::routed_source();
    let target = |group: &str, servers: &[moon_core::config::ServerConfig]| {
        let picks = super::venues::picks(layout.book_cores(group), servers);
        let mut books = model_with(1, "XALPHA", &picks);
        books.sample_fixture(&source, 14, super::now_unix_ms_i64());
        let column = &books.columns[0];
        let press = column
            .rows
            .iter()
            .find_map(|row| column.bind(row))
            .expect("a live row takes a click");
        assert_eq!(press.target.core, column.selected.core);
        (press.target.core, press.target.market.clone())
    };
    assert_eq!(target("GROUP", &servers), (3, "XALPHA-3".into()));
    assert_eq!(target("OTHER", &servers), (2, "XALPHA-2".into()));
    let mut back = servers.pop().expect("picked core");
    assert_eq!(target("GROUP", &servers), (2, "XALPHA-2".into()));
    back.name = "UNIT_01".into();
    servers.insert(0, back);
    assert_eq!(target("GROUP", &servers), (3, "XALPHA-3".into()));
    // No test builds the panel's backend, so pin where its picker writes the choice.
    assert!(include_str!("../panel.rs").contains("b.layout.set_book_core(&this.group,"));
}

/// Waiting for a book, a book without orders, a book that stopped changing and a lost core are
/// four facts. Only a book with orders takes clicks, a one-sided one included.
#[test]
fn each_book_state_is_told_apart_and_only_a_live_one_takes_clicks() {
    let store = MarketStore::shared(0.0);
    let source = MarketDataSource::new(store.clone());
    source.set_provider_map(&HashMap::from([(1, 7), (2, 8), (3, 9)]));
    let mut books = model(1, "XALPHA", None);
    let chart = books.instrument.as_ref().expect("chart").market.clone();
    let level = |price| Level { price, qty: 3.0 };
    let apply = |provider, market: &str, bids: Vec<Level>, asks: Vec<Level>| {
        let mut store = store.write().expect("market store");
        store.apply_book(provider, market, &OrderBook { bids, asks });
    };
    {
        let mut store = store.write().expect("market store");
        store.reset(7, &chart);
        store.reset(8, "XALPHA-2");
    }
    let clicks = |column: &BookColumn| {
        column.depth_binding().is_some() || column.rows.iter().any(|row| column.bind(row).is_some())
    };
    let now = super::now_unix_ms_i64;

    // Neither the chart nor the column has a price yet.
    books.sample_fixture(&source, 14, now());
    assert_eq!(books.columns[0].state(), BookState::Loading);
    apply(8, "XALPHA-2", vec![], vec![]);
    books.sample_fixture(&source, 14, now());
    assert_eq!(books.columns[0].state(), BookState::Empty);
    assert!(!clicks(&books.columns[0]));

    apply(7, &chart, vec![level(629.0)], vec![level(631.0)]);
    for age in [0, 60_000] {
        books.sample_fixture(&source, 14, now() + age);
        let column = &books.columns[0];
        assert_eq!(column.state(), BookState::Empty, "{age}");
        assert!(column.rows.is_empty() && !clicks(column));
    }

    apply(8, "XALPHA-2", vec![level(630.0)], vec![]);
    books.sample_fixture(&source, 14, now());
    let column = &books.columns[0];
    assert_eq!(column.state(), BookState::Live);
    assert!(column.rows.iter().any(|row| row.bid_value > 0.0));
    assert!(column.rows.iter().all(|row| row.ask_value == 0.0));
    assert!(clicks(column));

    books.sample_fixture(&source, 14, now() + 10_001);
    let column = &books.columns[0];
    assert_eq!(column.state(), BookState::Quiet);
    assert!(column.rows.iter().any(|row| row.bid_value > 0.0) && !clicks(column));

    for known in [BookState::Loading, BookState::Empty, BookState::Quiet] {
        books.columns[0].state_fixture(known);
        books.columns[0].selected.connected = false;
        assert_eq!(books.columns[0].state(), BookState::Offline);
        assert!(!clicks(&books.columns[0]));
    }
}

/// An expired snapshot must keep its two sides for context but lose its order bindings.
#[test]
fn quiet_depth_stays_in_view_without_a_click_target() {
    let (mut books, source) = BooksViewModel::routed_source();
    let now = super::now_unix_ms_i64();
    books.sample_fixture(&source, 14, now + 10_001);
    let column = &books.columns[0];
    assert!(column.frozen() && column.rows.iter().all(|row| column.bind(row).is_none()));
    assert!(column.rows.iter().any(|row| row.bid_value > 0.0));
    assert!(column.rows.iter().any(|row| row.ask_value > 0.0));
    books.sample_fixture(&source, 14, now);
    assert!(
        books.columns[0]
            .rows
            .iter()
            .any(|row| books.columns[0].bind(row).is_some())
    );
}

/// Disjoint spreads use the first shown venue as the seed. A retained, hidden feed
/// cannot pull the ladder away from the core the trader is watching.
#[test]
fn the_visible_order_alone_seeds_the_unaligned_grid() {
    let (mut books, source) = BooksViewModel::routed_source();
    let mut other = model(1, "XALPHA", Some(3)).columns.remove(0);
    other.venue = CoreVenue::from_id(ExchangeId::new(3));
    other.selected.venue = venue_key(&other.venue);
    books.columns.push(other);
    books.venues = books
        .columns
        .iter()
        .map(|column| super::venues::VenueRow {
            key: column.selected.venue.clone(),
            venue: column.venue.clone(),
            names: vec![],
            availability: super::venues::Availability::Available,
        })
        .collect();
    let mut prefs = super::Chooser::project(&books.venues, None).prefs;
    prefs.order.reverse();
    books.project(Some(&prefs));
    let now = super::now_unix_ms_i64();
    books.sample_fixture(&source, 5, now);
    assert_eq!(books.grid.expect("reordered").center, 650);
    prefs.off.push(prefs.order[0].clone());
    books.project(Some(&prefs));
    books.grid = None;
    books.sample_fixture(&source, 5, now);
    assert_eq!(books.grid.expect("visible").center, 630);
}

/// Two spreads twenty ticks apart fit together on a 29-row rail, even after a single book.
#[test]
fn neighboring_books_share_a_window_with_both_spreads() {
    let (mut books, source) = BooksViewModel::routed_source();
    let now = super::now_unix_ms_i64();
    books.sample_fixture(&source, 14, now);
    let mut other = model(1, "XALPHA", Some(3)).columns.remove(0);
    other.venue = CoreVenue::from_id(ExchangeId::new(3));
    other.selected.venue = venue_key(&other.venue);
    books.columns.push(other);
    books.sample_fixture(&source, 14, now);
    for column in &books.columns {
        assert!(column.rows.iter().any(|row| row.bid_value > 0.0));
        assert!(column.rows.iter().any(|row| row.ask_value > 0.0));
    }
}

/// A connected venue that this window neither trades nor views needs a visibility hint. The
/// chart venue and a core in another group cannot be restored that way, and a MANUAL window
/// already views its AUTO cores.
#[test]
fn hidden_book_requires_a_connected_other_venue_in_the_group() {
    use crate::test_support::fixtures::PanelFixture;
    use moon_core::config::{WorkspaceMembership, WorkspaceMode};

    let mut fleet = PanelFixture::new(2, 0, 0, 0, 0);
    fleet.config.servers[1].workspace_membership = WorkspaceMembership::ClassicOnly;
    let chart = model(1, "XALPHA", None)
        .instrument
        .expect("instrument")
        .chart;
    let hidden = |fleet: &PanelFixture, code, mode| {
        let group = &fleet.sessions[0].group;
        super::has_hidden_book(
            &chart,
            &HashSet::from([chart.venue.clone()]),
            &HashMap::from([(2, CoreVenue::from_id(ExchangeId::new(code)))]),
            &fleet.store,
            group,
            fleet.sessions.iter().map(|s| (s.id, s.group.as_str())),
            |id| {
                let shown = fleet
                    .config
                    .servers
                    .iter()
                    .find(|s| s.id == id)
                    .expect("configured")
                    .workspace_membership
                    .displays_in(mode);
                CoreAccess::decide(shown, mode, true, shown).hides(shown)
            },
        )
    };
    assert!(hidden(&fleet, 2, WorkspaceMode::AutoTrading));
    assert!(!hidden(&fleet, 1, WorkspaceMode::AutoTrading));
    assert!(!hidden(&fleet, 2, WorkspaceMode::Classic));
    fleet.store.core_mut(2).expect("consumer").status = ConnStatus::Disconnected;
    assert!(!hidden(&fleet, 2, WorkspaceMode::AutoTrading));
    fleet.store.core_mut(2).expect("consumer").status = ConnStatus::Ready;
    fleet.sessions[1].group = "OTHER".into();
    assert!(!hidden(&fleet, 2, WorkspaceMode::AutoTrading));
    fleet.sessions[1].group = fleet.sessions[0].group.clone();
    fleet.config.servers[1].workspace_membership = WorkspaceMembership::AutoOnly;
    assert!(!hidden(&fleet, 2, WorkspaceMode::Classic));
}

/// Cores 1 to 4 trade one coin on four venues of a window whose main chart is on the first.
/// `open` is what the charts of that window published.
fn beside_charts(
    catalog: &mut Catalog,
    open: &[(CoreId, String)],
    saved: Option<&moon_core::config::layout::BookVenues>,
) -> BooksViewModel {
    let venues: HashMap<_, _> = (1..=4)
        .map(|core| (core, CoreVenue::from_id(ExchangeId::new(core as u8))))
        .collect();
    let instrument = model(1, "XALPHA", None).instrument.expect("chart");
    let facts: Vec<_> = (1..=4)
        .map(|core| CoreFacts {
            core,
            name: format!("CORE_{core}"),
            order: core as usize,
            venue: venue_key(&venues[&core]),
            connected: true,
            access: CoreAccess::Trade,
            listing: Listing::Listed {
                market: format!("XALPHA-{core}"),
                coin: "XALPHA".into(),
                quote: "USDT".into(),
            },
            size_usdt: Some(50.0),
        })
        .collect();
    catalog.read_books(
        open,
        |core| venues.get(&core).map(venue_key),
        |_, market| market.split('-').next().map(str::to_owned),
    );
    let chart = &instrument.chart;
    let at_charts = catalog.at_charts(&chart.coin);
    let (specs, state) = build_columns(chart, &facts, &at_charts);
    let mut books = BooksViewModel {
        venues: super::venues::roster(Some(chart), &facts, &specs, &at_charts, &venues, |_| false),
        columns: select_columns(&specs, &facts, &HashMap::new(), &venues),
        instrument: Some(instrument),
        state,
        ..Default::default()
    };
    books.project(saved);
    books
}

/// A venue leaves the panel only while a chart of this window's active tab draws its book of
/// this coin. It returns by itself, in its saved place, and the saved choice never changes.
#[test]
fn a_book_drawn_beside_a_chart_has_no_column() {
    use super::venues::Availability;
    use crate::backend::ChartBooks;

    let tab = |cores: &[CoreId]| -> Vec<_> {
        cores.iter().map(|c| (*c, format!("XALPHA-{c}"))).collect()
    };
    let mut charts = ChartBooks::default();
    let mut catalog = Catalog::default();
    let shown = |books: &BooksViewModel| -> Vec<_> {
        books.visible().map(|column| column.selected.core).collect()
    };
    charts.publish("GROUP_A", tab(&[1]));
    let initial = beside_charts(&mut catalog, charts.of("GROUP_A"), None);
    assert_eq!(shown(&initial), [2, 3, 4]);
    // The user reversed the venues and switched the third one off.
    let mut saved = initial.chooser.prefs.clone();
    saved.order.reverse();
    let third = initial.columns[1].selected.venue.clone();
    saved.off.push(third);

    let mut check = |open: &[(CoreId, String)], expected: &[CoreId]| {
        assert!(catalog.books_changed(open));
        let books = beside_charts(&mut catalog, open, Some(&saved));
        assert!(
            !catalog.books_changed(open),
            "a quiet poll must not rebuild"
        );
        assert_eq!(shown(&books), expected, "open books: {open:?}");
        assert!(books.chooser.prefs == saved, "the saved choice moved");
        books
    };
    // Three charts of the coin in one tab leave only the fourth venue.
    charts.publish("GROUP_A", tab(&[1, 2, 3]));
    let books = check(charts.of("GROUP_A"), &[4]);
    assert_eq!(books.state, PanelState::Columns);
    let at_chart = |row: &&super::VenueRow| row.availability == Availability::Chart;
    assert_eq!(books.venues.iter().filter(at_chart).count(), 3);
    // One chart's book is switched off, on another venue and then on the main chart's own.
    charts.publish("GROUP_A", tab(&[1, 3]));
    check(charts.of("GROUP_A"), &[4, 2]);
    charts.publish("GROUP_A", tab(&[2, 3]));
    check(charts.of("GROUP_A"), &[4, 1]);
    // A chart of another coin.
    let mut other = tab(&[1]);
    other.push((2, "XBETA-2".into()));
    charts.publish("GROUP_A", other);
    check(charts.of("GROUP_A"), &[4, 2]);
    // Another tab replaces the whole set, and another window has a set of its own.
    charts.publish("GROUP_A", tab(&[4]));
    charts.publish("GROUP_B", tab(&[1, 2, 3, 4]));
    check(charts.of("GROUP_A"), &[2, 1]);
    // Every venue is open at a chart.
    charts.publish("GROUP_A", tab(&[1, 2, 3, 4]));
    let books = check(charts.of("GROUP_A"), &[]);
    assert_eq!(books.state, PanelState::AllAtCharts);
    assert!(books.desired().is_empty());
    // The charts closed.
    charts.publish("GROUP_A", Vec::new());
    check(charts.of("GROUP_A"), &[4, 2, 1]);
}

/// A reconnecting provider has no labels for a moment. Its chart still draws the book.
#[test]
fn a_reconnect_keeps_the_venue_of_an_open_book() {
    let venue = venue_key(&CoreVenue::from_id(ExchangeId::new(2)));
    let open = [(2, "XALPHA-2".to_owned())];
    let mut catalog = Catalog::default();
    catalog.read_books(&open, |_| None, |_, _| None);
    assert!(catalog.at_charts("XALPHA").is_empty());
    catalog.read_books(&open, |_| Some(venue.clone()), |_, _| Some("XALPHA".into()));
    catalog.read_books(&open, |_| None, |_, _| None);
    assert_eq!(catalog.at_charts("XALPHA"), HashSet::from([venue]));
    catalog.read_books(&[], |_| None, |_, _| None);
    assert!(catalog.at_charts("XALPHA").is_empty());
}

/// Only the display membership separates a view-only core from a tradable one.
#[test]
fn only_a_manual_window_views_the_cores_of_the_other_mode() {
    use moon_core::config::{WorkspaceMembership, WorkspaceMode};

    let access = |membership: WorkspaceMembership, mode, member| {
        let shown = membership.displays_in(mode);
        CoreAccess::decide(member && shown, mode, member, shown)
    };
    let (manual, auto) = (WorkspaceMode::Classic, WorkspaceMode::AutoTrading);
    for (membership, mode, member, expected) in [
        (WorkspaceMembership::Both, manual, true, CoreAccess::Trade),
        (
            WorkspaceMembership::AutoOnly,
            manual,
            true,
            CoreAccess::View,
        ),
        (
            WorkspaceMembership::AutoOnly,
            manual,
            false,
            CoreAccess::None,
        ),
        (WorkspaceMembership::Both, manual, false, CoreAccess::None),
        (WorkspaceMembership::AutoOnly, auto, true, CoreAccess::Trade),
        (
            WorkspaceMembership::ClassicOnly,
            auto,
            true,
            CoreAccess::None,
        ),
    ] {
        assert_eq!(
            access(membership, mode, member),
            expected,
            "{membership:?} {mode:?} member={member}"
        );
    }
    // A core outside the selected Auto scope is displayed yet refused, in AUTO only.
    assert_eq!(
        CoreAccess::decide(false, auto, true, true),
        CoreAccess::None
    );
}

/// The model of a window in which core 2 works in AUTO and core 3 has the given access.
/// Both serve the only venue besides the chart's.
fn viewed(sibling: CoreAccess, picks: &HashMap<super::VenueKey, CoreId>) -> BooksViewModel {
    let venues = HashMap::from([
        (1, CoreVenue::from_id(ExchangeId::new(1))),
        (2, CoreVenue::from_id(ExchangeId::new(2))),
        (3, CoreVenue::from_id(ExchangeId::new(2))),
    ]);
    let base = model(1, "XALPHA", None);
    let mut first = base.columns[0].selected.clone();
    first.access = CoreAccess::View;
    first.size_usdt = None;
    let mut second = base.columns[0].selected.clone();
    second.core = 3;
    second.order = 3;
    second.name = "CORE_3".into();
    second.access = sibling;
    second.listing = Listing::Listed {
        market: "XALPHA-3".into(),
        coin: "XALPHA".into(),
        quote: "USDT".into(),
    };
    let facts = [first, second];
    let chart = &base.instrument.as_ref().expect("chart").chart;
    let at_charts = HashSet::from([chart.venue.clone()]);
    let (specs, state) = build_columns(chart, &facts, &at_charts);
    let mut books = BooksViewModel {
        venues: super::venues::roster(Some(chart), &facts, &specs, &at_charts, &venues, |_| false),
        columns: select_columns(&specs, &facts, picks, &venues),
        size: Some(50.0),
        instrument: base.instrument,
        state,
        ..Default::default()
    };
    books.project(None);
    books
}

/// A venue that only AUTO cores reach is an ordinary available one: it has a column, a place
/// in the counter and a subscription. A tradable sibling takes the venue over completely.
#[test]
fn a_view_only_core_opens_a_venue_no_tradable_core_reaches() {
    let books = viewed(CoreAccess::None, &HashMap::new());
    assert_eq!(books.state, PanelState::Columns);
    assert_eq!(books.columns.len(), 1);
    assert_eq!(books.columns[0].cores, [2]);
    assert!(books.columns[0].view_only());
    assert_eq!(books.chooser.count(), Some((1, 1)));
    assert_eq!(books.desired(), HashSet::from([(2, "XALPHA-2".into())]));
    // A missing amount is not an override worth a label.
    assert!(!books.columns[0].own_size(books.size));

    let venue = books.columns[0].selected.venue.clone();
    for picks in [HashMap::new(), HashMap::from([(venue.clone(), 2)])] {
        let books = viewed(CoreAccess::Trade, &picks);
        assert_eq!(books.columns.len(), 1);
        assert_eq!(books.columns[0].cores, [3]);
        assert!(!books.columns[0].view_only());
    }
    // A pick among view-only siblings still counts.
    let books = viewed(CoreAccess::View, &HashMap::from([(venue, 3)]));
    assert_eq!(books.columns[0].cores, [2, 3]);
    assert_eq!(books.columns[0].selected.core, 3);
}

/// The live sampler gives a tradable book its targets and leaves the same view-only book
/// without any, at a row, at a depth point, for each gesture and for a press from before.
#[test]
fn a_view_only_book_has_no_order_target() {
    let now = super::now_unix_ms_i64();
    let (mut tradable, source) = BooksViewModel::routed_source();
    tradable.sample_fixture(&source, 14, now);
    let column = &tradable.columns[0];
    let press = column
        .rows
        .iter()
        .find_map(|row| column.bind(row))
        .expect("a tradable row");
    assert!(column.depth_binding().is_some());

    let (mut books, source) = BooksViewModel::routed_source();
    books.columns[0].selected.access = CoreAccess::View;
    books.sample_fixture(&source, 14, now);
    let column = &books.columns[0];
    assert!(!column.frozen() && column.rows.iter().any(|row| row.bid_value > 0.));
    assert!(column.rows.iter().all(|row| column.bind(row).is_none()));
    assert!(column.depth_binding().is_none());

    // The core left this mode between the paint and the press.
    let current = column.target(
        &crate::test_support::fixtures::core_store(3, 0, 0, 0, 0),
        books.instrument.as_ref().expect("chart"),
        books.grid.expect("grid"),
        1.0,
        source.market_revisions(2, "XALPHA-2").expect("routed"),
    );
    assert!(current.is_none() && press.stale_target(current.as_ref()));
    for short in [false, true] {
        assert_eq!(press.price(current.as_ref(), short), None);
        let sent = press.submit_market(current.as_ref(), "GROUP", short, |_, _, _| {
            panic!("a view-only core reached the market entry")
        });
        assert_eq!(sent, None);
    }
}

/// A missing raw label must not force another catalog read on every account or workspace wake.
#[test]
fn empty_main_label_waits_for_a_new_provider_revision() {
    let mut catalog = Catalog {
        target: Some((1, "XALPHA-1".into())),
        ..Default::default()
    };
    assert!(!catalog.target_changed(Some((1, "XALPHA-1"))));
    assert!(catalog.target_changed(Some((1, "XBETA-1"))));
    assert!(catalog.target_changed(Some((2, "XALPHA-1"))));
    assert!(catalog.target_changed(None));
    catalog.update_label((1, 7, 2), || Some(MarketLabel::default()));
    catalog.invalidate();
    catalog.update_label((1, 7, 2), || panic!("duplicate lookup for empty label"));
    catalog.update_label((1, 7, 3), || {
        Some(MarketLabel {
            coin: "XALPHA".into(),
            quote: "USDT".into(),
            ..Default::default()
        })
    });
    assert_eq!(catalog.label.pair(), "XALPHA-USDT");
    catalog.update_label((1, 8, 3), || None);
    assert_eq!(catalog.label.pair(), "XALPHA-USDT");
}

/// A failed or never-started extra core cannot provide its first venue until a new connection.
#[test]
fn unknown_offline_venue_does_not_hold_the_panel_in_loading() {
    assert!(!venue_pending(None));
    assert!(!venue_pending(Some(&ConnStatus::Disconnected)));
    assert!(!venue_pending(Some(&ConnStatus::Failed("offline".into()))));
    assert!(venue_pending(Some(&ConnStatus::Connecting)));
    assert!(venue_pending(Some(&ConnStatus::Stage("sync".into()))));
    assert!(venue_pending(Some(&ConnStatus::Ready)));
}

/// A shared venue must subscribe the first consumer that actually carries the coin. An
/// explicit picker choice still takes precedence until its catalog proves to lack the coin, and
/// missing members remain in the menu.
#[test]
fn listed_core_wins_over_an_earlier_placeholder_unless_picked() {
    let model = model(1, "X", None);
    let chart = &model.instrument.as_ref().expect("chart").chart;
    let first = &model.columns[0];
    let mut other = first.selected.clone();
    other.core = 3;
    other.order = 3;
    other.listing = Listing::Listed {
        market: "X-3".into(),
        coin: "X".into(),
        quote: "USDT".into(),
    };
    let venues = HashMap::from([(2, first.venue.clone()), (3, first.venue.clone())]);
    for (missing, picked) in [
        (Listing::Loading, (2, None)),
        (Listing::NotListed, (3, Some("X-3"))),
    ] {
        let facts = [
            CoreFacts {
                listing: missing,
                ..first.selected.clone()
            },
            other.clone(),
        ];
        let (specs, _) = build_columns(chart, &facts, &HashSet::from([chart.venue.clone()]));
        let mut selected = select_columns(&specs, &facts, &HashMap::new(), &venues);
        assert_eq!(selected[0].cores, [2, 3]);
        assert_eq!(selected[0].market(), Some("X-3"));
        let picks = HashMap::from([(first.selected.venue.clone(), 2)]);
        selected = select_columns(&specs, &facts, &picks, &venues);
        assert_eq!((selected[0].selected.core, selected[0].market()), picked);
    }
}

/// A consumer is retained exactly once. Repeating a wake or closing twice must be a no-op.
#[test]
fn coin_change_and_close_keep_books_inside_the_market_set() {
    use Change::{ReleaseBook, ReleaseMarket, RetainBook, RetainMarket};

    let mut ledger = Ledger::default();
    let mut changes = Vec::new();
    let mut markets = HashSet::new();
    let mut books = HashSet::new();
    for desired in [
        model(1, "X", None).desired(),
        model(1, "X", None).desired(),
        model(1, "Y", None).desired(),
        HashSet::new(),
        HashSet::new(),
    ] {
        ledger.apply(desired, |change, core, market| {
            let pair = (core, market.to_string());
            changes.push((change, pair.clone()));
            match change {
                RetainMarket => assert!(markets.insert(pair)),
                RetainBook => assert!(books.insert(pair)),
                ReleaseBook => assert!(books.remove(&pair)),
                ReleaseMarket => assert!(markets.remove(&pair)),
            }
            assert!(books.is_subset(&markets));
        });
    }
    assert!(markets.is_empty() && books.is_empty());
    assert_eq!(
        changes,
        [
            (RetainMarket, (2, "X-2".into())),
            (RetainBook, (2, "X-2".into())),
            (RetainMarket, (2, "Y-2".into())),
            (RetainBook, (2, "Y-2".into())),
            (ReleaseBook, (2, "X-2".into())),
            (ReleaseMarket, (2, "X-2".into())),
            (ReleaseBook, (2, "Y-2".into())),
            (ReleaseMarket, (2, "Y-2".into())),
        ]
    );
}

/// Switching Main must drop the whole new chart venue, including the other core on it.
#[test]
fn switching_chart_core_reverses_the_excluded_venue() {
    let mut ledger = Ledger::default();
    ledger.reconcile(model(1, "X", None).desired());
    assert_eq!(
        ledger.reconcile(model(2, "X", None).desired()),
        (vec![(1, "X-1".into())], vec![(2, "X-2".into())])
    );
}

/// A picker changes the consumer and its market key together, including on stale-pick fallback.
#[test]
fn switching_a_picker_moves_only_its_selected_pair() {
    let mut ledger = Ledger::default();
    ledger.reconcile(model(1, "X", None).desired());
    assert_eq!(
        ledger.reconcile(model(1, "X", Some(3)).desired()),
        (vec![(3, "X-3".into())], vec![(2, "X-2".into())])
    );
    assert_eq!(
        ledger.reconcile(model(1, "X", Some(99)).desired()),
        (vec![(2, "X-2".into())], vec![(3, "X-3".into())])
    );
}

/// A healthy sibling cannot mask the displayed core's failure or change the counter.
#[test]
fn menu_tracks_the_selected_consumer_and_stale_feed() {
    use super::venues::{Availability, VenueRow};
    let (mut books, source) = BooksViewModel::routed_source();
    let column = &books.columns[0];
    assert_eq!(column.cores.len(), 2);
    books.venues.push(VenueRow {
        key: column.selected.venue.clone(),
        venue: column.venue.clone(),
        names: vec!["CORE_A".into(), "CORE_B".into()],
        availability: Availability::Available,
    });
    books.project(None);
    let now = super::now_unix_ms_i64();
    books.sample_fixture(&source, 14, now + 10_001);
    assert!(books.sync_availability());
    assert_eq!(books.chooser.rows[0].availability, Availability::Quiet);
    assert_eq!(books.chooser.count(), Some((1, 1)));
    assert!(!books.sync_availability());
    books.sample_fixture(&source, 14, now);
    assert!(books.sync_availability());
    assert_eq!(books.chooser.rows[0].availability, Availability::Available);
    books.columns[0].selected.connected = false;
    assert!(books.sync_availability());
    assert_eq!(books.chooser.rows[0].availability, Availability::Offline);
    assert_eq!(books.chooser.count(), Some((1, 1)));
}

/// A lost catalog can keep a dim book on its own venue but must not authorize the next choice.
#[test]
fn offline_book_keeps_its_pair_and_pending_order_only_on_the_original_core() {
    let active = model(1, "X", None);
    let mut offline = model(1, "X", None);
    let selected = &mut offline.columns[0].selected;
    selected.connected = false;
    selected.listing = Listing::Loading;
    let mut pending = OrderStatus::Idle;
    pending.begin(
        123,
        SentOrder {
            price: 1.23,
            col_tick: 0.01,
            grid_tick: 0.01,
            side_short: false,
            pending: false,
        },
        1,
        [],
    );
    let mut status = HashMap::from([(selected.venue.clone(), pending)]);
    offline.retain_offline(&active);
    offline.reconcile_feedback(&active, &mut status);
    assert_eq!(offline.desired(), HashSet::from([(2, "X-2".to_string())]));
    assert!(!offline.columns[0].needs_pull(None, true));
    assert!(status.values().any(OrderStatus::is_locked));
    for mut next in [model(1, "X", Some(3)), model(1, "Y", None)] {
        let mut status = status.clone();
        next.columns[0].selected.connected = false;
        next.columns[0].selected.listing = Listing::Loading;
        next.retain_offline(&offline);
        next.reconcile_feedback(&offline, &mut status);
        assert!(next.desired().is_empty());
        assert!(status.is_empty());
    }
}

/// A better fill received off screen must still mark the submitted row, even if no sampled
/// book survived the hidden tick. A different price scale must not reuse that coordinate.
#[test]
fn confirmed_row_survives_visible_and_hidden_order_observations() {
    let mut store = crate::test_support::fixtures::core_store(2, 0, 2, 0, 0);
    let grid = Grid {
        tick: 0.05,
        step: 1,
        band: None,
        center: 200,
        half_rows: 14,
    };
    for visible in [true, false] {
        let mut books = model(1, "XALPHA", None);
        books.grid = visible.then_some(grid);
        let mut state = OrderStatus::Idle;
        state.begin(
            201,
            SentOrder {
                side_short: false,
                pending: false,
                price: 10.05,
                col_tick: 0.01,
                grid_tick: 0.05,
            },
            0,
            [],
        );
        let mut states = HashMap::from([(books.columns[0].selected.venue.clone(), state)]);
        let order = &mut store.core_mut(2).expect("consumer").orders[0];
        order.market = "XALPHA-2".into();
        order.fill_pct = 0.0;
        books.observe(&store, &mut states, 10);
        assert_eq!(books.columns[0].feedback, Feedback::Placing(201));
        store.core_mut(2).expect("consumer").orders[0].fill_pct = 50.0;
        books.observe(&store, &mut states, 20);
        assert_eq!(books.columns[0].feedback, Feedback::Placed);
        assert_eq!(books.columns[0].confirmed_row, Some(201));
        let mut restored = model(1, "XALPHA", None);
        restored.grid = Some(grid);
        restored.observe(&store, &mut states, 30);
        assert_eq!(restored.columns[0].confirmed_row, Some(201));
        restored.grid = Some(Grid {
            tick: 0.1,
            step: 1,
            band: None,
            center: 100,
            half_rows: 14,
        });
        restored.observe(&store, &mut states, 40);
        assert_eq!(restored.columns[0].confirmed_row, None);
        restored.observe(&store, &mut states, 30_020);
        assert_eq!(restored.columns[0].feedback, Feedback::Idle);
    }
}

/// A book-only subscription starts empty, may wake before its slot, and has no chart to retry it.
#[test]
fn a_books_only_consumer_retries_until_its_provider_installs_depth() {
    let store = MarketStore::shared(0.0);
    let source = MarketDataSource::new(store.clone());
    source.set_provider_map(&HashMap::from([(2, 8)]));
    let grid = Grid {
        tick: 0.01,
        step: 1,
        band: None,
        center: 123,
        half_rows: 14,
    };
    let mut snapshot = model(1, "X", None);
    let column = snapshot.columns.first_mut().expect("second venue");
    column.revision = source.market_revisions(2, "X-2");
    assert!(column.needs_pull(None, false));
    let mut depth = super::Depth::default();
    assert!(read_levels(&source, 2, "X-2", grid, 0.01, &mut depth).is_none());
    store.write().expect("store").reset(8, "X-2");
    assert!(column.needs_pull(column.revision, false));
    assert!(read_levels(&source, 2, "X-2", grid, 0.01, &mut depth).is_none());
    store.write().expect("store").apply_book(
        8,
        "X-2",
        &OrderBook {
            bids: vec![Level {
                price: 1.22,
                qty: 3.0,
            }],
            asks: vec![Level {
                price: 1.24,
                qty: 2.0,
            }],
        },
    );
    let (rev, at_ms, levels) =
        read_levels(&source, 2, "X-2", grid, 0.01, &mut depth).expect("retained book");
    column.rows = grid::align(&levels, 0.01, grid.tick, grid.step, grid.rows(), Some(1.0));
    let row = |ticks| {
        column
            .rows
            .iter()
            .find(|row| row.price_ticks == ticks)
            .expect("price row")
    };
    assert!((row(122).bid_value - 3.66).abs() < 1e-8);
    assert!((row(124).ask_value - 2.48).abs() < 1e-8);
    assert!(row(123).buy && row(123).sell);
    assert!(!column.needs_pull(column.revision, false));
    assert!(column.needs_pull(column.revision, true));

    // Both the Main anchor and the last-moment destination check use this routed timestamp.
    let target = binding().target;
    let rows = column.rows.clone();
    for (age, ready) in [(10_000, true), (10_001, false), (0, true)] {
        let now = at_ms + age;
        assert_eq!(fresh_midpoint(&source, 2, "X-2", now).is_some(), ready);
        column.install_depth(rows.clone(), rev, at_ms, now, Some((*target).clone()));
        let bid = column
            .rows
            .iter()
            .find(|r| r.price_ticks == 122)
            .expect("retained bid");
        assert!((bid.bid_value - 3.66).abs() < 1e-8);
        assert_eq!(column.frozen(), !ready);
        assert_eq!(column.binding.is_some(), ready);
        let spread = column
            .rows
            .iter()
            .find(|r| r.price_ticks == 123)
            .expect("spread");
        assert_eq!(column.bind(spread).is_some(), ready);
        assert_eq!(column.needs_pull(column.revision, false), !ready);
    }
    let mut restored = model(1, "X", None);
    restored.take_depth(&mut snapshot);
    assert!(!restored.columns[0].rows.is_empty());
    assert!(restored.columns[0].binding.is_none());
    let mut other = model(1, "X", Some(3));
    other.take_depth(&mut restored);
    assert!(other.columns[0].rows.is_empty());
}

/// No tick or center from one instrument may leak through a chart switch during a disconnect.
#[test]
fn disconnected_chart_keeps_only_its_own_grid() {
    let chart = model(1, "X", None).instrument.expect("instrument");
    let grid = Grid::resolve(&chart, None, Some(0.01), Some(1.23), 14).expect("grid");
    let previous = (chart.clone(), grid);
    assert_eq!(
        Grid::resolve(&chart, Some(&previous), None, None, 14),
        Some(grid)
    );
    for next in [model(1, "Y", None), model(2, "X", None)] {
        let changed = next.instrument.expect("changed instrument");
        assert_eq!(
            Grid::resolve(&changed, Some(&previous), None, None, 14),
            None
        );
    }
    assert_eq!(
        Grid::resolve(&chart, Some(&previous), Some(0.02), None, 14),
        None
    );
}

/// The price and its destination are bound at presentation, before the next feed update.
fn binding() -> RowBinding {
    let model = model(1, "X", None);
    RowBinding {
        target: Rc::new(OrderTarget {
            instrument: model.instrument.expect("instrument"),
            venue: venue_key(&CoreVenue::from_id(ExchangeId::new(2))),
            core: 2,
            market: "X-2".into(),
            incarnation: 7,
            route: (8, 1),
            size: Some(50.0),
            local_center: Some(123),
            band: None,
            grid_tick: 0.01,
            col_tick: 0.01,
        }),
        price_ticks: 123,
        buy: true,
        sell: true,
    }
}

/// A retained local price can disappear entirely, or change units without a chart pan.
#[test]
fn stale_local_prices_require_feedback() {
    let press = binding();
    assert!(press.stale_target(None));
    let mut moved = press.target.as_ref().clone();
    moved.local_center = Some(124);
    assert!(press.stale_target(Some(&moved)));
    for venue in [false, true] {
        let mut current = press.target.as_ref().clone();
        if venue {
            current.col_tick *= 2.;
        } else {
            current.grid_tick *= 2.;
        }
        assert!(press.stale_target(Some(&current)));
    }
}

/// A quote refusal must reach the same feedback path even with an unchanged axis.
#[test]
fn regression_stale_destination_requires_feedback() {
    let press = binding();
    for edit in 0..4 {
        let mut live = press.target.as_ref().clone();
        match edit {
            0 => live.size = Some(75.),
            1 => live.incarnation += 1,
            2 => live.route.1 += 1,
            _ => live.market = "X-3".into(),
        }
        assert!(press.stale_target(Some(&live)));
    }
}

/// A hidden offline book must not return with rows from the pre-resize price range.
#[test]
fn offline_reveal_tracks_the_visible_grid() {
    let (mut books, source) = BooksViewModel::routed_source();
    let mut other = model(1, "XALPHA", Some(3)).columns.remove(0);
    other.venue = CoreVenue::from_id(ExchangeId::new(3));
    other.selected.venue = venue_key(&other.venue);
    books.columns.push(other);
    let now = super::now_unix_ms_i64();
    books.sample_fixture(&source, 14, now);
    assert_eq!(books.columns[0].rows.len(), 29);
    books.columns[0].selected.connected = false;
    books
        .chooser
        .prefs
        .off
        .push(books.columns[0].selected.venue.clone());
    books.sample_fixture(&source, 2, now);
    books.chooser.prefs.off.clear();
    books.sample_fixture(&source, 2, now);
    let prices = |c: &BookColumn| c.rows.iter().map(|r| r.price_ticks).collect::<Vec<_>>();
    assert_eq!(prices(&books.columns[1]).len(), 5);
    assert_eq!(prices(&books.columns[0]), prices(&books.columns[1]));
    assert!(books.columns[0].depth_binding().is_none());
}

/// Each stale field must independently prevent a previously rendered row from sending.
#[test]
fn stale_binding_and_ineligible_side_do_not_produce_an_order_price() {
    let mut press = binding();
    let original = press.target.clone();
    assert_eq!(press.price(Some(&original), false), Some(1.23));
    assert_eq!(press.price(None, false), None);
    let refuse =
        |_: (CoreId, String), _: &str, _: bool| -> Option<f64> { panic!("stale market entry") };
    assert_eq!(press.submit_market(None, "UNIT_01", false, refuse), None);
    let changes: [fn(&mut OrderTarget); 9] = [
        |target| target.core = 3,
        |target| target.market = "Y-2".into(),
        |target| target.instrument.market = "Y-1".into(),
        |target| target.instrument.chart.core = 4,
        |target| target.col_tick = 0.001,
        |target| target.grid_tick = 0.1,
        |target| target.size = Some(250.0),
        |target| target.incarnation += 1,
        |target| target.route.0 = 5,
    ];
    for change in changes {
        let mut current = original.as_ref().clone();
        change(&mut current);
        assert_eq!(press.price(Some(&current), false), None, "{current:?}");
        assert_eq!(
            press.submit_market(Some(&current), "UNIT_01", false, refuse),
            None,
            "{current:?}"
        );
    }
    press.sell = false;
    assert_eq!(press.price(Some(&original), true), None);
    assert_eq!(
        press.submit_market(Some(&original), "UNIT_01", true, refuse),
        None
    );
    assert_eq!(press.price(Some(&original), false), Some(1.23));
    press.buy = false;
    assert_eq!(press.price(Some(&original), false), None);
    assert_eq!(
        press.submit_market(Some(&original), "UNIT_01", false, refuse),
        None
    );
}

/// Opposite-side collisions catch both losing a bound entry and sending the underlying
/// placement. Cancel Buy must consume its gesture without placing anything.
#[test]
fn chart_actions_take_precedence_over_book_placement() {
    let mut hotkeys = HotkeysConfig {
        buy_set_click: MouseGestureBinding::LeftDouble,
        pending_short_click: MouseGestureBinding::RightDouble,
        ..Default::default()
    };
    let double =
        |keys: &HotkeysConfig, button| book_placement(keys, button, Modifiers::default(), 2);
    let long = Some(Placement::AtPrice {
        short: false,
        pending: false,
    });
    assert_eq!(double(&hotkeys, TradeMouseButton::Left), long);
    assert_eq!(
        double(&hotkeys, TradeMouseButton::Right),
        Some(Placement::AtPrice {
            short: true,
            pending: true
        })
    );
    hotkeys.set_gesture(
        GestureSlot::ForKey(KeySlot::NewLong),
        MouseGestureBinding::RightDouble,
    );
    let new_short = GestureSlot::ForKey(KeySlot::NewShort);
    hotkeys.set_gesture(new_short, MouseGestureBinding::LeftDouble);
    assert_eq!(double(&hotkeys, TradeMouseButton::Right), long);
    assert_eq!(
        double(&hotkeys, TradeMouseButton::Left),
        Some(Placement::AtPrice {
            short: true,
            pending: false
        })
    );
    hotkeys.set_gesture(new_short, MouseGestureBinding::MiddleAlt);
    assert_eq!(double(&hotkeys, TradeMouseButton::Left), long);
    hotkeys.set_gesture(
        GestureSlot::ForKey(KeySlot::CancelBuy),
        MouseGestureBinding::LeftDouble,
    );
    assert_eq!(double(&hotkeys, TradeMouseButton::Left), None);
}

/// The keyboard action's mouse half takes precedence over a market entry on the same press.
#[test]
fn new_long_and_short_on_market_gestures_keep_the_clicked_price() {
    let mut hotkeys = HotkeysConfig::default();
    hotkeys.set_gesture(
        GestureSlot::ForKey(KeySlot::NewLong),
        MouseGestureBinding::LeftAltDouble,
    );
    hotkeys.set_gesture(
        GestureSlot::ForKey(KeySlot::NewShort),
        MouseGestureBinding::MiddleAlt,
    );
    for (button, clicks, short) in [
        (TradeMouseButton::Left, 2, false),
        (TradeMouseButton::Middle, 1, true),
    ] {
        assert_eq!(
            book_placement(&hotkeys, button, Modifiers::alt(), clicks),
            Some(Placement::AtPrice {
                short,
                pending: false
            })
        );
    }
}

/// Two native clicks only place an order when this very cell saw both, outside the close mark.
#[test]
fn a_press_elsewhere_cannot_supply_the_first_half_of_a_trade() {
    let hotkeys = HotkeysConfig {
        buy_set_click: MouseGestureBinding::LeftDouble,
        ..Default::default()
    };
    let mut series = ClickSeries::default();
    let mut previous = None;
    let spot = (10.0, 20.0);
    let mut press = |row: &RowBinding, native, closed: &mut CloseMarks| {
        let event = MouseDownEvent {
            button: MouseButton::Left,
            click_count: native,
            ..Default::default()
        };
        let clicks = press_count(&mut series, &mut previous, row, &event, 50.0, spot, closed)?;
        book_placement(
            &hotkeys,
            TradeMouseButton::Left,
            Modifiers::default(),
            clicks,
        )
    };
    let mut cell = binding();
    assert!(press(&cell, 2, &mut Default::default()).is_none());
    assert!(press(&cell, 1, &mut Default::default()).is_none());
    cell.price_ticks += 1;
    assert!(press(&cell, 2, &mut Default::default()).is_none());
    Rc::make_mut(&mut cell.target).core = 3;
    assert!(press(&cell, 3, &mut Default::default()).is_none());
    Rc::make_mut(&mut cell.target).market = "Y-3".into();
    assert!(press(&cell, 4, &mut Default::default()).is_none());
    assert!(press(&cell, 5, &mut Default::default()).is_some());
    let mut closed = CloseMarks::default();
    closed.chart_closed(10.0, (12.0, 19.0));
    assert!(press(&cell, 6, &mut closed).is_none());
    let mut followed = CloseMarks::default();
    followed.chart_closed(10.0, spot);
    assert_eq!(closed, followed);
}

/// The chain that closed a coin list places nothing on a row either: presses at 0, 300 and 600 ms
/// with the usual interval of 500. A deliberate click after the pause does.
#[test]
fn a_chain_that_closed_a_coin_list_never_trades_on_a_row() {
    let interval = crate::panels::chart::click_series::double_click_ms();
    let cell = binding();
    let spot = (10.0, 20.0);
    for (gesture, button, trade) in [
        (
            MouseGestureBinding::LeftDouble,
            MouseButton::Left,
            TradeMouseButton::Left,
        ),
        (
            MouseGestureBinding::Middle,
            MouseButton::Middle,
            TradeMouseButton::Middle,
        ),
    ] {
        let hotkeys = HotkeysConfig {
            buy_set_click: gesture,
            ..Default::default()
        };
        let mut series = ClickSeries::default();
        let mut previous = None;
        let mut closed = CloseMarks::default();
        closed.list_closed(0.0, spot);
        let mut press = |native, now| {
            let event = MouseDownEvent {
                button,
                click_count: native,
                ..Default::default()
            };
            let clicks = press_count(
                &mut series,
                &mut previous,
                &cell,
                &event,
                now,
                spot,
                &mut closed,
            )?;
            book_placement(&hotkeys, trade, Modifiers::default(), clicks)
        };
        let step = interval * 0.6;
        assert!(press(2, step).is_none(), "{gesture:?}: the second press");
        assert!(press(3, step * 2.0).is_none(), "{gesture:?}: the third");
        let later = step * 2.0 + interval + 1.0;
        assert_eq!(
            press(1, later).is_some(),
            gesture == MouseGestureBinding::Middle,
            "{gesture:?}: the first press after the pause"
        );
        assert!(
            press(2, later + 60.0).is_some(),
            "{gesture:?}: a deliberate click after the pause"
        );
    }
}

/// Market gestures use the selected consumer and workspace, independent of the Main chart,
/// the data provider and the row's passive price.
#[test]
fn book_market_clicks_reach_the_selected_column() {
    use TradeMouseButton::{Left, Middle};

    let hotkeys = HotkeysConfig::default();
    let press = binding();
    for (button, clicks, expected_short, expected_price) in
        [(Left, 2, false, 100.3), (Middle, 1, true, 100.0 / 1.003)]
    {
        let Some(Placement::Market { short }) =
            book_placement(&hotkeys, button, Modifiers::alt(), clicks)
        else {
            panic!("expected a market entry");
        };
        let price = press
            .submit_market(
                Some(&press.target),
                "UNIT_01",
                short,
                |(core, market), group, side| {
                    assert_eq!((core, market.as_str()), (2, "X-2"));
                    assert_eq!(group, "UNIT_01");
                    assert_eq!(side, expected_short);
                    crate::hotkeys::market_entry_price(side, true, Some(100.0), None)
                },
            )
            .expect("valid column and quote");
        assert!((price - expected_price).abs() < 1e-9);
        let refused = press.submit_market(Some(&press.target), "UNIT_01", short, |_, _, _| None);
        assert_eq!(refused, None);
    }
    let mixed = Modifiers {
        shift: true,
        ..Modifiers::alt()
    };
    assert_eq!(book_placement(&hotkeys, Middle, mixed, 1), None);
}

/// A pending trigger tied with a market gesture still uses the clicked price. A coarse
/// column without that tick refuses both orders. A finer one rounds outwards by side.
#[test]
fn book_limit_and_pending_clicks_keep_the_column_tick() {
    let hotkeys = HotkeysConfig {
        buy_set_click: MouseGestureBinding::LeftDouble,
        pending_short_click: MouseGestureBinding::LeftAltDouble,
        ..Default::default()
    };
    let mut press = binding();
    for (modifiers, expected) in [
        (Modifiers::default(), (false, false)),
        (Modifiers::alt(), (true, true)),
    ] {
        let Some(Placement::AtPrice { short, pending }) =
            book_placement(&hotkeys, TradeMouseButton::Left, modifiers, 2)
        else {
            panic!("expected the clicked price");
        };
        assert_eq!((short, pending), expected);
        for (tick, price) in [
            (0.01, Some(1.23)),
            (0.02, None),
            (0.004, Some(if short { 1.232 } else { 1.228 })),
        ] {
            Rc::make_mut(&mut press.target).col_tick = tick;
            assert_eq!(press.price(Some(&press.target), short), price);
        }
    }
}
