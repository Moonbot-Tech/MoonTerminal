use super::super::bin::tests::Raw;
use super::super::tests::{Bench, HOUR, MINUTE, NOON, hints, market, on};
use super::*;

const NOW_ISH: i64 = NOON + 3 * HOUR;

fn chart(name: &'static str, coin: &'static str, market_name: &'static str) -> Chart {
    let raw = Raw {
        name,
        coin,
        market: market_name,
        ..Raw::of(&market(NOON, NOON + MINUTE, 100.0), 0)
    };
    read(&raw.bytes(), NOW_ISH).unwrap()
}

/// An exchange calls its markets in its own way, and takes no other's name for one of its own.
#[test]
fn a_market_belongs_where_it_is_spelled_so() {
    let everywhere = [
        "2:00000000",
        "3:00000000",
        "4:00000000",
        "6:00000000",
        "8:00000000",
        "9:00000000",
        "12:00000000",
        "13:00000000",
        "13:c4a1e8e0",
        "14:00000000",
        "15:00000000",
    ];
    let own = |market: &'static str| -> Vec<&str> {
        let chart = chart("USDT-X", "X", market);
        let own = |key: &&str| own_market(&chart, key).as_deref() == Some(market);
        everywhere.into_iter().filter(own).collect()
    };
    assert_eq!(own("BTCUSDT"), ["2:00000000", "3:00000000", "4:00000000"]);
    assert_eq!(own("BTCUSDT_260925"), ["3:00000000", "4:00000000"]);
    assert_eq!(own("BTCPERP"), ["2:00000000", "13:00000000"]);
    assert_eq!(own("BTCUSD_PERP"), ["6:00000000"]);
    assert_eq!(own("BTC_USDT"), ["8:00000000", "9:00000000"]);
    assert_eq!(own("BTC-USDT"), ["14:00000000"]);
    assert_eq!(own("BTC-USDT-SWAP"), ["15:00000000"]);
    assert_eq!(own("@206"), ["12:00000000"]);
    assert_eq!(own("BTC"), ["13:00000000"]);
    assert_eq!(own("xyz:BIRD"), ["13:c4a1e8e0"]);
    // A quote the parser does not know is told by Moonbot's own name.
    let euro = super::tests::chart("EUR-BTC", "BTC", "BTCEUR");
    assert!(own_market(&euro, "3:00000000").is_some());
    assert!(own_market(&euro, "8:00000000").is_none());
    // What is no key of the stores is no exchange, however a file states it.
    let chart = chart("USDT-X", "X", "BTCUSDT");
    for key in [
        "",
        "4",
        "4:0",
        "4:0000000G",
        "999:00000000",
        "../4:00000000",
    ] {
        assert_eq!(own_market(&chart, key), None, "{key}");
    }
}

/// Before its nineteenth version a file has Moonbot's name of the market only.
#[test]
fn an_old_files_market_is_spelled_for_the_exchange() {
    let chart = chart("USDT-BTC", "BTC", "");
    let own = |key| own_market(&chart, key).unwrap();
    assert_eq!(own("4:00000000"), "BTCUSDT");
    assert_eq!(own("9:00000000"), "BTC_USDT");
    assert_eq!(own("14:00000000"), "BTC-USDT");
    assert_eq!(own("15:00000000"), "BTC-USDT-SWAP");
}

/// A day Moonbot converts from an archive has the exchange's own name of the market where every other
/// file has Moonbot's, and nothing in the field for the exchange's.
#[test]
fn an_archives_day_is_of_the_market_it_names() {
    let own = |name, coin, key| {
        let raw = Raw {
            name,
            coin,
            market: "",
            ..Raw::of(&market(NOON, NOON + MINUTE, 100.0), 0)
        };
        own_market(&chart_of(&raw.bytes(), None, NOW_ISH).unwrap(), key).unwrap()
    };
    assert_eq!(own("BTCUSDT", "BTC", "4:00000000"), "BTCUSDT");
    assert_eq!(own("BTC_USDT", "BTC", "9:00000000"), "BTC_USDT");
    assert_eq!(own("BTC-USDT", "BTC", "14:00000000"), "BTC-USDT");
    assert_eq!(own("BTC-USDT-SWAP", "BTC", "15:00000000"), "BTC-USDT-SWAP");
    assert_eq!(own("BTCUSDT_260925", "BTC", "4:00000000"), "BTCUSDT_260925");
    // Out of a local file Moonbot takes the whole name for the coin where the quote is another.
    assert_eq!(own("BTCUSDC", "BTCUSDC", "2:00000000"), "BTCUSDC");
    assert_eq!(own("BTCEUR", "BTCEUR", "2:00000000"), "BTCEUR");
}

