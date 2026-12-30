use std::collections::BTreeSet;
use std::sync::Arc;

use super::{
    List, Listed, found, in_order, list_of, markets_of, names_text, one_line, shown, tick_list,
};

fn of(market: &str, coin: &str, turnover: Option<f64>) -> Listed {
    Listed {
        market: market.into(),
        coin: coin.into(),
        identity: coin.into(),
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

/// Binance Futures, with a coin whose market is not spelled by its name.
const BINANCE: &str = "4:00000000";

fn three() -> [Listed; 3] {
    [
        of("BTCUSDT", "BTC", None),
        of("ETHUSDT", "ETH", None),
        // As Binance sends it: the token keeps the multiplier, only the identity is the coin.
        Listed {
            identity: "BONK".into(),
            ..of("1000BONKUSDT", "1000BONK", None)
        },
    ]
}

fn set(markets: &[&str]) -> BTreeSet<String> {
    markets.iter().map(|of| of.to_string()).collect()
}

/// A list adds its coins to the ticked ones; one word ticks nothing.
///
/// Mutation: replace the ticks instead of adding, drop the unlisted name, or take one word for a
/// list, and a half-typed `ET` gets ticked.
#[test]
fn a_typed_list_is_ticked_beside_the_ticked_ones() {
    let listed = three();
    let mut picked = set(&["XRPUSDT"]);
    for word in ["ET", " ETH ", "eth,", "", "btc, BTC"] {
        assert!(!tick_list(&mut picked, word, BINANCE, &listed), "{word}");
    }
    assert_eq!(picked, set(&["XRPUSDT"]));
    assert!(tick_list(&mut picked, "btc, eth;gone", BINANCE, &listed));
    assert_eq!(picked, set(&["XRPUSDT", "BTCUSDT", "ETHUSDT", "GONEUSDT"]));
}

/// A coin of the list is ticked as the list has it, and a market typed whole is left alone.
///
/// Mutation: take the parsed market as it is, and `BONK` asks for `BONKUSDT`, which is nowhere;
/// redirect every unlisted market by its coin, and a typed `BTCUSDC` becomes the USDT one.
#[test]
fn a_name_of_the_list_is_its_market() {
    let listed = three();
    let list = |search: &str| list_of(search, BINANCE, &listed).unwrap_or_default();
    assert_eq!(list("bonk btc"), ["1000BONKUSDT", "BTCUSDT"]);
    assert_eq!(list("1000bonk, BONK"), ["1000BONKUSDT"]);
    // `BONKUSDT` is inside the whole market typed beside it, and is still the coin `BONK`.
    assert_eq!(list("1000BONKUSDT, BONK"), ["1000BONKUSDT"]);
    assert_eq!(list("btcusdc, ethusdt"), ["BTCUSDC", "ETHUSDT"]);
}

/// While a list is typed the rows are its coins and nothing else; a search is as before.
#[test]
fn the_rows_are_the_coins_of_a_typed_list() {
    let listed = three();
    let picked = set(&["OLDUSDT"]);
    let rows = |search: &str| -> Vec<String> {
        let rows = shown(&listed, &picked, search, BINANCE).into_iter();
        rows.map(|of| of.market).collect()
    };
    assert_eq!(rows("eth, gone, btc"), ["ETHUSDT", "GONEUSDT", "BTCUSDT"]);
    assert_eq!(rows("bt"), ["OLDUSDT", "BTCUSDT"]);
    assert_eq!(rows("gone"), ["GONEUSDT", "OLDUSDT"]);
    assert_eq!(rows("").len(), 4);
}

/// Lines of a paste stay apart; a single line is left to the input.
#[test]
fn pasted_lines_are_kept_apart() {
    assert_eq!(
        one_line("BTC\nETH\r\n\r\n XRP \n").as_deref(),
        Some("BTC ETH XRP")
    );
    assert_eq!(one_line("BTC\r\n").as_deref(), Some("BTC"));
    assert_eq!(one_line("BTC, ETH"), None);
}
