//! The Report's "Enabled only" filter (#1628): which trades it keeps, and when it says it could not
//! judge some of them.

use rusqlite::Connection;
use rusqlite::types::Value;

use super::super::{
    ReportFilter, RowScope, distinct_strategies, enabled_filter_bypassed, query_reports,
    query_totals,
};

/// Build a replica with core 1's strategies delivered and core 2's not, plus a strategies replica
/// whose heads cover every enabled/unchecked/deleted/missing shape on core 1.
///
/// Args:
///     with_strategies: Whether to attach the strategies replica at all.
///
/// Returns:
///     An in-memory report database.
fn fixture(with_strategies: bool) -> Connection {
    let conn = Connection::open_in_memory().expect("open in-memory report database");
    super::super::super::init_db(&conn).expect("initialize report database");
    conn.execute_batch(
        r#"CREATE TABLE IF NOT EXISTS orders_rep (
             core_uid INTEGER NOT NULL,
             core_name TEXT NOT NULL,
             newrecid INTEGER NOT NULL,
             PRIMARY KEY (core_uid, newrecid)
         );
         ALTER TABLE orders_rep ADD COLUMN closedate INTEGER;
         ALTER TABLE orders_rep ADD COLUMN profitbtc REAL;
         ALTER TABLE orders_rep ADD COLUMN coin TEXT;
         ALTER TABLE orders_rep ADD COLUMN strategyid INTEGER;
         ALTER TABLE orders_rep ADD COLUMN deleted INTEGER;
         ALTER TABLE orders_rep ADD COLUMN isshort INTEGER;
         ALTER TABLE orders_rep ADD COLUMN emulator INTEGER;
         ALTER TABLE orders_rep ADD COLUMN channelname TEXT;
         ALTER TABLE orders_rep ADD COLUMN signaltype TEXT;
         ALTER TABLE orders_rep ADD COLUMN basecurrency INTEGER;
         INSERT INTO orders_rep
             (core_uid, core_name, newrecid, closedate, profitbtc, coin, strategyid, deleted,
              isshort, emulator, channelname, signaltype, basecurrency)
         VALUES
             (1, 'A', 1, 100, 1.0, 'ON', 10, 0, 0, 0, '', '', 1),
             (1, 'A', 2, 110, 2.0, 'UNCHECKED', 11, 0, 0, 0, '', '', 1),
             (1, 'A', 3, 120, 4.0, 'DELETED-HEAD', 12, 0, 0, 0, '', '', 1),
             (1, 'A', 4, 130, 8.0, 'NO-HEAD', 13, 0, 0, 0, '', '', 1),
             (1, 'A', 5, 140, 16.0, 'MANUAL', 0, 0, 0, 0, '', '', 1),
             (1, 'A', 6, 150, 32.0, 'NULL-MANUAL', NULL, 0, 0, 0, '', '', 1),
             (1, 'A', 7, 160, 64.0, 'LIQ-ON', 0, 0, 0, 0, 'LIQUIDATION', 'ON_S ( Kind )', 1),
             (1, 'A', 8, 170, 128.0, 'LIQ-OFF', 0, 0, 0, 0, 'LIQUIDATION', 'OFF_S ( Kind )', 1),
             (2, 'B', 1, 180, 256.0, 'UNKNOWN-CORE', 10, 0, 0, 0, '', '', 1),
             (2, 'B', 2, 190, 512.0, 'UNKNOWN-CORE-MANUAL', 0, 0, 0, 0, '', '', 1);"#,
    )
    .expect("create enabled-only replica");
    if with_strategies {
        conn.execute_batch(
            r#"ATTACH DATABASE ':memory:' AS strat;
             CREATE TABLE strat.strategies (
                 core_uid INTEGER NOT NULL,
                 strategy_id INTEGER NOT NULL,
                 name TEXT NOT NULL,
                 deleted INTEGER NOT NULL,
                 checked INTEGER NOT NULL
             );
             INSERT INTO strat.strategies (core_uid, strategy_id, name, deleted, checked)
             VALUES (1, 10, 'ON_S', 0, 1),
                    (1, 11, 'OFF_S', 0, 0),
                    (1, 12, 'GONE_S', 1, 1);"#,
        )
        .expect("create strategies replica");
    }
    super::super::super::test_support::rep_init(&conn);
    conn
}

