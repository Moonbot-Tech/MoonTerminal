//! Which markets are offered, in which order, and which of them a scan has to read.

use std::collections::HashMap;

use moon_chart::auto_figures::rank::fill_cells;
use moon_core::config::auto_figures::TfId;
use moon_core::feed::ExchangeId;
use moon_core::market::ScreenerRow;

use super::super::prefs::{CellTf, SortBy};
use super::{MarketId, Near, Offer, Ranking, to_scan};

const BINANCE: ExchangeId = ExchangeId { code: 4, dex: 0 };
const BYBIT: ExchangeId = ExchangeId { code: 2, dex: 0 };

fn row(market: &str, coin: &str, volume: f64) -> ScreenerRow {
    ScreenerRow {
        market: market.to_string(),
        coin: coin.to_string(),
        identity: coin.to_uppercase(),
        vol_24h: volume,
        ask: 1.0,
        ..ScreenerRow::default()
    }
}

/// An offer of `coin` on `exchange` trading `volume` a day.
fn offer(exchange: ExchangeId, coin: &str, volume: f64) -> Offer {
    Offer::of(
        row(&format!("{coin}USDT"), coin, volume),
        exchange,
        1,
        Some(1.0),
        0.0,
    )
    .expect("a perpetual with no floor")
}

fn near(offers: &[(&Offer, f64)]) -> HashMap<MarketId, Near> {
    offers
        .iter()
        .map(|(offer, distance)| {
            let near = Near {
                distance: Some(*distance),
                ..Near::default()
            };
            (offer.id.clone(), near)
        })
        .collect()
}

fn markets(ranking: &Ranking) -> Vec<&str> {
    ranking
        .order
        .iter()
        .map(|c| c.market.market.as_str())
        .collect()
}

/// A dated contract is left out whatever it trades; a perpetual whose NAME has an underscore is not
/// a dated contract. Breakage: filtering names by `_` empties Gate, which spells `BTC_USDT`.
#[test]
fn only_a_contract_with_an_expiry_is_left_out() {
    let offered = |market: &str, coin: &str| {
        Offer::of(row(market, coin, 1e9), BINANCE, 1, Some(1.0), 0.0).is_some()
    };
    assert!(offered("BTC_USDT", "BTC"));
    assert!(offered("FOO_BAR_USDT", "FOO_BAR"));
    assert!(offered("BTCUSD_PERP", "BTC_RP"), "a perpetual's own tail");
    assert!(!offered("BTCUSDT_261225", "BTC_1225"));
}

/// The floor is in dollars: a pair quoted in another currency is valued before it is compared, and
/// one that cannot be valued passes only where there is no floor.
#[test]
fn the_volume_floor_is_in_dollars() {
    let passes =
        |usd, min| Offer::of(row("USDTTRY", "USDT", 900e6), BINANCE, 1, usd, min).map(|o| o.volume);
    assert_eq!(passes(Some(0.02), 20e6), None);
    assert_eq!(passes(Some(0.02), 10e6), Some(18e6));
    assert_eq!(passes(None, 10e6), None);
    assert_eq!(passes(None, 0.0), Some(0.0));
}

/// Nearest first by either side, then the coins whose level is not known, the largest first.
///
/// Breakage: offering the unknown ones as "zero away" fills a fresh installation's grid with coins
/// nobody measured; leaving them out leaves its four-hour grid empty for good.
#[test]
fn coins_without_a_known_level_follow_by_turnover() {
    let (a, b) = (offer(BINANCE, "AAA", 1e6), offer(BINANCE, "BBB", 2e6));
    let (c, d) = (offer(BINANCE, "CCC", 5e6), offer(BINANCE, "DDD", 9e6));
    let known = near(&[(&a, -0.4), (&b, 1.5)]);
    let ranking = Ranking::new(vec![c, b, d, a], known, SortBy::Level);
    assert_eq!(
        markets(&ranking),
        ["AAAUSDT", "BBBUSDT", "DDDUSDT", "CCCUSDT"]
    );
}

