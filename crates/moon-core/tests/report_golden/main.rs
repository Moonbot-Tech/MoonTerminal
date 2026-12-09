//! Report outputs frozen on the pre-extraction revision fb09b3148.

mod healthy;

use std::fs;
use std::path::{Path, PathBuf};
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
    assert!(paths::set_data_dir_override(root.0.clone()));
    let conn = Connection::open(paths::reports_db_path()).expect("open healthy replica fixture");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL, core_name TEXT NOT NULL, newrecid INTEGER NOT NULL,
             closedate INTEGER, buydate INTEGER, profitbtc REAL, spentbtc REAL,
             coin TEXT, strategyid INTEGER, isshort INTEGER, emulator INTEGER, deleted INTEGER,
             basecurrency INTEGER, PRIMARY KEY (core_uid, newrecid)
         );",
    )
    .expect("create healthy replica fixture");
    for (i, (close, profit, coin)) in healthy::TRADES.into_iter().enumerate() {
        conn.execute(
            "INSERT INTO orders_rep VALUES (1, 'CORE-A', ?1, ?2, ?2 - 300, ?3, 100.0,
                                            ?4, 7, 0, 0, 0, 1)",
            params![i as i64 + 1, close, profit, coin],
        )
        .expect("insert healthy replica trade");
    }
    root
}

/// Run the exact chart-history filter from the reader's existing regression.
fn chart_output() -> db::ChartTradeHistory {
    let conn = Connection::open_in_memory().expect("open chart fixture");
    conn.execute_batch(include_str!("chart.sql"))
        .expect("seed chart fixture");
    let filter = ReportFilter {
        date_from: Some(100),
        date_to: Some(200),
        ..Default::default()
    };
    query_chart_trade_history(&conn, 7, &["btcusdt".to_string()], Some(&filter), 10)
        .expect("read chart history")
}

/// Record output only in the explicit baseline-generation mode, otherwise compare exact text.
fn check_golden(name: &str, actual: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/report_golden/golden")
        .join(name);
    if std::env::var("MOON_REPORT_WRITE_GOLDENS").as_deref() == Ok("1") {
        fs::create_dir_all(path.parent().unwrap()).expect("create golden directory");
        fs::write(path, actual).expect("write baseline golden file");
    } else {
        let expected = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        assert_eq!(actual, expected.replace("\r\n", "\n"), "{name}");
    }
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
    check_golden(
        "report.txt",
        &format!("{totals:#?}\n{:#?}\n", chart_output()),
    );

    let summary = analytics::summary(&Query {
        from,
        to,
        axis,
        cores: vec![1],
        ..Default::default()
    })
    .expect("read Analytics summary");
    assert_eq!(summary.data().expect("comparable summary").cur.n, 4);
    check_golden("analytics.txt", &format!("{summary:#?}\n"));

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
    check_golden("automation.json", &format!("{rendered}\n"));
}
