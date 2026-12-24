//! The list over a made-up store and report.

use super::super::fixtures;
use super::*;
use crate::market::trade_replay::Coverage;

const EXCHANGE: &str = "4:00000000";

fn held(markets: &[(&str, &str, &[(i64, i64)])]) -> KeepMap {
    let filed = markets.iter().map(|&(exchange, market, spans)| {
        let spans = Coverage::from_spans(spans.iter().copied());
        ((exchange.to_string(), market.to_string()), spans)
    });
    filed.collect()
}

/// The coin by the market's name alone.
fn named(_exchange: &str, market: &str) -> Option<String> {
    Some(crate::symbol::coin_of_market(market).into())
}

fn bounds(tapes: &[Tape]) -> Vec<(&str, i64, i64)> {
    let mut out = Vec::new();
    for tape in tapes {
        out.push((&*tape.market, tape.from_ms, tape.to_ms));
    }
    out
}

fn traded(coin: &str, core_uid: u64, (buy_ms, close_ms): (i64, i64)) -> Deal {
    Deal {
        coin: coin.into(),
        core_uid,
        buy_ms,
        close_ms,
        ..fixtures::deal()
    }
}

/// A tape that reaches into the period is listed whole, the latest first, and only of the markets
/// asked for.
#[test]
fn the_period_takes_tapes_whole() {
    let store = held(&[
        (
            EXCHANGE,
            "XALPHAUSDT",
            &[(0, 99), (100, 500), (900, 1_000), (3_000, 3_100)],
        ),
        (EXCHANGE, "XBETAUSDT", &[(950, 960)]),
        ("2:00000000", "XALPHAUSDT", &[(950, 960)]),
    ]);
    let wanted = |exchange: &str, market: &str| {
        named(exchange, market).filter(|coin| exchange == EXCHANGE && coin == "XALPHA")
    };
    let tapes = tapes_of(&store, (500, 3_000), wanted);
    assert_eq!(
        bounds(&tapes),
        [("XALPHAUSDT", 900, 1_000), ("XALPHAUSDT", 0, 500)]
    );
    assert_eq!(tapes[1].len_ms(), 501);
}

/// One tape carries the trades of every core and strategy on it; a long position marks the two
/// tapes its ends are on and none between them; a trade of another exchange marks nothing.
#[test]
fn trades_mark_the_tapes_their_ends_are_on() {
    let store = held(&[
        (
            EXCHANGE,
            "XALPHAUSDT",
            &[(0, 500), (600, 700), (900, 1_000)],
        ),
        (EXCHANGE, "XALPHAUSDC", &[(0, 500)]),
        ("2:00000000", "XALPHAUSDT", &[(0, 500)]),
    ]);
    let tapes = tapes_of(&store, (0, 2_000), named);
    let deals = DealsRead {
        deals: vec![
            traded("XALPHA_RP", 7, (100, 200)),
            traded("XALPHA", 7, (400, 950)),
            traded("XALPHA", 8, (450, 550)),
            traded("XALPHA", 9, (100, 200)),
        ],
        ..DealsRead::default()
    };
    let place = |deal: &Deal| {
        let market = (deal.core_uid != 8).then(|| "XALPHAUSDT".to_string());
        (deal.core_uid != 9).then(|| Place {
            exchange_key: EXCHANGE.into(),
            market,
        })
    };
    let list = marked(tapes, deals, place);
    let marks = |exchange: &str, market: &str, from_ms: i64| {
        let mut tapes = list.tapes.iter();
        let found = tapes.find(|tape| {
            (&*tape.exchange_key, &*tape.market, tape.from_ms) == (exchange, market, from_ms)
        });
        found.expect("listed").marks.clone()
    };
    assert_eq!(marks(EXCHANGE, "XALPHAUSDT", 0), [0, 1, 2]);
    assert!(marks(EXCHANGE, "XALPHAUSDT", 600).is_empty());
    assert_eq!(marks(EXCHANGE, "XALPHAUSDT", 900), [1]);
    // A core that is not at hand names no market: its trade is on each of the coin's.
    assert_eq!(marks(EXCHANGE, "XALPHAUSDC", 0), [2]);
    assert!(marks("2:00000000", "XALPHAUSDT", 0).is_empty());
}

