//! A line never outlives the source that supplied it.

use super::{CAPACITY, INTERVAL, Samples};
use crate::panels::tile::live::{Live, Source};
use crate::panels::tile::{Number, Unit};
use moon_core::config::presets::library::{
    CoinPeriod, Figure, ReportMetric, Tile, TilePeriod, TileView,
};
use moon_core::config::presets::sections::blocks::TableCores;
use moon_core::db::QuoteCurrency;
use std::time::Instant;

/// A tile whose caller requests a line, even for the unsupported live figures.
fn tile(figure: Figure) -> Tile {
    Tile {
        title: None,
        figure,
        view: TileView::NumberAndLine,
        cores: TableCores::All,
    }
}

/// Empty, repeated and hidden renders cannot create points. The bound evicts the oldest first.
#[test]
fn visible_samples_are_bounded_and_do_not_mix_connections_or_cores() {
    let now = Instant::now();
    let mut tile = tile(Figure::OpenPnl);
    let mut live = Live {
        contributors: vec![1],
        answered: 1,
        selected: 1,
        number: Number::new(0., Unit::Money(QuoteCurrency::usdt())).unwrap(),
        source: Some(Source::Orders(vec![(1, 0)])),
    };
    let mut samples = Samples::default();
    samples.update(now, Some((&tile, &live)));
    samples.update(now, Some((&tile, &live)));
    assert!(samples.line().is_none());
    for i in 1..=CAPACITY + 1 {
        live.number.value = i as f64;
        samples.update(now + INTERVAL * i as u32, Some((&tile, &live)));
    }
    let line = samples.line().unwrap();
    assert_eq!(line.len(), CAPACITY);
    assert_eq!(line.front(), Some(&2.));
    assert_eq!(line.back(), Some(&((CAPACITY + 1) as f64)));

    let mut at = now + INTERVAL * (CAPACITY + 2) as u32;
    for id in [(1, 1), (2, 1)] {
        live.source = Some(Source::Orders(vec![id]));
        samples.update(at, Some((&tile, &live)));
        assert!(samples.line().is_none());
        at += INTERVAL;
        samples.update(at, Some((&tile, &live)));
        assert_eq!(samples.line().unwrap().len(), 2);
        at += INTERVAL;
    }
    samples.update(at, None);
    assert!(samples.line().is_none());
    samples.update(at, Some((&tile, &live)));
    assert!(samples.line().is_none());
    samples.update(at + INTERVAL, Some((&tile, &live)));
    assert!(samples.line().is_some());
    tile.view = TileView::Number;
    samples.update(at + INTERVAL * 2, Some((&tile, &live)));
    assert!(samples.line().is_none());
}

/// A different interval is a different line even if the core, market and last price are unchanged.
#[test]
fn coin_intervals_and_static_figures_never_borrow_a_previous_line() {
    let mut now = Instant::now();
    let mut samples = Samples::default();
    let live = Live {
        contributors: vec![1],
        answered: 1,
        selected: 1,
        number: Number::new(-2., Unit::Percent).unwrap(),
        source: Some(Source::Market {
            core: 1,
            market: "XALPHAUSDT".into(),
            epoch: 0,
        }),
    };
    for period in [CoinPeriod::Hour1, CoinPeriod::Hours3, CoinPeriod::Hours24] {
        let coin = tile(Figure::CoinChange {
            coin: "XALPHA".into(),
            period,
        });
        samples.update(now, Some((&coin, &live)));
        assert!(samples.line().is_none());
        now += INTERVAL;
        samples.update(now, Some((&coin, &live)));
        assert!(samples.line().is_some());
        assert!(!live.number.signed_money(&coin.figure));
        assert_eq!(live.number.digits(&coin.figure), 2);
        now += INTERVAL;
    }
    for figure in [
        Figure::FreeBalance,
        Figure::TotalBalance,
        Figure::ExchangePing,
        Figure::OpenOrders,
        Figure::ConnectedCores,
    ] {
        let static_tile = tile(figure);
        samples.update(now, Some((&static_tile, &live)));
        now += INTERVAL;
        samples.update(now, Some((&static_tile, &live)));
        assert!(samples.line().is_none());
    }
}

/// A signed money line and an unsigned average can share the same currency.
#[test]
fn precision_and_sign_are_properties_of_the_metric() {
    let report = |metric| Figure::Report {
        metric,
        period: TilePeriod::Today,
    };
    let money = Number::new(-10., Unit::Money(QuoteCurrency::usdt())).unwrap();
    assert!(money.signed_money(&report(ReportMetric::Profit)));
    assert!(money.signed_money(&Figure::OpenPnl));
    assert!(!money.signed_money(&report(ReportMetric::AverageOrder)));
    assert_eq!(money.digits(&Figure::FreeBalance), 2);
    assert_eq!(
        Number::new(5., Unit::Percent)
            .unwrap()
            .digits(&report(ReportMetric::WinRate)),
        1
    );
    assert_eq!(
        Number::new(5., Unit::Count)
            .unwrap()
            .digits(&report(ReportMetric::Deals)),
        0
    );
    assert_eq!(
        Number::new(5., Unit::Milliseconds)
            .unwrap()
            .digits(&Figure::ExchangePing),
        0
    );
}
