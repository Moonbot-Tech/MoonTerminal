//! An empty authorization must never reach the report layer's empty-means-all convention.

use super::*;
use crate::db::ReportAxisLoad;

/// Empty core selection would otherwise invoke the report layer's all-core default.
#[test]
fn empty_scope_is_rejected_before_opening_the_database() {
    let args = serde_json::json!({"filter":{"from_ms":1,"to_ms":1000}});
    let error = run("reports_aggregate", &Scope::default(), args).expect_err("empty scope");
    assert!(error.to_string().contains("explicitly authorized"));
}

/// A core id above 2^63 travels as a string and must not be rounded through a float.
#[test]
fn filter_cores_keep_large_ids_exact() {
    let args = serde_json::json!({"filter":{"cores":["18446744073709551615","3"]}});
    assert_eq!(filter_cores(&args).unwrap(), vec![u64::MAX, 3]);
    let bad = serde_json::json!({"filter":{"cores":[3]}});
    assert!(filter_cores(&bad).is_err());
}

/// Live check against a copy of a real replica: the trade pass agrees with the Report's own totals
/// on the same filter, and the answers stay within their budgets. Run by hand with
/// `MT_REPORTS_ROOT=<dir holding data/reports.sqlite>`; never touches the default data root.
#[test]
#[ignore = "needs a copy of a real replica"]
fn the_trade_pass_agrees_with_report_totals_on_a_real_replica() {
    let Ok(root) = std::env::var("MT_REPORTS_ROOT") else {
        return;
    };
    assert!(crate::config::paths::set_data_dir_override(root.into()));
    // The process lease and the cheap integrity gate every replica read requires.
    let _permit = crate::db::report_recovery::prepare();
    let conn = crate::db::open_reader().unwrap();
    let cores: Vec<u64> = crate::db::distinct_cores(&conn)
        .unwrap()
        .into_iter()
        .map(|(id, _)| id)
        .take(64)
        .collect();
    let to = crate::util::now_unix_ms_i64();
    let from = to - 30 * 86_400_000;
    let scope = Scope {
        cores: cores.clone(),
        ..Default::default()
    };
    let started = std::time::Instant::now();
    let answer = run(
        "reports_aggregate",
        &scope,
        serde_json::json!({"filter":{"from_ms":from,"to_ms":to},"group_by":["coin","strategy_name"],
            "having":[{"metric":"trades","op":">=","value":5},{"metric":"profit_usdt_sum","op":"<","value":0}],
            "sort":[{"by":"profit_usdt_sum"}],"limit":100,"metrics":["trades","profit_usdt_sum","unvalued"]}),
    )
    .unwrap();
    let bytes = answer.to_string().len();
    eprintln!(
        "aggregate: {} ms, {bytes} B, groups {}, totals {}",
        started.elapsed().as_millis(),
        answer["total_groups"],
        answer["totals"]
    );
    assert!(bytes < 70_000);
    // The independent check: the Report's own totals over the same rows.
    let all = run(
        "reports_aggregate",
        &scope,
        serde_json::json!({"filter":{"from_ms":from,"to_ms":to},"metrics":["profit_usdt_sum","trades","funding_usdt","unvalued"]}),
    )
    .unwrap();
    let snapshot = crate::db::read_snapshot(&conn).unwrap();
    let report = crate::db::query_totals(
        &snapshot,
        &crate::db::ReportFilter {
            core_uids: cores,
            date_from: Some((from + 999).div_euclid(1000)),
            date_to: Some((to - 1).div_euclid(1000)),
            emulator: Some(false),
            rows: crate::db::RowScope::Closed,
            axis: crate::db::ReportAxis::load(&snapshot, &jiff::tz::TimeZone::UTC).unwrap(),
            ..Default::default()
        },
    )
    .unwrap();
    let report_usdt = report
        .quotes
        .valuation
        .as_ref()
        .and_then(|v| v.usdt.as_ref().map(|t| t.profit));
    eprintln!(
        "ours {} | report orders {} usdt {:?} unavailable {:?}",
        all["totals"],
        report.quotes.orders,
        report_usdt,
        report
            .quotes
            .valuation
            .as_ref()
            .map(|v| v.unavailable_orders)
    );
    if let Some(report_usdt) = report_usdt {
        let ours = all["totals"]["profit_usdt_sum"].as_f64().unwrap();
        assert!((ours - report_usdt).abs() < 0.02, "{ours} vs {report_usdt}");
    }
}