/// A market the core calls by another coin than its name says is found by the market, and its tapes,
/// marked or not, take the coin the trades were filed under.
#[test]
fn a_coin_is_what_the_core_calls_it() {
    let store = held(&[(EXCHANGE, "1000XALPHAUSDT", &[(0, 500), (600, 700)])]);
    let deals = DealsRead {
        deals: vec![traded("1kXALPHA_RP", 7, (100, 200))],
        ..DealsRead::default()
    };
    let place = |_: &Deal| {
        Some(Place {
            exchange_key: EXCHANGE.into(),
            market: Some("1000XALPHAUSDT".into()),
        })
    };
    let list = marked(tapes_of(&store, (0, 1_000), named), deals, place);
    let told = list
        .tapes
        .iter()
        .map(|tape| (&*tape.coin, tape.marks.len()));
    assert_eq!(told.collect::<Vec<_>>(), [("1kXALPHA", 0), ("1kXALPHA", 1)]);
}

/// The badges count by kind and side; the exchange's deltas are those read while the tape ran, on
/// any market of it.
#[test]
fn a_tape_tells_its_badges_and_the_exchanges_deltas() {
    let store = held(&[(EXCHANGE, "XALPHAUSDT", &[(100, 500)])]);
    let of = |strategy_id, is_short, coin: &str, at, h1| {
        let mut deal = traded(coin, 7, (at, at + 10));
        (deal.strategy_id, deal.is_short) = (strategy_id, is_short);
        (deal.deltas.market1h, deal.deltas.market24h) = (h1, h1 * 10.0);
        deal
    };
    let deals = DealsRead {
        deals: vec![
            of(1, false, "XBETA", 50, 9.0),
            of(1, false, "XALPHA", 100, 0.5),
            of(2, false, "XALPHA", 200, 0.0),
            of(1, true, "XALPHA", 300, -0.5),
            of(2, false, "XALPHA", 400, 0.0),
            of(1, false, "XBETA", 500, 0.25),
        ],
        ..DealsRead::default()
    };
    let place = |_: &Deal| {
        Some(Place {
            exchange_key: EXCHANGE.into(),
            market: None,
        })
    };
    let mut list = marked(tapes_of(&store, (0, 1_000), named), deals, place);
    let head = HeadRow {
        core_uid: 7,
        strategy_id: 1,
        name: String::new(),
        kind: String::new(),
        kind_ordinal: 18,
        folder_path: String::new(),
        is_short: false,
    };
    list.strategies.insert((1, 7), head);
    let badge = |kind, is_short, trades| Badge {
        kind,
        is_short,
        trades,
    };
    let tape = &list.tapes[0];
    assert_eq!(
        list.badges(tape),
        [badge(0, false, 2), badge(18, false, 1), badge(18, true, 1)]
    );
    let deltas = |at_ms, h1: f64| MarketDeltas {
        at_ms,
        h1,
        h24: h1 * 10.0,
    };
    // A trade filed with neither delta says nothing of them.
    assert_eq!(
        list.market_deltas(tape),
        [deltas(100, 0.5), deltas(300, -0.5), deltas(500, 0.25)]
    );
}

/// After a cleaning of the whole file the tapes it cut or dropped are counted off what is held; one
/// that has grown is still whole.
///
/// Mutation: ask by the market alone, and a count runs into tapes the store has let go.
#[test]
fn tapes_a_cleaning_took_are_counted() {
    let before = held(&[(EXCHANGE, "XALPHAUSDT", &[(100, 500), (900, 990)])]);
    let tapes = tapes_of(&before, (0, 1_000), named);
    let tapes: Vec<&Tape> = tapes.iter().collect();
    let lost = |markets| not_in(&held(markets), &tapes);
    assert_eq!(lost(&[(EXCHANGE, "XALPHAUSDT", &[(50, 990)])]), 0);
    assert_eq!(lost(&[(EXCHANGE, "XALPHAUSDT", &[(100, 500)])]), 1);
    assert_eq!(lost(&[(EXCHANGE, "XALPHAUSDT", &[(101, 500)])]), 2);
    assert_eq!(lost(&[]), 2);
}
