use super::super::run_sample::RunDeal;
use super::*;

fn args(value: Value) -> FilterArgs {
    serde_json::from_value(value).unwrap()
}

/// Deals that lose where `d1m` is above 2 and earn below it.
fn run() -> RunSample {
    let deal = |at: i64| {
        let d1m = (at % 4) as f32;
        RunDeal {
            coin: "XALPHA".into(),
            entry_ms: at * 60_000,
            close_ms: at * 60_000 + 1_000,
            profit: if d1m > 2.0 { -5.0 } else { 1.0 },
            entry: Some(vec![d1m]),
            lead_ms: 0,
        }
    };
    RunSample {
        core: 7,
        strategy_id: 9,
        strategy_name: "Shot".into(),
        currency: None,
        fields: &["d1m"],
        deals: (1..=200).map(deal).collect(),
        tapes: 200,
        of_tapes: 200,
    }
}

/// The bound is found on the older part and holds on the newer one, and says where it is kept.
#[test]
fn a_backtest_is_searched_and_checked_on_its_later_part() {
    let run = run();
    let search = FilterSearch::new(args(json!({"seed":"7","restarts":5})), Some(&run)).unwrap();
    let found = search
        .run(&Scope::default(), Some(&run), &SearchHandle::new())
        .unwrap();
    assert_eq!(found["state"], "found", "{found}");
    assert_eq!(found["searched_fields"], json!(["d1m"]));
    let range = &found["ranges"][0];
    assert_eq!(range["field"], "d1m");
    let to = range["to"].as_f64().unwrap();
    assert!((2.0..3.0).contains(&to), "{range}");
    assert_eq!(range["in_strategy"]["type"], "1m");
    // Sixty of the two hundred are held back, a quarter of which lose.
    assert_eq!(found["fact_holdout"]["trades"], 60);
    assert_eq!(found["holdout"]["trades"], 45);
    assert_eq!(found["holdout"]["profit_usdt"], 45.0);
    assert_eq!(found["holdout_below_fact"], false);
    assert_eq!(found["short_of_tape"]["fields"][0]["field"], "d15m");
}

#[test]
fn a_sample_that_cannot_be_fitted_is_refused_before_a_search_begins() {
    let run = run();
    let mut blind = run.clone();
    blind.deals[3].entry = None;
    let strategies = json!({"from_ms":1,"to_ms":2,"cores":["5"],"strategy_ids":["7"]});
    let refused = |value: Value, run: Option<&RunSample>| {
        FilterSearch::new(args(value.clone()), run)
            .map(|_| panic!("{value}"))
            .unwrap_err()
            .to_string()
    };
    assert!(refused(json!({}), None).contains("supply filter"));
    assert!(refused(json!({"filter":strategies}), Some(&run)).contains("either"));
    // A mix of strategies has no filter of its own.
    for (cores, ids) in [
        (json!(["5"]), json!([])),
        (json!(["5"]), json!(["7", "8"])),
        (json!([]), json!(["7"])),
    ] {
        let mixed = json!({"filter":{"from_ms":1,"to_ms":2,"cores":cores,"strategy_ids":ids}});
        assert!(refused(mixed, None).contains("across strategies"));
    }
    // Zeros in place of an unknown market would be fitted as if they were one.
    assert!(refused(json!({}), Some(&blind)).contains("no entry snapshot"));
    assert!(refused(json!({"fields":["lev"]}), Some(&run)).contains("lev"));
    assert!(refused(json!({"fields":["password"]}), Some(&run)).contains("not a tuner field"));
    assert!(FilterSearch::new(args(json!({"filter":strategies})), None).is_ok());
}

/// Live check against a copy of a real replica: the tool finds the ranges the page's own search
/// does. `MT_REPORTS_ROOT` is the folder holding `data/reports.sqlite`, `MT_FILTER_ASK` the
/// arguments, with one core, one strategy without funding rows and a seed.
#[test]
#[ignore = "needs a copy of a real replica"]
fn the_search_agrees_with_the_page_on_a_real_replica() {
    let Ok(root) = std::env::var("MT_REPORTS_ROOT") else {
        return;
    };
    assert!(crate::config::paths::set_data_dir_override(root.into()));
    let _permit = crate::db::report_recovery::prepare();
    let ask: Value = serde_json::from_str(&std::env::var("MT_FILTER_ASK").unwrap()).unwrap();
    let args = args(ask);
    let filter = args.filter.clone().unwrap();
    let core: u64 = filter.cores[0].parse().unwrap();
    let id = filter.strategy_ids[0].parse::<u64>().unwrap() as i64;
    let q = crate::db::analytics::Query {
        from: filter.from_ms.unwrap() / 1000,
        to: filter.to_ms.unwrap() / 1000,
        emulator: Some(false),
        strategies: vec![(id, Some(core))],
        prefer_usdt: true,
        ..Default::default()
    };
    let search = FilterSearch::new(args, None).unwrap();
    let locked: Vec<_> = (search.searched.iter())
        .map(|searched| (!searched).then_some((None, None)))
        .collect();
    let params = SearchParams {
        restarts: RESTARTS_DEFAULT,
        min_n: None,
        locked: &locked,
        edges: EDGES_DEFAULT,
        round: true,
        seed: search.seed,
        train_frac: 0.7,
        compose: search.args.compose,
    };
    let handle = SearchHandle::new();
    let page = crate::db::tuner::threshold_search::suggest(&q, params, &handle).unwrap();
    let page = told(page.as_ref(), search.args.compose, &handle);
    let scope = Scope {
        cores: vec![core],
        ..Default::default()
    };
    let started = std::time::Instant::now();
    let found = search.run(&scope, None, &SearchHandle::new()).unwrap();
    println!("{} ms\n{found:#}", started.elapsed().as_millis());
    for key in ["state", "ranges", "train", "holdout", "fact_holdout"] {
        assert_eq!(found[key], page[key], "{key}");
    }
}