/// Coins of every closed row the filter returns, in close-date order.
fn coins(conn: &Connection, filter: &ReportFilter) -> Vec<String> {
    let table = query_reports(conn, filter, "closedate", false, 100).expect("query reports");
    let coin = table
        .cols
        .iter()
        .position(|column| column == "coin")
        .expect("coin column");
    table
        .rows
        .iter()
        .map(|row| match &row[coin] {
            Value::Text(text) => text.clone(),
            other => panic!("coin is not text: {other:?}"),
        })
        .collect()
}

/// A closed-rows filter with the switch set as given.
fn filter(enabled_only: bool) -> ReportFilter {
    ReportFilter {
        rows: RowScope::Closed,
        enabled_strategies_only: enabled_only,
        ..ReportFilter::default()
    }
}

/// Breaks on: `append_enabled_strategies` keeping unchecked or deleted heads (an `alive >= 1`
/// test, the old Tuning behaviour #1628 forbids), dropping manual rows, judging a liquidation by
/// its raw id 0 instead of the strategy it is attributed to, dropping a core whose replica has
/// not arrived, or the totals reading a different predicate from the rows.
#[test]
fn enabled_only_keeps_enabled_manual_and_unjudged_rows_in_rows_and_totals() {
    let conn = fixture(true);
    assert_eq!(
        coins(&conn, &filter(false)).len(),
        10,
        "off keeps every trade"
    );

    let kept = coins(&conn, &filter(true));
    assert_eq!(
        kept,
        vec![
            "ON",
            "MANUAL",
            "NULL-MANUAL",
            "LIQ-ON",
            "UNKNOWN-CORE",
            "UNKNOWN-CORE-MANUAL",
        ]
    );
    let totals = query_totals(&conn, &filter(true))
        .expect("query totals")
        .quotes;
    assert_eq!(totals.orders, 6);
    // 1 + 16 + 32 + 64 + 256 + 512: the footer sums exactly the rows above it.
    assert_eq!(totals.totals[0].profit, 881.0);
}

/// Breaks on: `enabled_filter_bypassed` ignoring the core scope (a hint for a core the user did
/// not select), reporting a manual-only unknown core as unjudged, or staying silent when no
/// strategies replica is readable at all — the case that would otherwise look like a filter
/// that "does nothing".
#[test]
fn bypass_is_reported_only_for_unjudged_strategy_trades() {
    let conn = fixture(true);
    assert!(!enabled_filter_bypassed(&conn, &filter(false)).unwrap());
    assert!(enabled_filter_bypassed(&conn, &filter(true)).unwrap());

    let core_one = ReportFilter {
        core_uids: vec![1],
        ..filter(true)
    };
    assert!(!enabled_filter_bypassed(&conn, &core_one).unwrap());

    // Core 2 has only a manual trade in this window: nothing there needed judging.
    let manual_window = ReportFilter {
        core_uids: vec![2],
        date_from: Some(185),
        ..filter(true)
    };
    assert!(!enabled_filter_bypassed(&conn, &manual_window).unwrap());

    let blind = fixture(false);
    assert_eq!(
        coins(&blind, &filter(true)).len(),
        10,
        "no replica drops nothing"
    );
    assert!(enabled_filter_bypassed(&blind, &filter(true)).unwrap());
}

/// Breaks on: `distinct_strategies` applying the switch, which would hide unchecked strategies
/// from the checklist the user may still want to pick.
#[test]
fn the_strategy_checklist_ignores_enabled_only() {
    let conn = fixture(true);
    let all = distinct_strategies(&conn, &filter(false)).expect("choices without the switch");
    let with = distinct_strategies(&conn, &filter(true)).expect("choices with the switch");
    assert_eq!(all, with);
    assert!(
        with.iter()
            .any(|strategy| strategy.key.core_uid == 1 && strategy.key.strategy_id == 11)
    );
}