#[test]
fn report_pages_pin_scope_and_keep_all_arguments() {
    let args = json!({"filter":{"from_ms":1001,"to_ms":2001,"cores":[],"date_field":"buy","include_emulator":true,"exclude_coins":["X"]},"fields":["profit_pct"],"sort":[{"by":"profit_pct","dir":"asc"}],"limit":1,"offset":2});
    let mut page = json!({"columns":["profit_pct"],"rows":[[1]],"has_more":true,"next_offset":3});
    report_continuations("reports_query", &[u64::MAX], args.clone(), &mut page);
    let mut expected = args;
    expected["filter"]["cores"] = json!([u64::MAX.to_string()]);
    expected["offset"] = json!(3);
    assert_eq!(
        page["next_page"],
        json!({"tool":"reports_query","arguments":expected})
    );
    assert!(page.get("archive_at_first_open").is_none());
}

#[test]
fn report_links_use_an_exact_group_or_an_observed_row() {
    let filter = json!({"from_ms":1,"to_ms":8000,"side":"short","reason":["stoploss"]});
    let mut groups = json!({"has_more":false,"rows":[["79:8"],["80:9"]]});
    report_continuations(
        "reports_aggregate",
        &[79, 80],
        json!({"filter":filter,"group_by":["strategy"]}),
        &mut groups,
    );
    let mut expected = filter.clone();
    expected["cores"] = json!(["79"]);
    expected["strategy_ids"] = json!(["8"]);
    assert_eq!(
        groups["detail"]["first_row"]["arguments"]["filter"],
        expected
    );
    assert_eq!(
        groups["detail"]["following_row_filters"][0],
        json!({"cores":["80"],"strategy_ids":["9"]})
    );
    assert!(groups.get("next_page").is_none());

    let mut mixed = json!({"rows":[["79:8","Monday"]]});
    report_continuations(
        "reports_aggregate",
        &[79],
        json!({"filter":filter,"group_by":["strategy","weekday"]}),
        &mut mixed,
    );
    assert!(mixed.get("detail").is_none());
    let mut row = json!({"columns":["record_id","strategy_id","open_utc_ms","core"],"rows":[[null,"18446744073709551615",7001,"79"]]});
    let link = archive_at_first_open(&row).unwrap();
    assert_eq!(
        link["arguments"],
        json!({"strategy_id":"18446744073709551615","at_ms":7001,"core":"79"})
    );
    row["rows"][0][1] = json!("0");
    assert!(archive_at_first_open(&row).is_none());
}