fn found_in(bench: &Bench, name: &str, raw: &Raw, exchanges: &[&str], zone: i32) -> Found {
    let path = bench.path().join(name);
    std::fs::write(&path, raw.bytes()).unwrap();
    let exchanges: Vec<String> = exchanges.iter().map(|key| key.to_string()).collect();
    let zone = |_| zone;
    let look = look(&[path], &hints(&exchanges, &zone), &bench.stores, &on).unwrap();
    look.items[0].found.clone().unwrap()
}

const SAVED: &str = "BinanceF_USDT-BTC_15-11-2026 14-00-00_0.bin";
const CUT: &str = "Demo_BTC 15-11-2026 14-00.bin";

#[test]
fn what_a_file_does_not_say_is_only_guessed() {
    let bench = Bench::new();
    let tape = market(NOON, NOON + 10 * MINUTE, 100.0);
    let raw = Raw {
        ticker: vec![NOON as f64],
        ..Raw::of(&tape, 0)
    };
    let (binance, bybit) = ("4:00000000", "2:00000000");
    let saved = found_in(&bench, SAVED, &raw, &[binance, bybit], 120);
    assert_eq!(saved.origin, Origin::SavedChart);
    assert_eq!(saved.exchange, Said::Known(binance.into()));
    assert_eq!(saved.clock, Said::Guess(120));
    assert_eq!((saved.check, saved.held_ms), (Check::NotChecked, Some(0)));
    let raw = Raw::of(&tape, 0);
    let cut = found_in(&bench, CUT, &raw, &[binance, bybit], 120);
    assert_eq!(
        (cut.origin, cut.exchange),
        (Origin::CutPiece, Said::Unknown)
    );
    // The only exchange here that spells a market so.
    let cut = found_in(&bench, CUT, &raw, &[binance, "9:00000000"], 0);
    assert_eq!(cut.exchange, Said::Guess(binance.into()));
    let archive = "Binance_BTC_futures 15-11-2026.bin";
    let day = found_in(&bench, archive, &raw, &[bybit], 120);
    assert_eq!((day.origin, day.clock), (Origin::Archive, Said::Known(0)));
    assert_eq!(day.exchange, Said::Known(binance.into()));
}

/// The terminal keeps candles of every market a core lists, and they tell both.
#[test]
fn prices_tell_the_exchange_and_the_clock() {
    let bench = Bench::new();
    let (binance, bybit) = ("4:00000000", "2:00000000");
    let day = |level| market(NOON - 15 * HOUR, NOON + 15 * HOUR, level);
    bench.candles(binance, "BTCUSDT", 5, &day(100.0));
    bench.candles(bybit, "BTCUSDT", 5, &day(100.3));
    let tape = market(NOON, NOON + 20 * MINUTE, 100.3);
    let held = super::super::Stretch {
        exchange: bybit.into(),
        ..super::super::tests::stretch(NOON, NOON + 5 * MINUTE - 1)
    };
    bench.tape(&held, &tape);
    let found = found_in(&bench, CUT, &Raw::of(&tape, 180), &[binance, bybit], 0);
    assert_eq!(found.exchange, Said::Guess(bybit.into()));
    assert_eq!(found.clock, Said::Guess(180));
    assert_eq!(found.check, Check::Agrees);
    assert_eq!(found.utc(180), (NOON, NOON + 20 * MINUTE - 1));
    assert_eq!(
        (found.held_ms, found.covered_ms),
        (Some(5 * MINUTE), 20 * MINUTE)
    );
}
