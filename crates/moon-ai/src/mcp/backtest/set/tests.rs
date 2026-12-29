//! Sets on the tapes of a copy of a host's data.

use moon_core::config::paths;
use moon_core::db::backtest_sets::{SetMarket, Stretch as Held};
use serde_json::{Value, json};

use super::super::plan;
use super::*;

/// A collection gives the parts it holds and tells what is not there; a rule gives the tapes it lists
/// but those left unplayed; a selection narrows either.
///
/// `MOON_AI_BACKTEST`: as `super::super::tests::runs_over_recorded_tapes` has it.
#[test]
#[ignore = "needs MOON_AI_BACKTEST"]
fn sets_over_recorded_tapes() {
    let asked: Value = serde_json::from_str(&std::env::var("MOON_AI_BACKTEST").unwrap()).unwrap();
    let text = |key: &str| asked[key].as_str().unwrap();
    assert!(paths::set_data_dir_override(text("data").into()));
    let _lease = moon_core::db::report_recovery::prepare().unwrap();
    let scope = Scope::unconnected(5, text("exchange"), asked["btc"].as_str());
    let file = paths::trades_db_path_no_create();
    let tapes = backtest::tapes(&file, &scope, (0, i64::MAX)).unwrap();
    let whole = tapes.first().unwrap();
    let stamp = std::process::id();
    let held = |from_ms, to_ms, exchange: &str| Held {
        at: SetMarket {
            exchange: exchange.into(),
            market: whole.market.to_string(),
        },
        from_ms,
        to_ms,
    };
    let part = (whole.from_ms + 60_000, whole.from_ms + 120_000);
    let of = [
        held(part.0, part.1, text("exchange")),
        held(
            whole.to_ms - 1_000,
            whole.to_ms + 3_600_000,
            text("exchange"),
        ),
        held(1, 2, "2:00000000"),
    ];
    let (id, _) = store::add_collection(&format!("test {stamp}"), &of).unwrap();
    let laid = lay(&file, &scope, id, &[5], None).unwrap();
    println!("{} pieces, {:?}", laid.pieces.len(), laid.note);
    assert_eq!(laid.pieces[0].trade, part);
    let note = laid.note.unwrap();
    assert!(note.contains("1 stretches of other") && note.contains("1 stretches are not"));

    let mut rule = SetRule::default();
    let all = |rule: &SetRule, klines| listed(&file, &scope, rule, &[5], klines).unwrap().pieces;
    let every = all(&rule, None).len();
    assert_eq!(every, tapes.len());
    rule.off = vec![held(0, 1, text("exchange")).at];
    let unplayed = tapes
        .iter()
        .filter(|tape| tape.market == whole.market)
        .count();
    assert_eq!(all(&rule, None).len(), every - unplayed);
    rule = SetRule {
        whole: true,
        ..SetRule::default()
    };
    let klines = crate::mcp::candle_cache().unwrap();
    println!("{every} tapes, {} whole", all(&rule, Some(&klines)).len());
    let list = backtest::with_trades(tapes.clone(), &scope, vec![5]).unwrap();
    let kind = (list.tapes.iter()).find_map(|tape| Some(list.badges(tape).first()?.kind));
    rule = SetRule {
        kinds: vec![kind.unwrap()],
        ..SetRule::default()
    };
    let fired = all(&rule, None).len();
    println!("kind {kind:?} fired on {fired}");
    assert!(0 < fired && fired <= every);

    // The run as a client asks for it.
    let ask = json!({"core":"5","strategies":asked["ask"]["strategies"],"set":id,
        "select":[{"from_ms":part.0 + 10_000,"to_ms":part.1 - 10_000}]});
    let laid = lay(&file, &scope, id, &[5], None).unwrap();
    let plan = plan::make(
        &file,
        &scope,
        &serde_json::from_value(ask).unwrap(),
        None,
        Some(laid),
    )
    .unwrap();
    assert_eq!(plan.pieces.len(), 1);
    assert_eq!(plan.pieces[0].trade, (part.0 + 10_000, part.1 - 10_000));
    store::set_deleted(id, true).unwrap();
}
