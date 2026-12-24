//! The tuner's path over the bench: the same trades as its own deals, prints and candles, with
//! nothing taken from the requests but the prints.

use std::collections::{BTreeSet, HashMap};

use moon_backtest::library::Installer;
use moon_backtest::tuner::history::Btc;
use moon_backtest::tuner::{Backtest, DealRun, History, Inputs, Missing, Profile};
use moon_market_record::candles::{ChartCandle, aggregate_trades};
use moon_market_record::venue::{Brand, MarketKind, Venue};
use moon_tape_model::coverage::Coverage;
use moon_tape_model::tape::Tick;
use moon_tape_model::threshold_search::SearchHandle;
use moon_tape_model::ticks::{Deal, Deltas, fixtures};
use serde_json::Value;

use crate::body::Body;
use crate::path;

/// One trade of the bench.
pub struct Row {
    pub name: String,
    pub deal: Deal,
    pub values: HashMap<String, String>,
}

/// A value in strategy spelling, as the terminal reads it off a stored version.
fn spelled(value: &Value) -> String {
    match value {
        Value::Bool(on) => if *on { "YES" } else { "NO" }.into(),
        Value::String(text) => text.clone(),
        value => value.to_string(),
    }
}

/// Every `nth` trade of the bench.
pub fn rows(nth: usize) -> Vec<Row> {
    let mut files: Vec<_> = std::fs::read_dir(path("MOON_BACKTEST_BENCH").join("facts"))
        .expect("the bench's facts")
        .map(|entry| entry.expect("a directory entry").path())
        .collect();
    files.sort();
    (files.iter().step_by(nth).enumerate())
        .map(|(at, file)| {
            let text = std::fs::read(file).expect("a fact");
            let all: Value = serde_json::from_slice(&text).expect("a fact's JSON");
            let fact = &all["fact"];
            let num = |key: &str| fact[key].as_f64().unwrap_or(0.0);
            let int = |key: &str| fact[key].as_i64().expect("a stamp");
            Row {
                name: file.file_stem().unwrap().to_string_lossy().into(),
                deal: Deal {
                    report_uid: at as i64 + 1,
                    strategy_id: all["id"].as_str().unwrap().parse::<u64>().unwrap() as i64,
                    core_name: all["core"].as_str().unwrap().into(),
                    core_uid: all["core"].as_str().unwrap()[4..].parse().unwrap(),
                    kind: all["kind"].as_str().unwrap().into(),
                    coin: fact["coin"].as_str().unwrap().into(),
                    buy_ms: int("buydatems"),
                    buy_set_ms: Some(int("buysetdatems")),
                    close_ms: int("closedatems"),
                    buy_price: num("buyprice"),
                    sell_price: num("sellprice"),
                    is_short: int("isshort") != 0,
                    leverage: Some(num("lev")),
                    sell_reason: fact["sellreason"].as_str().unwrap_or("").into(),
                    deltas: Deltas {
                        market1h: num("exchange1hdelta"),
                        market24h: num("exchange24hdelta"),
                        ..Deltas::default()
                    },
                    ..fixtures::deal()
                },
                values: (all["fields"].as_object().unwrap().iter())
                    .map(|(key, value)| (key.clone(), spelled(value)))
                    .collect(),
            }
        })
        .collect()
}

/// Candles folded from the four points a candle the bench has them as.
fn candles(points: &[Tick], tf_ms: i64) -> Vec<ChartCandle> {
    let mut out = Vec::new();
    aggregate_trades(points, tf_ms, &mut out);
    out
}

/// One trade's run as the terminal would make it.
pub fn run(row: &Row, profile: &Profile) -> Result<DealRun, Missing> {
    let file = format!("requests/{}a.bin", row.name);
    let bytes = std::fs::read(path("MOON_BACKTEST_BENCH").join(file)).expect("a request");
    let body = Body::decode(&bytes);
    let trade = body.setup.trade;
    let (from, to) = (trade.from.us() / 1000, trade.to.us() / 1000 - 1);
    let [coin, btc] = &body.prints[..] else {
        panic!("a coin's prints and BTC's");
    };
    let real = coin.partition_point(|tick| tick.time_ms < from as f64);
    let ticks = &coin[real..];
    let history = History {
        coin: candles(&coin[..real], 300_000),
        btc: Some(Btc {
            fives: candles(btc, 300_000),
            minutes: candles(btc, 60_000),
        }),
    };
    DealRun::new(&Inputs {
        deal: &row.deal,
        venue: Some(Venue {
            brand: Brand::Binance,
            kind: MarketKind::Futures,
        }),
        ticks,
        covered: &Coverage::one((from, to)),
        history: &history,
        profile,
    })
}

/// How many trades of the bench are repeated; the shares by kind are printed.
fn trust(rows: &[Row], profile: &Profile) -> (usize, usize) {
    let library = Installer::new(path("MOON_BACKTEST_DIR"))
        .open()
        .expect("the library");
    let by_id = |deal: &Deal| &rows[deal.report_uid as usize - 1];
    let backtest = Backtest::new(library, rows.iter().map(|row| &row.deal), |deal| {
        run(by_id(deal), profile)
    });
    let kinds: BTreeSet<&str> = rows.iter().map(|row| &*row.deal.kind).collect();
    let (mut entries, mut exits) = (0, 0);
    println!("{} deals, seed {}", rows.len(), profile.seed);
    for kind in kinds {
        let of = rows.iter().filter(|row| row.deal.kind == kind);
        let asked: Vec<_> = of.map(|row| (&row.deal, &row.values)).collect();
        let started = std::time::Instant::now();
        let trust = backtest.trust(&asked, &SearchHandle::new());
        println!("  {kind:9} {trust:?} in {:?}", started.elapsed());
        entries += trust.entries;
        exits += trust.exits;
    }
    (entries, exits)
}

/// Every nth trade, `MOON_BACKTEST_NTH`; all of them without it.
fn nth() -> usize {
    std::env::var("MOON_BACKTEST_NTH").map_or(1, |n| n.parse().expect("a number"))
}

/// The tuner's path repeats the bench as well as the requests the engine was measured by
/// (2026-12-23, build 20261223014642: MoonShot 988 entries and 495 exits of 1137, MoonHook 566 and
/// 348 of 810, Spread 835 and 670 of 997), to the one in a hundred another seed moves.
#[test]
#[ignore = "needs MOON_BACKTEST_DIR and MOON_BACKTEST_BENCH with facts"]
fn repeats_the_bench() {
    let rows = rows(nth());
    for seed in [42, 43] {
        let profile = Profile {
            seed,
            ..Profile::default()
        };
        let (entries, exits) = trust(&rows, &profile);
        if nth() == 1 {
            assert!(entries >= 2_389 * 99 / 100 && exits >= 1_513 * 99 / 100);
        }
    }
}