/// The report root and recovery lease are process-global. Run this one test in its own process.
#[test]
#[ignore = "requires an isolated test process for the synthetic report root"]
fn issue54_query_reads_source_ids_and_checkpoint_in_the_scoped_replica_snapshot() {
    use crate::config::paths;
    // The recovery lease keeps SQLite open for the process lifetime. Only the parent
    // can remove the fixture on Windows after the reader exits.
    const CHILD: &str = "MOON_SYNTHETIC_REPORT_ROOT";
    let Some(root) = std::env::var_os(CHILD) else {
        let root = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "--nocapture"])
            .arg("automation::reports::tests::issue54_query_reads_source_ids_and_checkpoint_in_the_scoped_replica_snapshot")
            .env(CHILD, root.path())
            .status()
            .unwrap();
        root.close().unwrap();
        assert!(status.success());
        return;
    };
    assert!(paths::set_data_dir_override(root.into()));
    let conn = rusqlite::Connection::open(paths::reports_db_path()).unwrap();
    conn.execute_batch("CREATE TABLE app_meta(key TEXT PRIMARY KEY,value TEXT);
        INSERT INTO app_meta VALUES('rep_epoch_79','-17'),('rep_next_79','9');
        CREATE TABLE orders_rep(core_uid INTEGER, newrecid INTEGER, reportuid INTEGER, closedate INTEGER,
            buydate INTEGER, coin TEXT, strategyid INTEGER, emulator INTEGER, buysetdatems INTEGER,
            closedatems INTEGER, boughtq REAL, quantity REAL, basecurrency INTEGER, profitbtc REAL, PRIMARY KEY(core_uid,newrecid));
        INSERT INTO orders_rep VALUES (79,8,-9223372036854775808,101,100,'AAA',4,1,100123,101456,2.0,2.0,1,3.0),
            (80,8,-9223372036854775808,101,100,'AAA',4,1,100123,101456,2.0,2.0,1,3.0);
        UPDATE orders_rep SET quantity=3 WHERE core_uid=79 AND newrecid=8;
        ALTER TABLE orders_rep ADD COLUMN buydatems INTEGER;
        ALTER TABLE orders_rep ADD COLUMN sellsetdatems INTEGER;
        ALTER TABLE orders_rep ADD COLUMN sellreason TEXT;
        INSERT INTO orders_rep(core_uid,newrecid,closedate,buydate,coin,strategyid,emulator,basecurrency,profitbtc)
            VALUES(79,9,102,100,'AAA',4,0,1,-1.0);
        INSERT INTO orders_rep(core_uid,newrecid,closedate,buydate,coin,strategyid,emulator,basecurrency,profitbtc,
            buysetdatems,buydatems,sellsetdatems,closedatems,sellreason)
            VALUES(79,10,103,103,'AAA',4,0,1,0.5,0,103123,103123,103123,'Funding');
        INSERT INTO orders_rep(core_uid,newrecid,closedate,buydate,coin,strategyid,emulator,buydatems,closedatems)
            VALUES(79,11,104,104,'MIXED',4,0,104800,NULL),
                  (79,12,106,105,'ROUNDED',4,0,105000,106000);
        CREATE TABLE closed_sell_reports(core_uid INTEGER, db_id INTEGER, closedate INTEGER,buydate INTEGER,coin TEXT);
        INSERT INTO closed_sell_reports VALUES(79,7,101,100,'AAA');").unwrap();
    conn.execute_batch("
        INSERT INTO orders_rep(core_uid,newrecid,closedate,buydate,coin,strategyid,emulator,basecurrency,profitbtc,buysetdatems,buydatems,closedatems)
            VALUES(79,13,108,108,'UAI',6,1,1,1.0,81239,108033,108456);
        INSERT INTO orders_rep(core_uid,newrecid,closedate,buydate,coin,strategyid,emulator,basecurrency,profitbtc,buysetdatems,buydatems,closedatems,sellreason)
            VALUES(79,14,109,109,'SYNTH',6,0,1,-1.0,0,109123,109123,'LIQUIDATION');
        WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i+1 FROM n WHERE i<266)
        INSERT INTO orders_rep(core_uid,newrecid,closedate,buydate,coin,strategyid,emulator,basecurrency,profitbtc,closedatems)
            SELECT 79,100+i,172800,172799,'AAA',-831000383531605351,1,1,1.0,172800000+i FROM n;
        INSERT INTO orders_rep(core_uid,newrecid,closedate,buydate,coin,strategyid,emulator,basecurrency,profitbtc,closedatems,sellreason)
            VALUES(79,400,259200,259199,'AAA',-831000383531605351,1,1,1.0,259200000,'Sell Price'),
                  (79,401,172799,172798,'AAA',5,0,1,2.0,172799999,'Funding'),
                  (79,402,172800,172799,'AAA',5,NULL,1,3.0,172800000,'Sell Price'),
                  (79,403,172800,172799,'AAA',5,2,1,4.0,172800001,'Sell Price');
    ").unwrap();
    drop(conn);
    drop(crate::db::valuation::open_store(&paths::valuation_db_path()).unwrap());
    let strategies = rusqlite::Connection::open(paths::strategies_db_path()).unwrap();
    strategies.execute_batch(r#"
        CREATE TABLE strategies(core_uid INTEGER, strategy_id INTEGER, name TEXT, deleted INTEGER, checked INTEGER);
        INSERT INTO strategies VALUES(79,4,'Saved',0,1);
        CREATE TABLE strategy_versions(core_uid INTEGER, strategy_id INTEGER, raw_json TEXT, valid_to INTEGER);
        INSERT INTO strategy_versions VALUES(79,4,'{"CoinsBlackList":"AAA"}',NULL);"#).unwrap();
    drop(strategies);
    let permit = crate::db::report_recovery::prepare().expect("synthetic lease");
    let mut scope = Scope {
        cores: vec![79],
        ..Default::default()
    };
    let args = json!({"filter":{"from_ms":100000,"to_ms":102000,"include_emulator":true},
        "fields":["core","record_id","report_uid","new_rec_id","database_epoch","emulator","quantity","entry_placed_core_ms","closed_core_ms","profit_native"]});
    let answer = run("reports_query", &scope, args).unwrap();
    let rows = answer["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(
        rows.contains(&json!([
            "79",
            null,
            "-9223372036854775808",
            "8",
            "-17",
            true,
            3.0,
            100123,
            101456,
            3.0
        ])),
        "{answer}"
    );
    assert!(
        rows.contains(&json!([
            "79", "7", null, null, null, null, null, null, null, null
        ])),
        "{answer}"
    );
    let funding = run(
        "reports_query",
        &scope,
        json!({"filter":{"from_ms":100000,"to_ms":104000,"reason":["funding"],"include_emulator":true},
            "fields":["reason","entry_placed_core_ms","entry_completed_core_ms","exit_placed_core_ms","closed_core_ms"]}),
    )
    .unwrap();
    assert_eq!(
        funding["rows"],
        json!([["funding", null, 103123, 103123, 103123]])
    );
    assert!(
        funding["source_fields"]
            .as_str()
            .unwrap()
            .contains("report-creation time")
    );

    let blacklist = run(
        "blacklist_candidates",
        &scope,
        json!({"filter":{"from_ms":100000,"to_ms":104000,"include_emulator":true}}),
    )
    .unwrap();
    assert_eq!(blacklist["cores_on_own_clock"], json!(["79"]));
    assert_eq!(blacklist["funding_rows_left_out"], 1);
    assert!(
        blacklist["split"]["boundary_clock"]
            .as_str()
            .unwrap()
            .contains("producer-local")
    );
    let strategy = &blacklist["strategies"][0];
    assert_eq!(strategy["core"], "79");
    assert_eq!(strategy["last_train_close_ms"], 101456);
    assert_eq!(strategy["first_holdout_close_ms"], 102000);
    assert_eq!(strategy["holdout"]["fact"]["trades"], 1);
    assert_eq!(strategy["holdout"]["with_saved_list"]["trades"], 0);
    assert_eq!(strategy["candidates"], json!([]));

    // Both adjacent windows reach the same whole-second candidate through SQLite.
    // The finer filter must classify each endpoint by its own recorded value.
    for (basis, from, to, matches) in [
        ("close", 104_000, 104_500, true),
        ("close", 104_500, 105_000, false),
        ("buy", 104_000, 104_500, false),
        ("buy", 104_500, 105_000, true),
    ] {
        let answer = run(
            "reports_query",
            &scope,
            json!({"filter":{"from_ms":from,"to_ms":to,"date_field":basis}}),
        )
        .unwrap();
        let rows = answer["rows"].as_array().unwrap();
        assert_eq!(rows.len(), usize::from(matches), "{basis} [{from},{to})");
        let columns = answer["columns"].as_array().unwrap();
        let column = |name: &str| columns.iter().position(|field| field == name).unwrap();
        let open_precision = column("open_precision_ms");
        let close_precision = column("close_precision_ms");
        if let Some(row) = rows.first() {
            assert_eq!(row[column("open_utc_ms")], 104_800);
            assert_eq!(row[column("close_utc_ms")], 104_000);
            assert_eq!(row[open_precision], 1);
            assert_eq!(row[close_precision], 1000);
            assert!(row[column("hold_sec")].is_null());
        }
        assert!(answer.get("source_fields").is_none());
        let caveat = answer["time_resolution"].as_str().unwrap();
        assert!(caveat.contains("rounded seconds"));
        assert!(caveat.contains("recorded stamp"));
    }

    let rounded = run(
        "reports_query",
        &scope,
        json!({"filter":{"from_ms":106000,"to_ms":106001},
            "fields":["open_utc_ms","close_utc_ms","open_precision_ms","close_precision_ms","hold_sec"]}),
    )
    .unwrap();
    assert_eq!(rounded["rows"], json!([[105000, 106000, 1, 1, 1]]));
    assert!(
        rounded["time_resolution"]
            .as_str()
            .unwrap()
            .contains("rounded seconds")
    );
    scope.markets.add(79, "uai", "usdt", "UAI_USDT");
    let precise = run(
        "reports_query", &scope,
        json!({"filter":{"from_ms":108000,"to_ms":109000,"include_emulator":true,
            "hold_ms_min":423,"hold_ms_max":423,"hold_sec_max":0},
            "fields":["core","market","hold_sec","hold_ms","hold_precision_ms","entry_latency_ms"]}),
    ).unwrap();
    assert_eq!(
        precise["rows"],
        json!([["79", "UAI_USDT", 0, 423, 1, 26794]])
    );
    assert_eq!(
        precise["market_for_first_row"]["arguments"]["market"],
        "UAI_USDT"
    );
    assert_eq!(
        precise["market_identity"]["basis"],
        "qualified_retained_catalog"
    );
    let legacy = run(
        "reports_query",
        &scope,
        json!({"filter":{"from_ms":101000,"to_ms":101001},
            "fields":["market","hold_ms","hold_precision_ms","entry_latency_ms"]}),
    )
    .unwrap();
    assert_eq!(legacy["rows"], json!([[null, 1000, 1000, null]]));
    scope.markets.add(79, "UAI", "USDT", "UAI-USD");
    let ambiguous = run(
        "reports_query",
        &scope,
        json!({"filter":{"from_ms":108000,"to_ms":109000,"include_emulator":true},
            "fields":["core","market"]}),
    )
    .unwrap();
    assert_eq!(ambiguous["rows"], json!([["79", null]]));
    assert!(ambiguous.get("market_for_first_row").is_none());
    check_duration_caveat(&scope);
    check_effect_selection(&scope);
    drop(permit);
}

fn check_duration_caveat(scope: &Scope) {
    let filter = json!({"from_ms":109000,"to_ms":110000,"hold_ms_max":0});
    let variant_filter = json!({"from_ms":109000,"to_ms":110000});
    for (tool, arguments) in [
        (
            "reports_query",
            json!({"filter":filter,"fields":["hold_ms","entry_latency_ms"]}),
        ),
        (
            "reports_query",
            json!({"filter":filter,"fields":["reason"]}),
        ),
        (
            "reports_query",
            json!({"filter":variant_filter,"fields":["hold_precision_ms"]}),
        ),
        ("reports_aggregate", json!({"filter":filter})),
        ("blacklist_candidates", json!({"filter":filter})),
        (
            "reports_whatif",
            json!({"filter":filter,"variant":{"coins":["SYNTH"]}}),
        ),
        (
            "reports_whatif",
            json!({"filter":variant_filter,"variant":{"hold_ms_max":0}}),
        ),
    ] {
        let answer = run(tool, scope, arguments).unwrap();
        assert!(
            answer["duration_semantics"]
                .as_str()
                .unwrap()
                .contains("two report-creation stamps"),
            "{tool} must qualify its selection"
        );
        if answer["columns"] == json!(["hold_ms", "entry_latency_ms"]) {
            assert_eq!(answer["rows"], json!([[0, null]]));
        }
        if tool == "reports_whatif" {
            assert_eq!(answer["train"]["removed"]["trades"], 1);
        }
    }
}

fn check_effect_selection(scope: &Scope) {
    let sid = "17615743690177946265";
    let pivot = 172_800_000;
    let base = json!({"core":"79","strategy_id":sid,"valid_from_ms":pivot,"window_days":1});
    let default = run("strategy_effect", scope, base.clone()).unwrap();
    assert_eq!(default["selection"]["include_emulator"], false);
    assert_eq!(default["selection"]["include_funding"], true);
    assert_eq!(default["after"]["metrics"]["trades"], 0);
    assert_eq!(default["after"]["selection_state"], "no_matching_rows");
    assert!(default["after"]["coverage"]["history_complete"].is_null());

    let mut include = base.clone();
    include["include_emulator"] = json!(true);
    include["include_funding"] = json!(false);
    let effect = run("strategy_effect", scope, include).unwrap();
    let after_end = pivot + 86_400_000;
    let aggregate = run(
        "reports_aggregate",
        scope,
        json!({"filter":{
        "cores":["79"],"strategy_ids":[sid],"from_ms":pivot,"to_ms":after_end,
        "include_emulator":true,"exclude_reason":["funding"]},"metrics":["trades"]}),
    )
    .unwrap();
    assert_eq!(
        effect["before"]["coverage"]["window_utc_ms"],
        json!([pivot - 86_400_000, pivot])
    );
    assert_eq!(effect["before"]["metrics"]["trades"], 0);
    assert_eq!(
        effect["after"]["coverage"]["window_utc_ms"],
        json!([pivot, after_end])
    );
    assert_eq!(aggregate["totals"]["trades"], 267);
    assert_eq!(
        effect["after"]["metrics"]["trades"],
        aggregate["totals"]["trades"]
    );
    assert_eq!(
        effect["after"]["coverage"]["emulator_flags"],
        json!({"false":0,"true":267,"unknown":0})
    );

    let mut funding = base;
    funding["strategy_id"] = json!("5");
    let default = run("strategy_effect", scope, funding.clone()).unwrap();
    assert_eq!(default["before"]["selection_state"], "funding_only");
    assert_eq!(default["before"]["coverage"]["funding_rows"], 1);
    assert_eq!(default["before"]["metrics"]["profit_usdt_sum"], 2.0);
    assert_eq!(default["after"]["metrics"]["trades"], 1);
    assert_eq!(default["after"]["coverage"]["emulator_flags"]["unknown"], 1);
    funding["include_funding"] = json!(false);
    funding["include_emulator"] = json!(true);
    let included = run("strategy_effect", scope, funding).unwrap();
    assert_eq!(included["before"]["selection_state"], "no_matching_rows");
    assert_eq!(
        included["after"]["coverage"]["emulator_flags"]["unknown"],
        2
    );
}

#[test]
fn report_chart_continuation_requires_exact_projected_core_and_signed_report_uid() {
    let invocation = json!({"filter":{"from_ms":1, "to_ms":100}});
    let mut result = json!({"columns":["report_uid","core"],"rows":[[i64::MIN.to_string(),"79"]]});
    report_continuations("reports_query", &[79], invocation.clone(), &mut result);
    assert_eq!(
        result["chart_for_first_row"],
        json!({"tool":"report_chart","arguments":{"core":"79","report_uid":i64::MIN.to_string()}})
    );
    for first in [Value::Null, json!("0"), json!(123)] {
        let mut partial = json!({"columns":["report_uid","core"],"rows":[[first,"79"]]});
        report_continuations("reports_query", &[79], invocation.clone(), &mut partial);
        assert!(partial["chart_for_first_row"].is_null());
    }
}

#[test]
fn market_catalogue_matches_exact_alias_and_quote_on_its_own_core() {
    let mut current = MarketCatalog::default();
    current.add(79, "UAI", "USDT", "UAI_USDT");
    current.add(79, "uai", "USDT", "UAI_USDT");
    current.add(80, "UAI", "USDT", "USDT-UAI");
    current.add(79, "UAI", "USDC", "UAI_USDC");
    assert_eq!(
        current.resolve(79, "uai", "usdt").as_deref(),
        Some("UAI_USDT")
    );
    assert_eq!(
        current.resolve(80, "UAI", "USDT").as_deref(),
        Some("USDT-UAI")
    );
    assert_eq!(
        current.resolve(79, "UAI", "USDC").as_deref(),
        Some("UAI_USDC")
    );
    assert!(current.resolve(81, "UAI", "USDT").is_none());
    assert!(current.resolve(79, "UA", "USDT").is_none());
    assert!(current.resolve(79, "UAI", "BTC").is_none());
    current.add(79, "UAI", "USDT", "UAI_OTHER");
    current.add(79, "UAI", "USDT", "UAI_USDT");
    assert!(current.resolve(79, "UAI", "USDT").is_none());
}