/// The other orders go by their own number, whatever the levels say.
#[test]
fn the_other_orders_read_no_level() {
    let mut calm = offer(BINANCE, "CALM", 9e6);
    let mut wild = offer(BINANCE, "WILD", 1e6);
    (calm.range_24h, calm.range_1h) = (2.0, 1.5);
    (wild.range_24h, wild.range_1h) = (40.0, 0.3);
    let known = near(&[(&wild, 0.0)]);
    let by = |sort| {
        let ranking = Ranking::new(vec![calm.clone(), wild.clone()], known.clone(), sort);
        ranking.order[0].market.market.clone()
    };
    assert_eq!(by(SortBy::Volume), "CALMUSDT");
    assert_eq!(by(SortBy::Range24h), "WILDUSDT");
    assert_eq!(by(SortBy::Range1h), "CALMUSDT");
}

/// One coin takes one cell however the exchanges spell it, and the nearer listing takes it.
#[test]
fn a_coin_listed_twice_is_on_the_grid_once() {
    let mut on_binance = offer(BINANCE, "1000PEPE", 5e6);
    let mut on_bybit = offer(BYBIT, "1kPEPE", 4e6);
    on_binance.identity = "PEPE".into();
    on_bybit.identity = "PEPE".into();
    let other = offer(BINANCE, "AAA", 1e6);
    let known = near(&[(&on_binance, 0.3), (&on_bybit, 0.2), (&other, 0.9)]);
    let ranking = Ranking::new(vec![on_binance, on_bybit, other], known, SortBy::Level);
    let cells = fill_cells(&ranking.order, &[], 3);
    let shown: Vec<_> = cells
        .into_iter()
        .map(|ix| ix.map(|ix| ranking.order[ix].market.market.as_str()))
        .collect();
    assert_eq!(shown, [Some("1kPEPEUSDT"), Some("AAAUSDT"), None]);
}

/// Under Auto a coin is shown where its level is nearest, stays there against a slightly nearer
/// one, and a coin nothing is known of goes on fifteen minutes. A chosen timeframe is everybody's.
#[test]
fn the_timeframe_of_a_cell() {
    let coin = offer(BINANCE, "AAA", 1e6);
    let known = HashMap::from([(
        coin.id.clone(),
        Near {
            distance: Some(0.40),
            by_tf: vec![
                (TfId::M5, None),
                (TfId::M15, Some(-0.44)),
                (TfId::H1, Some(0.40)),
                (TfId::H4, Some(3.0)),
            ],
            held: false,
        },
    )]);
    let unknown = offer(BINANCE, "BBB", 1e6);
    let ids = (coin.id.clone(), unknown.id.clone());
    let ranking = Ranking::new(vec![coin, unknown], known, SortBy::Level);
    assert_eq!(ranking.tf(&ids.0, CellTf::Auto, None), TfId::H1);
    assert_eq!(ranking.tf(&ids.0, CellTf::Auto, Some(TfId::M15)), TfId::M15);
    assert_eq!(ranking.tf(&ids.0, CellTf::Auto, Some(TfId::H4)), TfId::H1);
    assert_eq!(ranking.tf(&ids.1, CellTf::Auto, None), TfId::M15);
    assert_eq!(
        ranking.tf(&ids.0, CellTf::One(TfId::H4), Some(TfId::H1)),
        TfId::H4
    );
}

/// Only the order by level reads every market. The others read the ones about to be shown, and
/// those only to find each a timeframe.
#[test]
fn an_order_that_reads_no_level_scans_only_what_it_shows() {
    let offers: Vec<Offer> = (0..50)
        .map(|n| offer(BINANCE, &format!("C{n:02}"), f64::from(100 - n)))
        .collect();
    let scanned = |sort, tf, shown: &[MarketId]| -> Vec<String> {
        to_scan(&offers, sort, tf, 4, shown)
            .into_iter()
            .map(|o| o.coin)
            .collect()
    };
    assert_eq!(scanned(SortBy::Level, CellTf::Auto, &[]).len(), 50);
    let fixed = CellTf::One(TfId::H1);
    assert_eq!(scanned(SortBy::Level, fixed, &[]).len(), 50);
    assert!(scanned(SortBy::Volume, fixed, &[]).is_empty());
    let shown = [offers[2].id.clone(), offers[30].id.clone()];
    assert_eq!(
        scanned(SortBy::Volume, CellTf::Auto, &shown),
        [
            "C00", "C01", "C02", "C03", "C04", "C05", "C06", "C07", "C30"
        ]
    );
}
