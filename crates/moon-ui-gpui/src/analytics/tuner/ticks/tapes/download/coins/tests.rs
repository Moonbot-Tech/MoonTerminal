use std::sync::Arc;

use super::{List, Listed, found, in_order, markets_of, names_text};

fn of(market: &str, coin: &str, turnover: Option<f64>) -> Listed {
    Listed {
        market: market.into(),
        coin: coin.into(),
        turnover,
    }
}

/// A coin is spelled as its exchange spells a market, and a market's own name is left alone.
///
/// Mutation: take a name for a market because it ends with any quote, and `WBTC` is asked for as the
/// market of W against BTC, which is nowhere.
#[test]
fn typed_coins_become_the_markets_of_their_exchange() {
    let typed = "bnt, RLC;wbtc  PYUSD bnt";
    let binance = ["BNTUSDT", "RLCUSDT", "WBTCUSDT", "PYUSDUSDT"];
    assert_eq!(markets_of(typed, "4:00000000"), binance);
    assert_eq!(markets_of("bnt", "9:00000000"), ["BNT_USDT"]);
    assert_eq!(markets_of("bnt", "15:00000000"), ["BNT-USDT-SWAP"]);
    assert_eq!(markets_of("bnt", "14:00000000"), ["BNT-USDT"]);
    assert_eq!(markets_of("btc", "6:00000000"), ["BTCUSD_PERP"]);
    for (whole, exchange) in [
        ("RLCUSDC", "4:00000000"),
        ("BTCTUSD", "3:00000000"),
        ("ETH_BTC", "8:00000000"),
        ("BTC-USDT-SWAP", "15:00000000"),
        ("BTCUSD_PERP", "6:00000000"),
        ("BTCPERP", "2:00000000"),
    ] {
        assert_eq!(markets_of(whole, exchange), [whole]);
    }
    assert!(markets_of(" , ;", "4:00000000").is_empty());
}

/// The top is of the turnover, and one that is not known is not taken for a large one.
#[test]
fn the_most_traded_stand_first_and_once() {
    let listed = in_order(vec![
        of("BUSDT", "B", Some(5.0)),
        of("AUSDT", "A", None),
        of("CUSDT", "C", Some(9.0)),
        of("BUSDT", "B", Some(5.0)),
        of("DUSDT", "D", Some(0.0)),
    ]);
    let order: Vec<&str> = listed.iter().map(|of| of.coin.as_str()).collect();
    assert_eq!(order, ["C", "B", "D", "A"]);
}

#[test]
fn a_search_finds_by_the_coin_and_by_the_market() {
    let listed = [of("1000BONKUSDT", "BONK", None), of("RLCUSDT", "RLC", None)];
    let names = |search: &str| -> Vec<String> {
        let found = found(&listed, search).into_iter();
        found.map(|of| of.coin.clone()).collect()
    };
    assert_eq!(names("bon"), ["BONK"]);
    assert_eq!(names("1000b"), ["BONK"]);
    assert_eq!(names(" "), ["BONK", "RLC"]);
    assert!(names("zzz").is_empty());
}

#[test]
fn many_coins_are_counted_and_a_few_named() {
    let _locale = crate::test_locale::force("en");
    let listed: Arc<[Listed]> = [of("1000BONKUSDT", "BONK", None)].into();
    let list = List::Known(listed);
    let markets = |of: &[&str]| -> Vec<String> { of.iter().map(|of| of.to_string()).collect() };
    let text = |of: &[&str]| names_text(&markets(of), &list, "4:00000000");
    assert_eq!(text(&["1000BONKUSDT", "RLCUSDT"]), "BONK, RLC");
    assert_eq!(
        text(&["AUSDT", "BUSDT", "CUSDT", "DUSDT", "EUSDT"]),
        "A, B, C and 2 more"
    );
}
