//! A traced order's trade, from a replica with a core's own columns to the deal `operation_get`
//! shows.

use rusqlite::types::Value as Sql;

use super::*;
use crate::config::paths;
use crate::db::test_support::core_replica;

/// Set in the child process that owns the synthetic report root.
const ROOT: &str = "MOON_TRACED_DEAL_ROOT";

/// The entry of `coin` created at `created_ms` UTC on a core three hours ahead.
fn trace(coin: &str, created_ms: i64) -> TracedOrder {
    TracedOrder {
        market: coin.into(),
        short: false,
        uid: 1,
        entry_created_ms: Some(created_ms),
        core_offset_secs: Some(10_800),
        entry: None,
        end: None,
    }
}

/// The report root and its lease are process-global, so the read runs in a child of its own.
#[test]
fn a_closed_trade_is_read_from_a_real_replica_to_the_deal() {
    let Some(root) = std::env::var_os(ROOT) else {
        let root = std::env::temp_dir().join(format!("moon-traced-deal-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "automation::reports::deal::tests::a_closed_trade_is_read_from_a_real_replica_to_the_deal",
                "--nocapture",
            ])
            .env(ROOT, &root)
            .output()
            .unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    };
    assert!(paths::set_data_dir_override(root.into()));
    // The core's clock reads three hours more.
    const CREATED: i64 = 1_780_000_000_000;
    const LOCAL: i64 = CREATED + 10_800_000;
    let conn = rusqlite::Connection::open(paths::reports_db_path()).unwrap();
    core_replica::build(&conn);
    core_replica::measure_offset(&conn, 79, 10_800);
    let row = |rec: i64, coin: &str, closed: bool| {
        core_replica::put(
            &conn,
            79,
            rec,
            &[
                ("coin", Sql::Text(coin.into())),
                ("isshort", Sql::Integer(0)),
                ("emulator", Sql::Integer(1)),
                ("buysetdatems", Sql::Integer(LOCAL)),
                ("buydate", Sql::Integer(LOCAL / 1000 + 5)),
                ("buydatems", Sql::Integer(LOCAL + 5_000)),
                (
                    "closedate",
                    Sql::Integer(if closed { LOCAL / 1000 + 60 } else { 0 }),
                ),
                ("boughtq", Sql::Real(129.0)),
                ("quantity", Sql::Real(129.0)),
                ("buyprice", Sql::Real(0.058)),
                ("sellprice", Sql::Real(0.059)),
                ("profitbtc", Sql::Real(0.1)),
                ("basecurrency", Sql::Integer(1)),
                ("reportuid", Sql::Integer(-rec)),
                ("sellreason", Sql::Text("Sell Price".into())),
            ],
        );
    };
    row(11, "ACE", true);
    row(12, "BEN", false);
    drop(conn);
    drop(crate::db::valuation::open_store(&paths::valuation_db_path()).unwrap());
    let _permit = crate::db::report_recovery::prepare().expect("synthetic lease");
    let scope = Scope {
        cores: vec![79],
        ..Default::default()
    };
    let read = |trace: &TracedOrder| traced(&scope, trace, std::slice::from_ref(&trace.market));

    let ReportDeal::Found(closed) = read(&trace("ACE", CREATED)).unwrap() else {
        panic!("the closed trade is not found");
    };
    assert_eq!(
        (closed.new_rec_id, closed.report_uid, closed.closed),
        (11, Some(-11), true)
    );
    assert_eq!(closed.bought_quantity, Some(129.0));
    let trade = closed.trade.expect("the trade as the report shows it");
    assert_eq!(trade["new_rec_id"], "11");
    assert_eq!(trade["sellprice"], 0.059);
    assert_eq!(trade["open_utc_ms"], CREATED + 5_000);

    let ReportDeal::Found(open) = read(&trace("BEN", CREATED)).unwrap() else {
        panic!("the open trade is not found");
    };
    assert!(!open.closed && open.trade.is_none());
    assert_eq!(open.bought_quantity, Some(129.0));

    // An entry that never filled has no row, and one whose core clock is unknown cannot be matched.
    assert_eq!(
        read(&trace("ACE", CREATED + 1000)).unwrap(),
        ReportDeal::NotFound
    );
    let unmeasured = TracedOrder {
        core_offset_secs: None,
        ..trace("ACE", CREATED)
    };
    assert!(matches!(read(&unmeasured).unwrap(), ReportDeal::Unknown(_)));
}
