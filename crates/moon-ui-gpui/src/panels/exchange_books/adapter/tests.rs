//! Subscription balance, isolated book reads and stale gesture rejection.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{Modifiers, MouseButton, MouseDownEvent};
use moon_core::config::{HotkeysConfig, MouseGestureBinding, Placement};
use moon_core::feed::{ExchangeId, Level, OrderBook};
use moon_core::market::{MarketDataSource, MarketStore};
use moon_core::session::CoreId;
use moon_core::venue::CoreVenue;

use super::super::columns::{ChartMarket, CoreFacts, Listing, build_columns};
use super::super::grid;
use super::super::lifecycle::{OrderStatus, SentOrder};
use super::super::panel::press_count;
use super::{
    BooksViewModel, Change, Grid, Instrument, Ledger, OrderTarget, RowBinding, read_levels,
    select_columns, venue_key,
};
use crate::panels::chart::click_series::ClickSeries;
use crate::panels::chart::{TradeMouseButton, placement_intent};

/// Two venues with distinct canonical keys on each consumer expose accidental market reuse.
fn model(chart: CoreId, coin: &str, pick: Option<CoreId>) -> BooksViewModel {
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
            workspace_allowed: true,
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
    let (specs, state) = build_columns(&instrument.chart, &facts);
    let picks = pick
        .map(|id| (venue_key(&venues[&2]), id))
        .into_iter()
        .collect();
    BooksViewModel {
        columns: select_columns(&specs, &facts, &picks, &venues),
        instrument: Some(instrument),
        state,
        ..Default::default()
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

/// A book-only subscription starts empty, may wake before its slot, and has no chart to retry it.
#[test]
fn a_books_only_consumer_retries_until_its_provider_installs_depth() {
    let store = MarketStore::shared(0.0);
    let source = MarketDataSource::new(store.clone());
    source.set_provider_map(&HashMap::from([(2, 8)]));
    let grid = Grid {
        tick: 0.01,
        center: 123,
    };
    let mut snapshot = model(1, "X", None);
    let column = snapshot.columns.first_mut().expect("second venue");
    column.revision = source.market_revisions(2, "X-2");
    assert!(column.needs_pull(None, false));
    assert!(read_levels(&source, 2, "X-2", grid, 0.01).is_none());
    store.write().expect("store").reset(8, "X-2");
    assert!(column.needs_pull(Some(column), false));
    assert!(read_levels(&source, 2, "X-2", grid, 0.01).is_none());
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
    let (_, levels) = read_levels(&source, 2, "X-2", grid, 0.01).expect("retained book");
    column.rows = grid::align(&levels, 0.01, grid.tick, grid.rows(), Some(1.0));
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
    assert!(!column.needs_pull(Some(column), false));
    assert!(column.needs_pull(Some(column), true));
}

/// No tick or center from one instrument may leak through a chart switch during a disconnect.
#[test]
fn disconnected_chart_keeps_only_its_own_grid() {
    let chart = model(1, "X", None).instrument.expect("instrument");
    let grid = Grid::resolve(&chart, None, Some(0.01), Some(1.23)).expect("grid");
    let previous = (chart.clone(), grid);
    assert_eq!(
        Grid::resolve(&chart, Some(&previous), None, None),
        Some(grid)
    );
    for next in [model(1, "Y", None), model(2, "X", None)] {
        let changed = next.instrument.expect("changed instrument");
        assert_eq!(Grid::resolve(&changed, Some(&previous), None, None), None);
    }
    assert_eq!(
        Grid::resolve(&chart, Some(&previous), Some(0.02), None),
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
            grid_tick: 0.01,
            col_tick: 0.01,
        }),
        price_ticks: 123,
        buy: true,
        sell: true,
    }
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
    let mut press = |row: &RowBinding, native, closed: &mut Option<_>| {
        let event = MouseDownEvent {
            button: MouseButton::Left,
            click_count: native,
            ..Default::default()
        };
        let clicks = press_count(&mut series, &mut previous, row, &event, 50.0, spot, closed)?;
        placement_intent(
            &hotkeys,
            TradeMouseButton::Left,
            Modifiers::default(),
            clicks,
        )
    };
    let mut cell = binding();
    assert!(press(&cell, 2, &mut None).is_none());
    assert!(press(&cell, 1, &mut None).is_none());
    cell.price_ticks += 1;
    assert!(press(&cell, 2, &mut None).is_none());
    Rc::make_mut(&mut cell.target).core = 3;
    assert!(press(&cell, 3, &mut None).is_none());
    Rc::make_mut(&mut cell.target).market = "Y-3".into();
    assert!(press(&cell, 4, &mut None).is_none());
    assert!(press(&cell, 5, &mut None).is_some());
    let mut closed = Some((10.0, (12.0, 19.0)));
    assert!(press(&cell, 6, &mut closed).is_none());
    assert_eq!(closed, Some((10.0, spot)));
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
            placement_intent(&hotkeys, button, Modifiers::alt(), clicks)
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
    assert_eq!(placement_intent(&hotkeys, Middle, mixed, 1), None);
}

/// A pending trigger tied with a market gesture still uses the clicked price. A coarse
/// column without that tick must refuse both the limit and the trigger.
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
            placement_intent(&hotkeys, TradeMouseButton::Left, modifiers, 2)
        else {
            panic!("expected the clicked price");
        };
        assert_eq!((short, pending), expected);
        for (tick, price) in [(0.01, Some(1.23)), (0.02, None)] {
            Rc::make_mut(&mut press.target).col_tick = tick;
            assert_eq!(press.price(Some(&press.target), short), price);
        }
    }
}
