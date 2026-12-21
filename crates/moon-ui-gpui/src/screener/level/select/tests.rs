//! Which markets are offered, in which order, and which of them a scan has to read.

use std::collections::HashMap;

use moon_chart::auto_figures::rank::fill_cells;
use moon_chart::auto_figures::scan::Sought;
use moon_core::config::WindowLayout;
use moon_core::config::auto_figures::TfId;
use moon_core::feed::ExchangeId;
use moon_core::market::ScreenerRow;

use super::super::prefs::{CellTf, Grid, Prefs, SortBy};
use super::{MarketId, Near, Offer, Ranking, most_volatile, to_scan, to_top_up};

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
    let ranking = Ranking::new(vec![c, b, d, a], known, SortBy::Level, false);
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
        let ranking = Ranking::new(vec![calm.clone(), wild.clone()], known.clone(), sort, false);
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
    let ranking = Ranking::new(
        vec![on_binance, on_bybit, other],
        known,
        SortBy::Level,
        false,
    );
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
            judged: true,
            held: false,
        },
    )]);
    let unknown = offer(BINANCE, "BBB", 1e6);
    let ids = (coin.id.clone(), unknown.id.clone());
    let ranking = Ranking::new(vec![coin, unknown], known, SortBy::Level, false);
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
    let shipped = Prefs::saved(&WindowLayout::default());
    let prefs = |sort, tf| Prefs {
        sort,
        tf,
        grid: Grid::ALL[0],
        ..shipped.clone()
    };
    let scanned = |sort, tf, shown: &[MarketId]| -> Vec<String> {
        to_scan(&offers, &prefs(sort, tf), shown)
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
    // An event is looked for on every market, whatever the order.
    let sought = Prefs {
        event: Some(Sought::Breakout),
        ..prefs(SortBy::Volume, fixed)
    };
    assert_eq!(to_scan(&offers, &sought, &[]).len(), 50);
}

/// With an event chosen only the coins that show it are ranked, in the order chosen; one whose event
/// is over has no distance and gives its cell up although it is still the most traded. None showing
/// it is an answer, not an exchange without markets.
#[test]
fn an_event_leaves_only_the_coins_that_show_it() {
    let [a, b, c] = [("AAA", 9e6), ("BBB", 5e6), ("CCC", 1e6)].map(|(n, v)| offer(BINANCE, n, v));
    let offers = vec![a.clone(), b.clone(), c.clone()];
    let mut shown = near(&[(&b, 2.0), (&c, -0.5)]);
    shown.insert(a.id.clone(), Near::default());
    let by = |sort| Ranking::new(offers.clone(), shown.clone(), sort, true);
    assert_eq!(markets(&by(SortBy::Volume)), ["BBBUSDT", "CCCUSDT"]);
    assert_eq!(markets(&by(SortBy::Level)), ["CCCUSDT", "BBBUSDT"]);
    let held = [Some((a.id.clone(), TfId::M15)), None, None, None];
    let laid = by(SortBy::Volume);
    let laid = laid.lay_out(&held, CellTf::Auto, 4);
    let coins: Vec<_> = laid
        .iter()
        .flatten()
        .map(|(o, _)| o.coin.as_str())
        .collect();
    assert_eq!(coins, ["BBB", "CCC"]);

    let nowhere = Ranking::new(offers.clone(), HashMap::new(), SortBy::Level, true);
    assert!(nowhere.order.is_empty() && nowhere.has_offers() && !nowhere.has_history());
    let quiet = Near {
        judged: true,
        ..Near::default()
    };
    let quiet = HashMap::from([(a.id.clone(), quiet), (b.id.clone(), Near::default())]);
    let nowhere = Ranking::new(offers, quiet, SortBy::Level, true);
    assert!(nowhere.order.is_empty() && nowhere.has_history());
    assert!(!Ranking::new(Vec::new(), HashMap::new(), SortBy::Level, true).has_offers());
}

/// The coins of `offers`, each once, in name order.
fn coins(offers: &[Offer]) -> Vec<&str> {
    let mut coins: Vec<_> = offers.iter().map(|o| o.identity.as_str()).collect();
    coins.sort_unstable();
    coins.dedup();
    coins
}

