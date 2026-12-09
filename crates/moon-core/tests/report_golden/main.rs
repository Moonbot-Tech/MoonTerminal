//! Report outputs frozen on the pre-extraction revision fb09b3148.

#[path = "../../src/db/test_support/healthy.rs"]
mod healthy;
#[path = "../../src/db/test_support/valued_golden.rs"]
mod valued;

use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use moon_core::automation::reports::{self, Scope};
use moon_core::config::paths;
use moon_core::db::analytics::{self, Query};
use moon_core::db::{
    self, ReportAxis, ReportFilter, RowScope, query_chart_trade_history, query_totals,
};
use rusqlite::{Connection, params};
use serde_json::json;

/// Own a disposable replica root for the public readers that open their own connection.
struct ReplicaRoot(PathBuf);

impl Drop for ReplicaRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Store the existing healthy Analytics fixture in the process's isolated reports database.
fn seed_healthy_replica() -> ReplicaRoot {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path =
        std::env::temp_dir().join(format!("moon-report-golden-{}-{nonce}", std::process::id()));
    fs::create_dir(&path).expect("create isolated replica root");
    let root = ReplicaRoot(path);
    // The data-directory override is process-global. Keep one test in this binary.
    assert!(paths::set_data_dir_override(root.0.clone()));
    let conn = Connection::open(paths::reports_db_path()).expect("open healthy replica fixture");
    valued::seed_report(&conn, &healthy::TRADES);
    seed_historical_rates();
    root
}

/// Seed the persisted SQLite reader contract with independent identity and non-identity rates.
fn seed_historical_rates() {
    let conn = Connection::open(paths::valuation_db_path()).expect("open valuation fixture");
    conn.execute_batch(include_str!("valuation.sql"))
        .expect("create valuation fixture tables");
    let algorithm = db::valuation::ALGORITHM_VERSION;
    for (i, (close, profit, _)) in healthy::TRADES.into_iter().enumerate() {
        let (quote, rate, provider, symbol) = if i < 2 {
            (1, 1.0, "identity", "USDT")
        } else {
            (8, 2.0, "fixture", "USDCUSDT")
        };
        let minute = close.div_euclid(60) * 60;
        conn.execute(
            "INSERT INTO rates (
                algorithm_version, quote_ordinal, minute_utc, resolved_minute_utc, rate_usdt,
                price_basis, provider, symbol, orientation, candle_open_ms, candle_close_ms, leg1_rate
             ) VALUES (?1, ?2, ?3, ?3, ?4, 0, ?5, ?6, ?7, ?3 * 1000, ?3 * 1000 + 59999, ?4)",
            params![algorithm, quote, minute, rate, provider, symbol, if quote == 1 { 2 } else { 0 }],
        ).expect("seed persisted identity or historical rate");
        conn.execute(
            "INSERT INTO trade_values VALUES (
                0, 1, ?1, ?2, ?3, ?4, ?5, 100.0, ?6, ?7, ?8, ?9, ?6 * 1000 + 60000
            )",
            params![
                i as i64 + 1,
                algorithm,
                close,
                quote,
                profit,
                minute,
                rate,
                profit * rate,
                100.0 * rate
            ],
        )
        .expect("seed prepared trade valuation");
    }
}

/// Run the exact chart-history filter from the reader's existing regression.
fn chart_output() -> db::ChartTradeHistory {
    let conn = Connection::open_in_memory().expect("open chart fixture");
    conn.execute_batch(include_str!("../../src/db/test_support/chart.sql"))
        .expect("seed chart fixture");
    let filter = ReportFilter {
        date_from: Some(100),
        date_to: Some(200),
        ..Default::default()
    };
    query_chart_trade_history(&conn, 7, &["btcusdt".to_string()], Some(&filter), 10)
        .expect("read chart history")
}

/// Keep the Report, Analytics and automation outputs pinned to the same fixture inputs.
#[test]
fn report_outputs_match_pre_extraction_baseline() {
    let _root = seed_healthy_replica();
    let _permit = db::report_recovery::prepare().expect("authorize the replica fixture");
    let from = healthy::DAY - 86_400;
    let to = healthy::DAY + 86_400;
    let axis = ReportAxis::from_measured(Default::default(), chrono_tz::UTC);
    let totals = {
        let reader = db::open_reader().expect("open reports reader");
        let snapshot = db::read_snapshot(&reader).expect("pin reports snapshot");
        query_totals(
            &snapshot,
            &ReportFilter {
                core_uids: vec![1],
                date_from: Some(from),
                date_to: Some(to - 1),
                rows: RowScope::Closed,
                axis: axis.clone(),
                ..Default::default()
            },
        )
        .expect("read report totals")
    };
    assert_eq!(totals.quotes.orders, 4);
    let coverage = totals
        .quotes
        .valuation
        .as_ref()
        .expect("historical coverage");
    assert_eq!(coverage.valued_orders, 4);
    assert_eq!(
        coverage
            .usdt
            .as_ref()
            .expect("historical USDT total")
            .profit,
        14.0
    );
    valued::check_golden(
        "report.txt",
        &format!("{totals:#?}\n{:#?}\n", chart_output()),
    );

    let summary = analytics::summary(&Query {
        from,
        to,
        axis,
        cores: vec![1],
        prefer_usdt: true,
        ..Default::default()
    })
    .expect("read Analytics summary");
    let stats = &summary.data().expect("comparable summary").cur;
    assert_eq!((stats.n, stats.profit), (4, 14.0));
    valued::check_golden("analytics.txt", &format!("{summary:#?}\n"));

    let scope = Scope {
        cores: vec![1],
        ..Default::default()
    };
    let filter = json!({"from_ms": from * 1000, "to_ms": to * 1000});
    let aggregate = reports::run(
        "reports_aggregate",
        &scope,
        json!({
            "filter": filter,
            "group_by": ["coin"],
            "metrics": ["trades", "profit_usdt_sum", "unvalued"],
            "sort": [{"by": "profit_usdt_sum", "dir": "desc"}]
        }),
    )
    .expect("render automation aggregate");
    assert_eq!(aggregate["totals"]["trades"], 4);
    assert_eq!(aggregate["totals"]["unvalued"], 0);
    assert_eq!(aggregate["totals"]["profit_usdt_sum"].as_f64(), Some(14.0));
    let rows = reports::run(
        "reports_query",
        &scope,
        json!({
            "filter": filter,
            "fields": ["core", "coin", "close_utc_ms", "profit_native", "profit_usdt"],
            "sort": [{"by": "close_utc_ms", "dir": "asc"}]
        }),
    )
    .expect("render automation trade rows");
    assert_eq!(rows["rows"].as_array().expect("automation rows").len(), 4);
    let rendered = serde_json::to_string_pretty(&json!({"aggregate": aggregate, "query": rows}))
        .expect("encode automation answers");
    valued::check_golden("automation.json", &format!("{rendered}\n"));
    valued::finish_goldens();
}
