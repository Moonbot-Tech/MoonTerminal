//! Strategy versions must follow late report writes without a row-update timestamp.

use moon_core::config::paths;
use moon_core::db::{QuoteCurrency, report_recovery};
use moon_core::strat_db::stats::versions_with_stats;
use rusqlite::Connection;

/// A version remains selectable even when its report figures cannot be trusted.
#[test]
fn historical_versions_follow_new_closes_in_their_own_currency() {
    let root = tempfile::tempdir().unwrap();
    assert!(paths::set_data_dir_override(root.path().to_owned()));
    let strategies = Connection::open(paths::strategies_db_path()).unwrap();
    strategies
        .execute_batch(
            "CREATE TABLE strategy_versions (
             core_uid INTEGER, strategy_id INTEGER, valid_from INTEGER, valid_to INTEGER,
             change_kind TEXT, origin TEXT, n_changed INTEGER);
         INSERT INTO strategy_versions VALUES (7, 44, 0, NULL, 'edit', NULL, 1);",
        )
        .unwrap();
    let versions = || versions_with_stats(7, 44);
    assert!(versions()[0].stats.is_none());
    let reports = Connection::open(paths::reports_db_path()).unwrap();
    reports
        .execute_batch(
            "CREATE TABLE orders_rep (
             core_uid INTEGER, strategyid INTEGER, buydate INTEGER, closedate INTEGER,
             profitbtc REAL, basecurrency INTEGER, deleted INTEGER);
         WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<12)
         INSERT INTO orders_rep SELECT 7,44,i,120,1,1,0 FROM n;",
        )
        .unwrap();
    let _permit = report_recovery::prepare().unwrap();
    report_recovery::wait_for_write_access().unwrap();
    assert_eq!(versions()[0].stats.unwrap().trades, 12);
    reports
        .execute_batch(
            "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<40)
         INSERT INTO orders_rep SELECT 7,44,100+i,180,1,1,0 FROM n;
         INSERT INTO orders_rep VALUES (7,44,200,220,0.0004,0,0);",
        )
        .unwrap();
    strategies
        .execute_batch(
            "UPDATE strategy_versions SET valid_to=200000;
         INSERT INTO strategy_versions VALUES (7,44,200000,NULL,'edit',NULL,1);",
        )
        .unwrap();
    let list = versions();
    let newest = list[0].stats.unwrap().profit.unwrap();
    assert_eq!(
        (newest.currency, newest.profit),
        (QuoteCurrency::btc(), 0.0004)
    );
    assert_eq!(list[1].stats.unwrap().trades, 52);
    reports
        .execute_batch("INSERT INTO orders_rep VALUES (7,44,150,0,0,1,0)")
        .unwrap();
    assert_eq!(versions()[1].stats.unwrap().open_left, 1);
    reports
        .execute_batch(
            "UPDATE orders_rep SET closedate=230, profitbtc=-50, deleted=1 WHERE buydate=150",
        )
        .unwrap();
    assert_eq!(versions()[1].stats.unwrap().profit.unwrap().profit, 2.0);
    reports
        .execute_batch("UPDATE orders_rep SET basecurrency=0 WHERE buydate=150")
        .unwrap();
    assert!(versions()[1].stats.unwrap().profit.is_none());
    reports
        .execute_batch(
            "CREATE TABLE core_time_offset(core_uid, from_utc, offset_secs, observed_at, source);
         INSERT INTO core_time_offset VALUES (7,0,60,0,'fixture'),(7,230,0,0,'fixture');
         INSERT INTO orders_rep VALUES (7,44,240,250,1,0,0);",
        )
        .unwrap();
    assert_eq!(versions()[0].stats.unwrap().profit.unwrap().profit, 1.);
    // Both sides of the change now belong to one version and one currency.
    reports
        .execute_batch(
            "UPDATE core_time_offset SET offset_secs=20 WHERE from_utc=0;
        INSERT INTO orders_rep VALUES (7,44,225,226,2,0,0);",
        )
        .unwrap();
    assert_eq!(versions()[0].stats.unwrap().profit.unwrap().profit, 3.);
    reports
        .execute_batch("UPDATE core_time_offset SET offset_secs='bad' WHERE from_utc=0;")
        .unwrap();
    let list = versions();
    assert_eq!(list.len(), 2);
    assert!(list.iter().all(|v| v.stats.is_none()));
}
