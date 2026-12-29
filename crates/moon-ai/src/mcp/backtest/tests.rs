//! The tools' schemas, and the whole of a run over a copy of a host's data.

use std::path::PathBuf;

use moon_backtest::library::Installer;
use moon_core::automation::backtest::Scope as Traded;

use super::*;
use crate::mcp::ActionIdentity;

/// The validator of one of the tools.
#[tokio::test]
async fn cancelling_a_reader_wait_releases_the_calculator() {
    use crate::mcp::{auth, local_fixture::read_binding};
    use std::time::Duration;
    use tokio::time::timeout;

    let (shared, _calls) =
        Shared::channel(String::new(), auth::Auth::inactive(), Default::default());
    let who = Caller::Local(read_binding(7, 997));
    let one = shared.report_slots.clone().try_acquire_owned().unwrap();
    let _other = shared.report_slots.clone().try_acquire_owned().unwrap();
    let calculator = shared
        .backtests
        .calculator
        .clone()
        .try_acquire_owned()
        .unwrap();
    let OwnerReply::Report(read) = report(&shared, &who, vec![7], move || {
        drop(calculator);
        panic!("cancelled plan was started")
    }) else {
        unreachable!()
    };
    assert!(timeout(Duration::from_millis(5), read).await.is_err());
    assert_eq!(shared.backtests.calculator.available_permits(), 1);

    let OwnerReply::Report(mut read) = report(&shared, &who, vec![7], || Ok(json!(7))) else {
        unreachable!()
    };
    assert!(timeout(Duration::from_millis(5), &mut read).await.is_err());
    drop(one);
    assert_eq!(read.await.unwrap(), 7);
    let OwnerReply::Report(read) = report(&shared, &who, vec![7, 8], || panic!("outside scope"))
    else {
        unreachable!()
    };
    assert!(read.await.unwrap_err().is::<auth::Denied>());
}

fn schema(name: &str) -> jsonschema::Validator {
    let core = json!({"type":"string","pattern":"^[1-9][0-9]{0,19}$"});
    let offset = json!({"type":"integer","minimum":0});
    let (_, _, properties, required) = (schemas(&core, &offset).into_iter())
        .find(|(tool, ..)| *tool == name)
        .unwrap();
    let schema = json!({"type":"object","properties":properties,"required":required,
        "additionalProperties":false});
    jsonschema::validator_for(&schema).unwrap()
}

#[test]
fn what_the_schema_admits_the_reader_reads() {
    let run = json!({"core":"5","strategies":["7"],"balance":1000,
        "select":[{"market":"ABCUSDT","from_ms":1,"to_ms":2}],
        "variants":[{"name":"wide","changes":[{"strategy_id":"7","fields":{"StopLoss":-2,"AutoBuy":true}}]}]});
    assert!(schema(RUN).is_valid(&run));
    serde_json::from_value::<Ask>(run).unwrap();
    let list = json!({"core":"5","market":"ABCUSDT","from_ms":1,"offset":3,"limit":5});
    assert!(schema(TAPES).is_valid(&list));
    serde_json::from_value::<Listing>(list).unwrap();
    let id: String = crate::mcp::auth::random()
        .unwrap()
        .chars()
        .take(16)
        .collect();
    let read =
        json!({"run":id,"view":"deals","variant":1,"tape":0,"limit":10,"entry_snapshot":true});
    assert!(schema(READ).is_valid(&read));
    serde_json::from_value::<view::Ask>(read).unwrap();
    // A nested value would reach the strategy's text as JSON.
    let nested = json!({"core":"5","strategies":["7"],"variants":[
        {"name":"v","changes":[{"strategy_id":"7","fields":{"StopLoss":{"a":1}}}]}]});
    assert!(!schema(RUN).is_valid(&nested));
}

/// A run over a copy of a host's data folder, with the library beside it.
///
/// `MOON_AI_BACKTEST`: a JSON object — `data` (the folder with the databases), `library` (as the
/// installer keeps it), `exchange`, `btc`, and `ask`, the arguments of `backtest_run`.
#[test]
#[ignore = "needs MOON_AI_BACKTEST"]
fn runs_over_recorded_tapes() {
    let asked: Value = serde_json::from_str(&std::env::var("MOON_AI_BACKTEST").unwrap()).unwrap();
    let text = |key: &str| asked[key].as_str().unwrap();
    assert!(moon_core::config::paths::set_data_dir_override(
        PathBuf::from(text("data"))
    ));
    let _lease = moon_core::db::report_recovery::prepare().unwrap();
    let core = ids::parse(&asked["ask"]["core"]).unwrap();
    let scope = Traded::unconnected(core, text("exchange"), asked["btc"].as_str());
    let file = moon_core::config::paths::trades_db_path_no_create();
    let ask: Ask = serde_json::from_value(asked["ask"].clone()).unwrap();
    let plan = plan::make(&file, &scope, &ask, None, None).unwrap();
    let library = Installer::new(text("library")).open().unwrap();
    let who = ActionIdentity::Unix(1);
    let run = Run::new(who, vec![core], plan, scope, Engine::Here(library)).unwrap();
    println!("{:#}", view::started(&run));
    let klines = crate::mcp::candle_cache();
    let started = std::time::Instant::now();
    run.calculate_here(inputs::Ground::new(file, vec![core], klines));
    println!("calculated in {:?}", started.elapsed());
    let free = Arc::new(Semaphore::new(1));
    let read = |args: Value| {
        let asked = serde_json::from_value(args).unwrap();
        view::read(&run, &asked, &free).unwrap()
    };
    let summary = read(json!({"run":run.id}));
    println!("{summary:#}");
    assert_eq!(summary["state"], "finished");
    let deals = read(json!({"run":run.id,"view":"deals","entry_snapshot":true}));
    println!("{deals}");
    let entry = deals["rows"][0].as_array().unwrap();
    assert_eq!(entry.len(), deals["columns"].as_array().unwrap().len());
    assert!(entry.last().unwrap().is_i64(), "the library told no market");
    println!("{}", read(json!({"run":run.id,"view":"tapes","limit":5})));
    let tape = deals["rows"][0][0].clone();
    let events = read(json!({"run":run.id,"view":"events","tape":tape,"limit":12}));
    println!("{events}");
    assert!(events["differs_from_run"].is_null());
}