/// The limit counts coins, not listings: a coin on two exchanges takes one place, by the wider of
/// its two ranges, and both stay on offer. Zero is all of them, and equal coins at the edge are
/// chosen by name, so the grid does not swap them from minute to minute.
///
/// Breakage: counting offers — a limit of ten on five exchanges would be two coins — or taking the
/// tie in the order the exchanges answered.
#[test]
fn the_limit_takes_the_most_volatile_coins() {
    let moving = |exchange, coin: &str, range| Offer {
        range_24h: range,
        ..offer(exchange, coin, 1e9)
    };
    let mut offers = vec![
        moving(BYBIT, "C", 5.0),
        moving(BINANCE, "D", f64::NAN),
        moving(BINANCE, "A", 1.0),
        moving(BYBIT, "A", 9.0),
        moving(BINANCE, "B", 5.0),
    ];
    let pick = |offers: &[Offer], n| most_volatile(offers.to_vec(), n);
    assert_eq!(pick(&offers, 0).len(), 5);
    assert_eq!(pick(&offers, 99).len(), 5);
    let one = pick(&offers, 1);
    assert_eq!((one.len(), coins(&one)), (2, vec!["A"]));
    assert_eq!(coins(&pick(&offers, 2)), ["A", "B"]);
    offers.reverse();
    assert_eq!(coins(&pick(&offers, 2)), ["A", "B"]);
    assert_eq!(coins(&pick(&offers, 3)), ["A", "B", "C"]);

    // Fewer coins than the grid has cells: the rest of it is empty, whatever the order.
    let ranking = Ranking::new(pick(&offers, 2), HashMap::new(), SortBy::Volume, false);
    let laid = ranking.lay_out(&[], CellTf::Auto, 4);
    assert_eq!(laid.iter().filter(|cell| cell.is_some()).count(), 2);
    assert!(laid[2].is_none() && laid[3].is_none());
}

/// From one minute to the next a coin keeps its cell and its timeframe while it ranks high enough;
/// a grid that starts over is in the ranking's order from the first cell.
#[test]
fn a_grid_that_starts_over_is_in_order() {
    let offers: Vec<Offer> = (0..6)
        .map(|n| offer(BINANCE, &format!("C{n}"), f64::from(100 - n)))
        .collect();
    let ranking = Ranking::new(offers.clone(), HashMap::new(), SortBy::Volume, false);
    let laid = |held: &[Option<(MarketId, TfId)>]| -> Vec<(String, TfId)> {
        let cells = ranking.lay_out(held, CellTf::Auto, 4);
        cells
            .into_iter()
            .flatten()
            .map(|(offer, tf)| (offer.coin.clone(), tf))
            .collect()
    };
    // C5 still ranks within one and a half grids.
    let held = [Some((offers[5].id.clone(), TfId::H4)), None];
    let place = |n: usize, tf| (format!("C{n}"), tf);
    let m15 = TfId::M15;
    assert_eq!(
        laid(&held),
        [
            place(5, TfId::H4),
            place(0, m15),
            place(1, m15),
            place(2, m15)
        ]
    );
    assert_eq!(laid(&[]), [0, 1, 2, 3].map(|n| place(n, m15)));
}

/// History is topped up for the most volatile coins only, a hundred at most, and for none when the
/// grid chooses from all of them.
///
/// Breakage: "all coins" asking the exchanges for the history of thousands.
#[test]
fn only_a_limited_choice_is_topped_up() {
    let offers: Vec<Offer> = (0..300)
        .map(|n| Offer {
            range_24h: f64::from(n),
            ..offer(BINANCE, &format!("C{n:03}"), 1.0)
        })
        .collect();
    let topped = |coins| {
        let prefs = Prefs {
            most_volatile: coins,
            ..Prefs::saved(&WindowLayout::default())
        };
        to_top_up(&most_volatile(offers.clone(), coins), &prefs)
    };
    assert!(topped(0).is_empty());
    assert_eq!(topped(50).len(), 50);
    let most = topped(250);
    assert_eq!(most.len(), 100);
    assert!(most.contains(&offers[299].id) && !most.contains(&offers[199].id));
}
