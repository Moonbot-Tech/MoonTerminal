//! Regression tests for Report filtering, money, Mini App entry rates and trade history.

use rusqlite::types::Value;
use rusqlite::{Connection, params};

use crate::db::QuoteCurrency;

use super::{
    PeriodBasis, ReportFilter, ReportStrategyKey, RowScope, SideFilter, distinct_strategies,
    query_chart_trade_history, query_chart_trade_history_for_cores, query_reports, query_totals,
};

/// Ignoring the grant, basis, activity or settled sign would count one of these winning decoys.
#[test]
fn exchange_win_counts_follow_report_filters_and_zero_is_not_a_win() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE orders_rep (
        core_uid INTEGER, newrecid INTEGER, buydate INTEGER, closedate INTEGER,
        profitbtc REAL, spentbtc REAL, basecurrency INTEGER, emulator INTEGER, deleted INTEGER);
        INSERT INTO orders_rep VALUES
        (1,1,110,150,5,100,1,0,0),
        (1,2,110,160,-3,100,1,0,0),
        (1,3,110,170,0,100,1,0,0),
        (1,4,50,180,7,100,1,0,0),
        (1,5,110,0,100,100,1,0,0),
        (1,6,110,180,100,100,1,1,0),
        (1,7,110,180,100,100,1,0,1),
        (2,1,110,180,100,100,1,0,0);",
    )
    .unwrap();
    let mut filter = ReportFilter {
        core_uids: vec![1],
        date_from: Some(100),
        date_to: Some(200),
        emulator: Some(false),
        rows: RowScope::Closed,
        ..Default::default()
    };
    assert_eq!(super::query_report_wins(&conn, &filter).unwrap(), (2, 4));
    filter.period_basis = PeriodBasis::OpenDate;
    assert_eq!(super::query_report_wins(&conn, &filter).unwrap(), (1, 3));
    filter.core_uids = vec![crate::config::NO_MATCH_CORE_UID];
    assert_eq!(super::query_report_wins(&conn, &filter).unwrap(), (0, 0));
}

/// Removing the exact core, exact coin, or inclusive close-date predicate from
/// `query_chart_trade_history` admits one of the independently seeded decoys, while filtering on
/// buy date drops record 11 even though its close date is inside the selected Report interval.
#[test]
fn chart_history_keeps_the_exact_core_coin_and_report_close_window() {
    let conn = Connection::open_in_memory().expect("open chart-history fixture");
    conn.execute_batch(include_str!("../test_support/chart.sql"))
        .expect("seed chart-history fixture");

    let filter = ReportFilter {
        date_from: Some(100),
        date_to: Some(200),
        ..ReportFilter::default()
    };
    let result = query_chart_trade_history(&conn, 7, &["btcusdt".to_string()], Some(&filter), 10)
        .expect("query exact chart history");

    assert_eq!(
        result
            .records
            .iter()
            .map(|record| (record.record_id, record.buy_date, record.close_date))
            .collect::<Vec<_>>(),
        vec![(12, 100, 200), (11, 50, 100)]
    );
    assert!(!result.truncated);
}

/// `report_read/scope.rs::append_row_scope` and `report_read/scope.rs::build_where` must both retain their
/// `core_uid IN (...)` guards. Removing both makes the present-but-empty sentinel scope read every
/// core, so a Report footer can show money for a preset that visibly contains no cores.
#[test]
fn a_zero_core_uid_filter_matches_no_rows_and_zero_totals() {
    let conn = Connection::open_in_memory().expect("open sentinel Report fixture");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL, core_name TEXT, newrecid INTEGER NOT NULL,
             closedate INTEGER, profitbtc REAL, basecurrency INTEGER, coin TEXT
         );
         CREATE TABLE closed_sell_reports (
             core_uid INTEGER NOT NULL, core_name TEXT, db_id INTEGER NOT NULL,
             closedate INTEGER, profitbtc REAL, basecurrency INTEGER, coin TEXT
         );
         INSERT INTO orders_rep VALUES (11, 'OFFSET', 1, 100, 12.5, 1, 'BTCUSDT');
         INSERT INTO closed_sell_reports VALUES (29, 'LEGACY', 2, 110, -3.0, 1, 'ETHUSDT');",
    )
    .expect("seed two physical Report sources");
    let axis = crate::db::ReportAxis::from_measured(
        std::collections::HashMap::from([
            (
                11,
                vec![crate::db::OffsetSegment {
                    from_utc: 0,
                    offset_secs: 3_600,
                }],
            ),
            (
                crate::config::NO_MATCH_CORE_UID,
                vec![crate::db::OffsetSegment {
                    from_utc: 0,
                    offset_secs: 3_600,
                }],
            ),
        ]),
        jiff::tz::TimeZone::UTC,
    );
    let no_match = ReportFilter {
        core_uids: vec![crate::config::NO_MATCH_CORE_UID],
        rows: RowScope::Closed,
        axis: axis.clone(),
        ..ReportFilter::default()
    };
    let no_match_rows = query_reports(&conn, &no_match, "closedate", false, 100)
        .expect("read sentinel Report scope");
    let no_match_totals = query_totals(&conn, &no_match)
        .expect("total sentinel Report scope")
        .quotes;
    assert!(
        no_match_rows.rows.is_empty(),
        "the non-issued sentinel uid must not admit either physical source"
    );
    assert_eq!(no_match_totals.orders, 0);
    assert!(no_match_totals.totals.is_empty());

    let unscoped = ReportFilter {
        rows: RowScope::Closed,
        axis,
        ..ReportFilter::default()
    };
    let unscoped_rows = query_reports(&conn, &unscoped, "closedate", false, 100)
        .expect("read unscoped Report rows");
    let unscoped_totals = query_totals(&conn, &unscoped)
        .expect("total unscoped Report rows")
        .quotes;
    assert_eq!(
        unscoped_rows.rows.len(),
        2,
        "an absent scope still reads both sources"
    );
    assert_eq!(unscoped_totals.orders, 2);
    assert_eq!(unscoped_totals.totals[0].profit, 9.5);
}

/// `report_read/chart.rs:query_chart_trade_history` — replacing `quote::effective_ordinal_expr` with
/// the raw `basecurrency` column reads a COIN-M row's mislabeled persisted currency (USDT)
/// instead of its market-derived one (BTC), so the hover card would show a BTC amount labeled
/// USDT — wrong by the BTC price, and presented as a precise figure.
#[test]
fn chart_history_quote_settles_a_coin_m_liquidation_in_its_true_currency() {
    let conn = Connection::open_in_memory().expect("open coin-m chart-history fixture");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL,
             newrecid INTEGER NOT NULL,
             coin TEXT,
             fname TEXT,
             buydate INTEGER,
             closedate INTEGER,
             buyprice REAL,
             sellprice REAL,
             quantity REAL,
             isshort INTEGER,
             profitbtc REAL,
             spentbtc REAL,
             basecurrency INTEGER
         );
         INSERT INTO orders_rep VALUES
             (7, 31, 'ETH_0926', 'BinanceQ_USD-ETH_0926_09-09-2025 07-57-19_2.bin',
              100, 200, 3600.0, 3650.0, 0.5, 0, 12.5, 1800.0, 1);",
    )
    .expect("seed coin-m chart-history fixture");

    let result = query_chart_trade_history(&conn, 7, &["ETH_0926".to_string()], None, 10)
        .expect("query coin-m chart history");

    assert_eq!(result.records.len(), 1);
    assert_eq!(
        result.records[0].quote,
        Some(QuoteCurrency::btc()),
        "a COIN-M row's stored basecurrency (USDT) must not override the market-derived quote"
    );
}

/// Removing the limit-plus-one read or stable newest-first order makes the independently seeded
/// record 22 disappear from the first page or hides the fact that record 21 was omitted.
#[test]
fn chart_history_reports_a_deterministic_newest_first_cap() {
    let conn = Connection::open_in_memory().expect("open chart-history cap fixture");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL, newrecid INTEGER NOT NULL, coin TEXT,
             buydate INTEGER, closedate INTEGER, buyprice REAL, sellprice REAL,
             quantity REAL, isshort INTEGER
         );
         INSERT INTO orders_rep VALUES
             (9, 21, 'ETHUSDT', 10, 20, 1.0, 2.0, 3.0, 0),
             (9, 22, 'ETHUSDT', 11, 30, 2.0, 3.0, 4.0, 1);",
    )
    .expect("seed chart-history cap fixture");

    let result = query_chart_trade_history(&conn, 9, &["ETHUSDT".to_string()], None, 1)
        .expect("query capped chart history");
    assert_eq!(
        result
            .records
            .iter()
            .map(|record| record.record_id)
            .collect::<Vec<_>>(),
        vec![22]
    );
    assert!(result.truncated);
}

/// Keeping the legacy source's synthetic zero rec-id instead of its projected `db_id` makes a
/// Report click unable to focus the independently seeded legacy trade 77.
#[test]
fn chart_history_preserves_legacy_identity_for_clicked_trade_focus() {
    let conn = Connection::open_in_memory().expect("open legacy chart-history fixture");
    conn.execute_batch(
        "CREATE TABLE closed_sell_reports (
             core_uid INTEGER NOT NULL, db_id INTEGER NOT NULL, coin TEXT,
             buydate INTEGER, closedate INTEGER, buyprice REAL, sellprice REAL,
             quantity REAL, isshort INTEGER
         );
         CREATE TABLE orders_rep (core_uid INTEGER NOT NULL, newrecid INTEGER NOT NULL);
         INSERT INTO closed_sell_reports VALUES
             (5, 77, 'SOLUSDT', 100, 200, 9.0, 11.0, 4.0, 0);",
    )
    .expect("seed legacy chart-history fixture");

    let result = query_chart_trade_history(&conn, 5, &["SOLUSDT".to_string()], None, 10)
        .expect("query legacy chart history");
    assert_eq!(
        result
            .records
            .iter()
            .map(|record| record.record_id)
            .collect::<Vec<_>>(),
        vec![77]
    );
}

/// Removing mandatory-column gating from `valuation::coverage_sql` would make this query refer to
/// absent `closedate`, `basecurrency`, and `profitbtc` columns while a core schema is still loading.
#[test]
fn totals_tolerate_skeleton_replica_with_valuation_attached() {
    let _health = super::super::valuation::test_health_guard();
    let dir = std::env::temp_dir().join(format!(
        "moonterminal-report-skeleton-{}-{}",
        std::process::id(),
        crate::util::now_unix_ms_i64()
    ));
    std::fs::create_dir_all(&dir).expect("create valuation fixture directory");
    let valuation_path = dir.join("valuation.sqlite");
    drop(
        super::super::valuation::open_store(&valuation_path).expect("initialize valuation fixture"),
    );

    let conn = Connection::open_in_memory().expect("open report fixture");
    super::super::init_db(&conn).expect("initialize skeleton report database");
    super::super::test_support::rep_init(&conn);
    conn.execute(
        "INSERT INTO orders_rep (core_uid, core_name, newrecid) VALUES (1, 'Loading', 7)",
        [],
    )
    .expect("seed one skeleton report row");
    let valuation_sql = format!(
        "ATTACH DATABASE '{}' AS valuation",
        valuation_path.to_string_lossy().replace('\'', "''")
    );
    conn.execute(&valuation_sql, [])
        .expect("attach valuation fixture");

    let totals = query_totals(&conn, &ReportFilter::default())
        .expect("query totals before the complete schema arrives")
        .quotes;
    assert_eq!(totals.orders, 1);
    assert_eq!(totals.unknown_orders, 1);
    assert!(totals.totals.is_empty());
    assert_eq!(totals.valuation.unwrap_or_default().eligible_orders, 0);

    drop(conn);
    std::fs::remove_dir_all(&dir).expect("remove valuation fixture directory");
}

/// Retrying only the physical source that hit valuation corruption, or reusing the first attempt's
/// accumulators, would count the skeleton source twice; a whole native retry must return exactly
/// one unknown row and one USDC row while leaving healthy report writes enabled.
#[test]
fn totals_restart_from_empty_accumulators_after_valuation_corruption() {
    let _health = super::super::valuation::test_health_guard();
    let _integrity = super::super::integrity::test_state_guard();
    super::super::integrity::reset_test_state();
    let dir = std::env::temp_dir().join(format!(
        "moonterminal-report-valuation-retry-{}-{}",
        std::process::id(),
        crate::util::now_unix_ms_i64()
    ));
    std::fs::create_dir_all(&dir).expect("create totals retry fixture");
    let valuation_path = dir.join("valuation.sqlite");
    let store =
        super::super::valuation::open_store(&valuation_path).expect("open valuation retry fixture");
    let transaction = store
        .unchecked_transaction()
        .expect("begin prepared-value seed");
    for row_id in 0..2_000i64 {
        transaction
            .execute(
                "INSERT INTO trade_values (
                     source_kind, core_uid, row_id, algorithm_version, closedate,
                     quote_ordinal, profit_quote, spent_quote, rate_minute_utc,
                     rate_usdt, profit_usdt, spent_usdt, valued_at_ms
                 ) VALUES (1, 1, ?1, 1, 1700000000, 8, 20.0, 100.0, 1699999980,
                           1.0, 20.0, 100.0, 1700000100000)",
                [row_id],
            )
            .expect("seed prepared value");
    }
    transaction.commit().expect("commit prepared values");

    let conn = Connection::open_in_memory().expect("open report retry fixture");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL, newrecid INTEGER NOT NULL, profitbtc REAL
         );
         INSERT INTO orders_rep VALUES (1, 1, 10.0);
         CREATE TABLE closed_sell_reports (
             core_uid INTEGER NOT NULL, db_id INTEGER NOT NULL, closedate INTEGER,
             basecurrency INTEGER, profitbtc REAL, spentbtc REAL
         );
         INSERT INTO closed_sell_reports VALUES (1, 1, 1700000000, 8, 20.0, 100.0);",
    )
    .expect("seed two physical report sources");
    let attach = format!(
        "ATTACH DATABASE '{}' AS valuation",
        valuation_path
            .to_string_lossy()
            .replace('\\', "/")
            .replace('\'', "''")
    );
    conn.execute(&attach, []).expect("attach healthy valuation");
    super::super::valuation::is_attached(&conn);
    super::super::test_support::corrupt_leaf_page(
        store,
        &valuation_path,
        "sqlite_autoindex_trade_values_1",
    );

    let totals = query_totals(&conn, &ReportFilter::default())
        .expect("fall back to a complete native totals retry")
        .quotes;
    assert_eq!(totals.orders, 2);
    assert_eq!(totals.unknown_orders, 1);
    assert_eq!(totals.totals.len(), 1);
    assert_eq!(totals.totals[0].currency.ticker(), "USDC");
    assert_eq!(totals.totals[0].orders, 1);
    assert_eq!(totals.totals[0].profit, 20.0);
    assert!(totals.valuation.is_none());
    assert!(!super::super::integrity::writes_blocked());

    drop(conn);
    super::super::integrity::reset_test_state();
    std::fs::remove_dir_all(dir).expect("remove totals retry fixture");
}

/// Plausible regression: replacing the grouped `basecurrency` selector in
/// `report_read::query_totals` with one global SUM must fail the separate USDT/USDC/BTC
/// assertions and would show users a fictitious cross-currency profit. Grouping the raw column
/// instead of its storage-class-guarded projection also merges malformed REAL 1.0 into USDT.
#[test]
fn totals_split_known_quotes_and_quarantine_unknown_money() {
    let conn = Connection::open_in_memory().expect("open report fixture");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
            core_uid INTEGER NOT NULL,
            core_name TEXT NOT NULL,
            newrecid INTEGER NOT NULL,
            profitbtc REAL,
            basecurrency,
            PRIMARY KEY (core_uid, newrecid)
         );
         INSERT INTO orders_rep
            (core_uid, core_name, newrecid, profitbtc, basecurrency)
         VALUES
            (1, 'A', 1, 10.0, 1),
            (1, 'A', 2, -2.0, 1),
            (2, 'B', 3, 3.5, 8),
            (3, 'C', 4, 0.00000125, 0),
            (4, 'D', 5, 999999.0, NULL),
            (4, 'D', 6, 888888.0, 26),
            (4, 'D', 7, 777777.0, 'USDT'),
            (5, 'E', 8, 666666.0, 1.0);",
    )
    .expect("seed mixed report totals");

    let totals = query_totals(&conn, &ReportFilter::default())
        .expect("query split totals")
        .quotes;

    assert_eq!(totals.orders, 8);
    assert_eq!(totals.unknown_orders, 4);
    assert_eq!(totals.totals.len(), 3);
    assert_eq!(totals.totals[0].currency.ticker(), "BTC");
    assert_eq!(totals.totals[0].profit, 0.00000125);
    assert_eq!(totals.totals[1].currency.ticker(), "USDT");
    assert_eq!(totals.totals[1].profit, 8.0);
    assert_eq!(totals.totals[2].currency.ticker(), "USDC");
    assert_eq!(totals.totals[2].profit, 3.5);
}

/// Seed long, short, open, Funding, and out-of-filter trades for the volume oracle.
///
/// Args:
///     quote: Persisted quote ordinal assigned to every fixture row.
///
/// Returns:
///     An in-memory report replica whose stored spend is deliberately unrelated to notional.
fn traded_volume_report(quote: i64) -> Connection {
    let conn = Connection::open_in_memory().expect("open traded-volume report fixture");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL, newrecid INTEGER NOT NULL, closedate INTEGER,
             basecurrency INTEGER, profitbtc REAL, spentbtc REAL, boughtq REAL,
             buyprice REAL, sellprice REAL, sellreason TEXT, isshort INTEGER
         );",
    )
    .expect("create traded-volume report schema");
    let rows = [
        // Long: 2 * 100 entry + 2 * 110 exit = 420.
        (
            1,
            1,
            1_700_000_000,
            20.0,
            1.0,
            2.0,
            100.0,
            110.0,
            "Sell Price",
            0,
        ),
        // Short: 3 * 80 entry + 3 * 70 exit = 450, still unsigned.
        (
            1,
            2,
            1_700_000_060,
            30.0,
            2.0,
            3.0,
            80.0,
            70.0,
            "Buy Price",
            1,
        ),
        // Row 3 carries closedate 0, so it is OPEN: it counts in `open`, not in the closed Report
        // profit/count, and never in volume eligibility either way. Row 4 IS closed and its
        // profit/count land in the closed totals, but its Funding reason keeps it out of volume.
        (1, 3, 0, 40.0, 3.0, 5.0, 10.0, 20.0, "Sell Price", 0),
        (1, 4, 1_700_000_120, 50.0, 4.0, 4.0, 5.0, 6.0, "Funding", 0),
        // The Report filter excludes this otherwise valid closed trade from every aggregate.
        (
            2,
            5,
            1_700_000_180,
            60.0,
            5.0,
            10.0,
            1.0,
            2.0,
            "Sell Price",
            0,
        ),
    ];
    for (core, id, closedate, profit, spent, qty, buy, sell, reason, short) in rows {
        conn.execute(
            "INSERT INTO orders_rep VALUES
             (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            rusqlite::params![
                core, id, closedate, quote, profit, spent, qty, buy, sell, reason, short
            ],
        )
        .expect("seed traded-volume row");
    }
    conn
}

/// `report_read/sums.rs::entry_spend_sql` must retain its non-Funding predicate. Dropping
/// `AND {funding}` would count the deliberately positive-spend Funding row in the average-order
/// denominator, quietly moving every single-core Report percentage and understating exclusions.
#[test]
fn average_order_spend_excludes_positive_spend_funding_rows() {
    let conn = traded_volume_report(1);
    let totals = query_totals(
        &conn,
        &ReportFilter {
            core_uids: vec![1],
            ..ReportFilter::default()
        },
    )
    .expect("query average-order spend")
    .quotes;

    assert_eq!(
        totals.orders, 3,
        "two trades plus the Funding row are closed"
    );
    assert_eq!(totals.entry_spend.counted_orders, 2);
    assert_eq!(totals.entry_spend.totals.len(), 1);
    let usdt = &totals.entry_spend.totals[0];
    assert_eq!(usdt.orders, 2);
    assert_eq!(usdt.spent, 3.0, "only the 1.0 and 2.0 trade spends count");
    assert_eq!(
        usdt.profit, 50.0,
        "the denominator and profit share those two rows"
    );
}

/// An empty core filter must name the distinct cores that contributed a counted order, and the
/// sliced read must state the same count.
///
/// Breakage: summing per-quote `COUNT(DISTINCT core_uid)`, which reports one core that traded
/// two quotes as two, or counting a Funding row, a zero spend, or a still-open row. An explicit
/// core list stays at zero because the footer names that list's own length.
#[test]
fn empty_core_filter_counts_distinct_counted_cores_once() {
    let conn = Connection::open_in_memory().expect("open counted-cores fixture");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL, newrecid INTEGER NOT NULL, closedate INTEGER,
             basecurrency INTEGER, profitbtc REAL, spentbtc REAL, sellreason TEXT
         );
         INSERT INTO orders_rep VALUES
             (7, 1, 1700000000, 1, 10.0, 100.0, 'Sell Price'),
             (7, 2, 1700000060, 8, 4.0, 40.0, 'Sell Price'),
             (8, 3, 1700000120, 1, 6.0, 60.0, 'Sell Price'),
             (9, 4, 1700000180, 1, 50.0, 4.0, 'Funding'),
             (10, 5, 1700000240, 1, 1.0, 0.0, 'Sell Price'),
             (11, 6, 0, 1, 9.0, 90.0, 'Sell Price');",
    )
    .expect("seed counted cores");

    let all = query_totals(&conn, &ReportFilter::default()).expect("all-cores totals");
    assert_eq!(
        all.quotes.counted_cores, 2,
        "cores 7 and 8 only: two quotes are one core, and Funding, zero spend, and an open row are not"
    );
    let explicit = query_totals(
        &conn,
        &ReportFilter {
            core_uids: vec![7, 8],
            ..ReportFilter::default()
        },
    )
    .expect("explicit totals");
    assert_eq!(explicit.quotes.counted_cores, 0);

    let filter = ReportFilter {
        rows: RowScope::Closed,
        ..ReportFilter::default()
    };
    let slices = [super::TotalsSlice {
        core_uids: None,
        date_from: None,
        date_to: None,
    }];
    let sliced = super::query_totals_sliced(&conn, &filter, &slices).expect("sliced totals");
    let own = query_totals(&conn, &filter).expect("closed all-cores totals");
    assert_eq!(own.quotes.counted_cores, 2);
    assert_eq!(sliced[0].quotes.counted_cores, own.quotes.counted_cores);
}

/// A page of funding payments must not displace the latest actual trades.
#[test]
fn mini_trade_limit_skips_funding_without_changing_notifications() {
    let conn = traded_volume_report(1);
    conn.execute_batch(
        "INSERT INTO orders_rep (core_uid, newrecid, closedate, sellreason)
         VALUES (1, 6, 1700000180, 'Funding'), (1, 7, 1700000240, 'Funding');",
    )
    .unwrap();
    let mut filter = ReportFilter {
        core_uids: vec![1],
        ..Default::default()
    };
    assert_eq!(
        super::query_mini_trades(&conn, &filter, 2).unwrap().rec_ids,
        [2, 1]
    );
    assert_eq!(
        super::query_notify_trades(&conn, &filter, 5)
            .unwrap()
            .rec_ids,
        [7, 6, 4, 2, 1]
    );
    filter.date_from = Some(1700000120);
    assert!(
        super::query_mini_trades(&conn, &filter, 2)
            .unwrap()
            .rows
            .is_empty()
    );
}

/// Removing the exit leg, signing short quantity, reusing `spentbtc`, moving the closed/Funding
/// predicates into `build_where`, or coupling volume completeness to profit coverage turns one of
/// these exact assertions red and would misstate the current filtered Report footer.
/// The Mini App-only rate projection must follow the same mode and omit Funding without adding
/// a column to the desktop grid.
#[test]
fn filtered_traded_volume_is_unsigned_two_sided_and_uses_the_active_rate_mode() {
    let filter = |valuation| ReportFilter {
        core_uids: vec![1],
        valuation,
        ..ReportFilter::default()
    };

    let current_conn = traded_volume_report(1);
    let mini = super::query_mini_trades(&current_conn, &filter(super::ValuationMode::Current), 50)
        .expect("query Mini App entry rates");
    let rate_ix = mini
        .cols
        .iter()
        .position(|c| c == super::MINI_ENTRY_VOLUME_RATE_COLUMN)
        .unwrap();
    assert_eq!(mini.rec_ids, [2, 1]);
    for row in &mini.rows {
        assert_eq!(row[rate_ix], Value::Real(1.0));
    }
    assert!(
        !super::display_columns(&current_conn)
            .unwrap()
            .iter()
            .any(|c| c == super::MINI_ENTRY_VOLUME_RATE_COLUMN)
    );
    current_conn
        .execute("UPDATE orders_rep SET profitbtc=NULL WHERE newrecid=2", [])
        .expect("remove profit without changing the short trade's price legs");
    let current_result = query_totals(&current_conn, &filter(super::ValuationMode::Current))
        .expect("query current-rate traded volume");
    let current = current_result.quotes;
    assert_eq!(
        current.orders, 3,
        "the still-open row (newrecid 3) no longer counts as a closed Report row"
    );
    assert_eq!(
        current.totals[0].profit, 70.0,
        "closed profit drops the open row's 40.0 (row 2's profit stays NULL and uncounted)"
    );
    assert_eq!(
        current_result.open.orders, 1,
        "the still-open row is tallied apart from the closed count"
    );
    assert_eq!(
        current_result.open.totals[0].profit, 40.0,
        "the open row's raw profitbtc reappears as unrealized money, not realized profit"
    );
    assert_eq!(current.traded_volume.eligible_orders, 2);
    assert_eq!(current.traded_volume.reconstructed_orders, 2);
    assert_eq!(current.traded_volume.totals[0].amount, 870.0);
    assert_eq!(current.traded_volume.totals[0].reconstructed, 2);
    assert_eq!(
        current.traded_volume.usdt,
        Some(870.0),
        "current USDT identity rate is 1.0"
    );

    let _health = super::super::valuation::test_health_guard();
    let dir = per_row_dir("traded-volume");
    let valuation_path = dir.join("valuation.sqlite");
    let store = super::super::valuation::open_store(&valuation_path)
        .expect("initialize traded-volume valuation fixture");
    store
        .execute_batch(
            "INSERT INTO trade_values (
                 source_kind, core_uid, row_id, algorithm_version, closedate, quote_ordinal,
                 profit_quote, spent_quote, rate_minute_utc, rate_usdt, profit_usdt, spent_usdt,
                 valued_at_ms
             ) VALUES
                 (0, 1, 1, 2, 1700000000, 8, 20.0, 1.0, 1699999980, 0.5, 10.0, 0.5, 1700000100000),
                 (0, 1, 2, 2, 1700000060, 8, 30.0, 2.0, 1700000040, 0.5, 15.0, 1.0, 1700000160000);",
        )
        .expect("seed historical traded-volume rates");
    drop(store);
    let historical_conn = traded_volume_report(8);
    attach_valuation(&historical_conn, &valuation_path);
    let mini = super::query_mini_trades(
        &historical_conn,
        &filter(super::ValuationMode::Historical),
        50,
    )
    .expect("query historical Mini App entry rates");
    let rate_ix = mini
        .cols
        .iter()
        .position(|c| c == super::MINI_ENTRY_VOLUME_RATE_COLUMN)
        .unwrap();
    assert_eq!(mini.rec_ids, [2, 1]);
    for row in &mini.rows {
        assert_eq!(row[rate_ix], Value::Real(0.5));
    }
    let historical_result =
        query_totals(&historical_conn, &filter(super::ValuationMode::Historical))
            .expect("query historical traded volume");
    let historical = historical_result.quotes;
    assert_eq!(
        historical.orders, 3,
        "the still-open row (newrecid 3) no longer counts as a closed Report row"
    );
    assert_eq!(
        historical.totals[0].profit, 100.0,
        "closed profit drops the open row's 40.0"
    );
    assert_eq!(
        historical_result.open.orders, 1,
        "the still-open row is tallied apart from the closed count"
    );
    assert_eq!(
        historical_result.open.totals[0].profit, 40.0,
        "the open row's raw profitbtc reappears as unrealized money, not realized profit"
    );
    assert_eq!(historical.traded_volume.totals[0].amount, 870.0);
    assert_eq!(
        historical.traded_volume.usdt,
        Some(435.0),
        "historical fixture rate is deliberately 0.5 rather than current identity 1.0"
    );

    drop(historical_conn);
    std::fs::remove_dir_all(dir).expect("remove traded-volume fixture directory");
}

/// `report_read/scope.rs:closed_row_predicate` / `open_row_predicate` — dropping the `typeof(...)` gate
/// from the closed predicate, or hand-spelling the open one instead of the literal `NOT <closed>`,
/// breaks the partition every Report money figure depends on: a row can then count as BOTH closed
/// and open (its money stated twice, once realized and once floating) or as NEITHER (it vanishes
/// from the footer while still sitting in the grid). `NULL`, zero, a negative, a normal positive
/// and a non-numeric TEXT `closedate` must each land on exactly one side.
#[test]
fn closed_and_open_row_predicates_partition_every_closedate_shape_exactly_once() {
    let conn = Connection::open_in_memory().expect("open row-scope partition fixture");
    conn.execute_batch(
        "CREATE TABLE orders_rep (newrecid INTEGER NOT NULL, closedate);
         INSERT INTO orders_rep (newrecid, closedate) VALUES
             (1, NULL),
             (2, 0),
             (3, -5),
             (4, 7),
             (5, 'not-a-date');",
    )
    .expect("seed row-scope partition fixture");

    let cols: std::collections::HashSet<String> = ["closedate".to_string()].into_iter().collect();
    let closed = super::closed_row_predicate(&cols).expect("closed predicate available");
    let open = super::open_row_predicate(&cols).expect("open predicate available");

    let ids = |predicate: &str| -> Vec<i64> {
        let sql = format!("SELECT newrecid FROM orders_rep r WHERE {predicate} ORDER BY newrecid");
        let mut stmt = conn.prepare(&sql).expect("prepare partition query");
        stmt.query_map([], |r| r.get(0))
            .expect("run partition query")
            .map(|r| r.expect("row"))
            .collect()
    };

    let closed_ids = ids(&closed);
    let open_ids = ids(&open);

    assert_eq!(
        closed_ids,
        vec![4],
        "only the usable positive numeric closedate counts as closed"
    );
    assert_eq!(
        open_ids,
        vec![1, 2, 3, 5],
        "NULL, zero, a negative and a non-numeric closedate all count as open, \
         including under SQLite's TEXT-sorts-above-every-number storage-class ordering"
    );

    let mut all: Vec<i64> = closed_ids.iter().chain(open_ids.iter()).copied().collect();
    all.sort_unstable();
    assert_eq!(
        all,
        vec![1, 2, 3, 4, 5],
        "every row must land in exactly one scope -- no double count, no vanish"
    );
}

/// `report_read/passes.rs:query_totals_attempt` — folding the closed pass back into the combined
/// `ClosedAndOpen` scope (what a "save a round trip" simplification looks like) pulls a
/// still-open row into the same SELECT the valuation coverage aggregate and unified USDT total
/// are read from. Coverage's `eligible`/`valued` predicates test only whether a row's quote is
/// KNOWN, never whether it closed (`valuation::coverage_sql`), so an open row with a USDT-quoted
/// profit is valued through the IDENTITY arm regardless of its close state, and its unrealized
/// money is silently added to a total the footer promotes as realized and complete.
#[test]
fn totals_valuation_coverage_and_usdt_total_cover_the_closed_row_only() {
    let conn = Connection::open_in_memory().expect("open coverage-scope fixture");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL, newrecid INTEGER NOT NULL, closedate INTEGER,
             basecurrency INTEGER, profitbtc REAL, spentbtc REAL
         );
         INSERT INTO orders_rep VALUES
             -- Closed, quote already USDT (ordinal 1): valued through the IDENTITY arm alone.
             (1, 1, 1700000000, 1, 100.0, 10.0),
             -- Still open (closedate 0), same USDT quote: must never enter coverage or the
             -- unified USDT total, however eligible its quote looks.
             (1, 2, 0, 1, 9999.0, 10.0);",
    )
    .expect("seed coverage-scope fixture");

    let _health = super::super::valuation::test_health_guard();
    let dir = per_row_dir("coverage-scope");
    let valuation_path = dir.join("valuation.sqlite");
    drop(super::super::valuation::open_store(&valuation_path).expect("initialize empty cache"));
    attach_valuation(&conn, &valuation_path);

    let filter = ReportFilter {
        core_uids: vec![1],
        valuation: super::ValuationMode::Historical,
        ..ReportFilter::default()
    };
    let result = query_totals(&conn, &filter).expect("query coverage-scope totals");

    assert_eq!(
        result.quotes.orders, 1,
        "the closed pass must select the closed row alone"
    );
    let coverage = result
        .quotes
        .valuation
        .as_ref()
        .expect("historical mode always publishes a coverage aggregate");
    assert_eq!(
        coverage.eligible_orders, 1,
        "the open row's known USDT quote must not enter coverage eligibility"
    );
    assert_eq!(
        coverage.valued_orders, 1,
        "the open row must not count as valued"
    );
    assert_eq!(
        coverage.usdt.as_ref().map(|u| u.profit),
        Some(100.0),
        "the unified USDT total must state the closed row's profit alone"
    );
    assert_eq!(
        result.open.orders, 1,
        "the open row is tallied apart from the closed pass"
    );
    assert_eq!(
        result.open.totals[0].profit, 9999.0,
        "the open row's raw profit stays in the open tally, never folded into the closed total"
    );

    drop(conn);
    std::fs::remove_dir_all(dir).expect("remove coverage-scope fixture directory");
}

/// `report_read/passes.rs::query_totals_attempt` -- making the open pass unconditional makes a closed-only
/// Report footer name an active position the grid excludes; `query_reports_attempt` must preserve
/// the same closed, open, and combined partition for the table and CSV export.
///
/// The independent fixture has one durable closed trade and one still-running position. Its row
/// counts and separate open tally are compared under every `RowScope`, so neither query can widen
/// the user-visible universe without disagreeing with those fixed fixture facts.
#[test]
fn report_row_scope_keeps_rows_and_open_totals_in_the_same_partition() {
    let conn = Connection::open_in_memory().expect("open Report row-scope fixture");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL, newrecid INTEGER NOT NULL, closedate INTEGER,
             basecurrency INTEGER, profitbtc REAL, coin TEXT
         );
         INSERT INTO orders_rep VALUES
             (1, 1, 1_700_000_000, 1, 10.0, 'CLOSED'),
             (1, 2, 0, 1, 99.0, 'OPEN');",
    )
    .expect("seed Report row-scope fixture");

    let summary = |rows| {
        let filter = ReportFilter {
            rows,
            ..ReportFilter::default()
        };
        let table = query_reports(&conn, &filter, "closedate", false, 100)
            .expect("query Report rows for scope");
        let totals = query_totals(&conn, &filter).expect("query Report totals for scope");
        (table.rows.len(), totals.open.orders)
    };

    assert_eq!(
        summary(RowScope::Closed),
        (1, 0),
        "closed-only rows must suppress the separate open-position footer tally"
    );
    assert_eq!(
        summary(RowScope::Open),
        (1, 1),
        "the open scope must show and total the one active fixture position"
    );
    assert_eq!(
        summary(RowScope::ClosedAndOpen),
        (2, 1),
        "the combined scope must contain both fixture rows but only one active position"
    );
}

/// `report_read/scope.rs::append_row_scope` -- resolving `RowScope::ClosedAndOpenIfCurrent` ONCE for the
/// whole filter, instead of per offset group, makes a fleet spanning two clock offsets agree on a
/// single verdict even though the same true-UTC window boundary has demonstrably ended on one
/// core's own clock while still reaching the present on the other's.
///
/// Two cores share one `date_to` bound at exactly true-UTC `now`: `open_rows_for_bound`'s own
/// contract (`ended = now + offset_secs`, closed when `date_to < ended`) makes the AHEAD-of-UTC
/// core's window end at that instant (`now < now + 10_800` is false, so `date_to` is NOT before
/// `ended`... `open_rows_for_bound` calls it closed exactly when `date_to < ended`; with
/// `date_to == now` and `ended = now + 10_800`, `now < now + 10_800` holds, so the ahead core is
/// CLOSED) while the BEHIND-of-UTC core's window (`ended = now - 14_400`) has already fallen
/// behind `date_to == now`, so `now < now - 14_400` is false and it stays CURRENT. Each core's own
/// open position must therefore be admitted or dropped independently of the other.
#[test]
fn mixed_offset_row_scope_resolves_open_positions_independently_per_core() {
    let now = crate::util::now_unix_ms_i64().div_euclid(1_000);
    const BEHIND_CORE: u64 = 41; // UTC-4
    const BEHIND_OFFSET: i32 = -14_400;
    const AHEAD_CORE: u64 = 43; // UTC+3
    const AHEAD_OFFSET: i32 = 10_800;

    let conn = Connection::open_in_memory().expect("open mixed-offset fixture");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL, newrecid INTEGER NOT NULL, closedate INTEGER,
             basecurrency INTEGER, profitbtc REAL, coin TEXT
         );
         INSERT INTO orders_rep VALUES
             (41, 1, 0, 1, 5.0, 'BEHIND-OPEN'),
             (43, 2, 0, 1, 6.0, 'AHEAD-OPEN');",
    )
    .expect("seed mixed-offset fixture");

    let axis = crate::db::ReportAxis::from_measured(
        std::collections::HashMap::from([
            (
                BEHIND_CORE,
                vec![crate::db::OffsetSegment {
                    from_utc: 0,
                    offset_secs: BEHIND_OFFSET,
                }],
            ),
            (
                AHEAD_CORE,
                vec![crate::db::OffsetSegment {
                    from_utc: 0,
                    offset_secs: AHEAD_OFFSET,
                }],
            ),
        ]),
        jiff::tz::TimeZone::UTC,
    );
    let filter = ReportFilter {
        core_uids: vec![BEHIND_CORE, AHEAD_CORE],
        date_to: Some(now),
        rows: RowScope::ClosedAndOpenIfCurrent,
        axis,
        ..ReportFilter::default()
    };

    let table = query_reports(&conn, &filter, "closedate", false, 100)
        .expect("query mixed-offset Report rows");

    assert_eq!(
        table.core_uids,
        vec![BEHIND_CORE],
        "only the still-current BEHIND-of-UTC core's open row may survive; the AHEAD core's \
         window has already ended on its own clock and must contribute none"
    );
}

/// `db/report_read/scope.rs::append_row_scope` -- moving the shared coarse `closedate` range in front
/// of the complete closed-or-open predicate drops every open row, so a bounded report that still
/// reaches the present hides live money while retaining its in-window closed trades.
#[test]
fn coarse_closed_range_keeps_open_rows_outside_its_date_predicate() {
    const BEHIND_CORE: u64 = 61;
    const AHEAD_CORE: u64 = 62;
    let now = crate::util::now_unix_ms_i64().div_euclid(1_000);
    let from = now - 3_600;
    let to = now + 21_600;
    let conn = Connection::open_in_memory().expect("open coarse-range fixture");
    conn.execute_batch(&format!(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL, newrecid INTEGER NOT NULL, closedate INTEGER,
             basecurrency INTEGER, profitbtc REAL, coin TEXT
         );
         INSERT INTO orders_rep VALUES
             ({BEHIND_CORE}, 1, {}, 1, 1.0, 'BEHIND-CLOSED'),
             ({BEHIND_CORE}, 2, 0, 1, 2.0, 'BEHIND-OPEN'),
             ({AHEAD_CORE}, 3, {}, 1, 3.0, 'AHEAD-CLOSED'),
             ({AHEAD_CORE}, 4, 0, 1, 4.0, 'AHEAD-OPEN');",
        now - 14_400,
        now + 10_800,
    ))
    .expect("seed two offset groups with open and closed rows");
    let filter = ReportFilter {
        core_uids: vec![BEHIND_CORE, AHEAD_CORE],
        date_from: Some(from),
        date_to: Some(to),
        rows: RowScope::ClosedAndOpenIfCurrent,
        axis: crate::db::ReportAxis::from_measured(
            std::collections::HashMap::from([
                (
                    BEHIND_CORE,
                    vec![crate::db::OffsetSegment {
                        from_utc: 0,
                        offset_secs: -14_400,
                    }],
                ),
                (
                    AHEAD_CORE,
                    vec![crate::db::OffsetSegment {
                        from_utc: 0,
                        offset_secs: 10_800,
                    }],
                ),
            ]),
            jiff::tz::TimeZone::UTC,
        ),
        ..ReportFilter::default()
    };
    let cols = std::collections::HashSet::from(["closedate".to_string()]);
    let mut sql = "SELECT coin FROM orders_rep r WHERE 1=1".to_string();
    let mut params: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
    super::append_row_scope(&mut sql, &mut params, &filter, &cols);
    let refs = params
        .iter()
        .map(|param| param.as_ref())
        .collect::<Vec<_>>();
    let coins = conn
        .prepare(&sql)
        .expect("prepare coarse-range row predicate")
        .query_map(refs.as_slice(), |row| row.get::<_, String>(0))
        .expect("execute coarse-range row predicate")
        .collect::<rusqlite::Result<std::collections::BTreeSet<_>>>()
        .expect("read coarse-range row names");

    assert_eq!(
        coins,
        std::collections::BTreeSet::from([
            "AHEAD-CLOSED".to_string(),
            "AHEAD-OPEN".to_string(),
            "BEHIND-CLOSED".to_string(),
            "BEHIND-OPEN".to_string(),
        ]),
        "the coarse range narrows only closed rows; every current core's open row must bypass it"
    );
}

/// `db/report_read/scope.rs::append_row_scope` -- spelling the close date inside an offset-group
/// disjunction as a plain column lets SQLite fold every branch's `closedate > 0` into one derived
/// term and seek the index from 0 instead of from the window: an owner read of a future window,
/// bounded or open-ended, then steps through every closed row of the replica's history. The rows
/// it admits must not change: a TEXT, NULL or zero close date stays out, a REAL one stays in.
#[test]
fn offset_disjunction_seeks_the_index_from_the_window_not_from_zero() {
    const MEASURED_CORE: u64 = 71;
    const HISTORY: i64 = 5_000;
    let conn = Connection::open_in_memory().expect("open coarse-seek fixture");
    // `closedate` is untyped so a numeric-looking TEXT keeps its type (an INTEGER column's
    // affinity would turn it back into a number on the way in).
    conn.execute_batch(
        "CREATE TABLE orders_rep (core_uid INTEGER NOT NULL, newrecid INTEGER NOT NULL,
                                  closedate);
         CREATE INDEX idx_rep_closedate ON orders_rep(closedate);
         CREATE INDEX idx_rep_core_close ON orders_rep(core_uid, closedate);",
    )
    .expect("create coarse-seek fixture");
    let mut insert = conn
        .prepare("INSERT INTO orders_rep VALUES (?1, ?2, ?3)")
        .expect("prepare history insert");
    for rec in 1..=HISTORY {
        let core = if rec % 2 == 0 { MEASURED_CORE } else { 72 };
        insert
            .execute(params![core as i64, rec, 1_000_000 + rec])
            .expect("insert closed history row");
    }
    drop(insert);
    // Inside the window: one REAL close (admitted) beside a numeric TEXT close and a NULL, both
    // of which the `typeof` test reads as still open.
    conn.execute_batch(
        "INSERT INTO orders_rep VALUES (72, 90001, 9000000100.5);
         INSERT INTO orders_rep VALUES (72, 90002, NULL);
         UPDATE orders_rep SET closedate = CAST(9000000200 AS TEXT) WHERE newrecid = 3;",
    )
    .expect("seed the in-window rows");
    let axis = crate::db::ReportAxis::from_measured(
        std::collections::HashMap::from([(
            MEASURED_CORE,
            vec![crate::db::OffsetSegment {
                from_utc: 0,
                offset_secs: 3_600,
            }],
        )]),
        jiff::tz::TimeZone::UTC,
    );
    // An unbounded (owner) read with one measured core: its branch plus the catch-all is the
    // two-group disjunction, factored under the coarse range when both ends are bounded.
    for (label, date_to) in [("bounded", Some(9_000_086_399)), ("open-ended", None)] {
        let filter = ReportFilter {
            date_from: Some(9_000_000_000),
            date_to,
            rows: RowScope::Closed,
            axis: axis.clone(),
            ..ReportFilter::default()
        };
        let cols = std::collections::HashSet::from(["closedate".to_string()]);
        let mut sql = "SELECT COUNT(*) FROM orders_rep r WHERE 1=1".to_string();
        let mut params: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
        super::append_row_scope(&mut sql, &mut params, &filter, &cols);
        assert!(
            sql.contains(") OR ("),
            "{label}: the fixture must reach the two-branch shape: {sql}"
        );
        let refs = params
            .iter()
            .map(|param| param.as_ref())
            .collect::<Vec<_>>();
        let mut stmt = conn.prepare(&sql).expect("prepare disjunction predicate");
        let count: i64 = stmt
            .query_row(refs.as_slice(), |row| row.get(0))
            .expect("count the window");
        let steps = stmt.get_status(rusqlite::StatementStatus::VmStep);

        assert_eq!(
            count, 1,
            "{label}: only the REAL close lies inside the window"
        );
        assert!(
            (steps as i64) < HISTORY,
            "{label}: the window must not walk the {HISTORY}-row history ({steps} VM steps)"
        );
    }
}

/// `report_read/scope.rs::append_row_scope` -- when every core in scope shares ONE measured offset, the
/// per-group predicate must collapse to the same single branch an unmeasured (identity) fleet
/// produces, and each core's window bound must still be shifted by exactly that shared offset. A
/// forgotten per-core shift, or a shift applied to only one core of the collapsed group, would
/// silently admit or drop rows exactly at the boundary.
#[test]
fn same_offset_group_shifts_every_cores_window_bound_identically() {
    const CORE_A: u64 = 51;
    const CORE_B: u64 = 52;
    const SHARED_OFFSET: i32 = 3_600;
    const FROM: i64 = 1_700_000_000;
    const TO: i64 = 1_700_100_000;

    let conn = Connection::open_in_memory().expect("open same-offset fixture");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL, newrecid INTEGER NOT NULL, closedate INTEGER,
             basecurrency INTEGER, profitbtc REAL, coin TEXT
         );
         INSERT INTO orders_rep VALUES
             -- exactly on the shifted lower bound: must be INCLUDED
             (51, 1, 1_700_003_600, 1, 1.0, 'A-AT-FROM'),
             -- one second before the shifted lower bound: must be EXCLUDED
             (51, 2, 1_700_003_599, 1, 2.0, 'A-BEFORE-FROM'),
             -- exactly on the shifted upper bound: must be INCLUDED
             (52, 3, 1_700_103_600, 1, 3.0, 'B-AT-TO'),
             -- one second after the shifted upper bound: must be EXCLUDED
             (52, 4, 1_700_103_601, 1, 4.0, 'B-AFTER-TO');",
    )
    .expect("seed same-offset fixture");

    let axis = crate::db::ReportAxis::from_measured(
        std::collections::HashMap::from([
            (
                CORE_A,
                vec![crate::db::OffsetSegment {
                    from_utc: 0,
                    offset_secs: SHARED_OFFSET,
                }],
            ),
            (
                CORE_B,
                vec![crate::db::OffsetSegment {
                    from_utc: 0,
                    offset_secs: SHARED_OFFSET,
                }],
            ),
        ]),
        jiff::tz::TimeZone::UTC,
    );
    let filter = ReportFilter {
        core_uids: vec![CORE_A, CORE_B],
        date_from: Some(FROM),
        date_to: Some(TO),
        rows: RowScope::Closed,
        axis,
        ..ReportFilter::default()
    };

    let table = query_reports(&conn, &filter, "closedate", false, 100)
        .expect("query same-offset Report rows");
    let closedate_col = table
        .cols
        .iter()
        .position(|c| c == "closedate")
        .expect("closedate must be a projected column");

    let mut seen: Vec<(u64, i64)> = table
        .core_uids
        .iter()
        .copied()
        .zip(table.rows.iter().map(|row| match &row[closedate_col] {
            Value::Integer(closedate) => *closedate,
            other => panic!("expected an integer closedate, got {other:?}"),
        }))
        .collect();
    seen.sort_unstable();
    assert_eq!(
        seen,
        vec![(51, 1_700_003_600), (52, 1_700_103_600)],
        "both cores of the collapsed single-offset group must have their OWN window bound \
         shifted by the shared offset, admitting the boundary row and excluding the one just \
         past it on either side"
    );
}

/// `report_read/scope.rs::append_row_scope` -- the window bound must be shifted on the BOUND (via
/// `ReportAxis::shift_bound`), never on the stored COLUMN. Wrapping `r."closedate"` in a
/// conversion expression (e.g. `r."closedate" + ?`) would still be arithmetically correct, but it
/// stops SQLite from opening `idx_rep_core_close` on that comparison, turning the period filter
/// into a full scan of a half-million-row replica -- a correctness-preserving change that is a
/// severe performance regression, invisible to any test that only checks row OUTPUT.
///
/// This is therefore a SOURCE-TEXT assertion on the exact SQL fragment `append_row_scope` builds,
/// following the house pattern in `tests/valuation_never_routed_contract.rs`: it anchors on the
/// literal, unwrapped `r."closedate" >= ?` / `r."closedate" <= ?` comparisons, called directly
/// since `append_row_scope` is private to this module (an integration test could not reach it at
/// all).
#[test]
fn window_bound_stays_on_a_bare_unwrapped_closedate_column() {
    let mut sql = String::new();
    let mut params: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
    let cols = std::collections::HashSet::from(["closedate".to_string()]);
    let filter = ReportFilter {
        core_uids: vec![7],
        date_from: Some(100),
        date_to: Some(200),
        rows: RowScope::Closed,
        axis: crate::db::ReportAxis::from_measured(
            std::collections::HashMap::from([(
                7,
                vec![crate::db::OffsetSegment {
                    from_utc: 0,
                    offset_secs: 3_600,
                }],
            )]),
            jiff::tz::TimeZone::UTC,
        ),
        ..ReportFilter::default()
    };

    super::append_row_scope(&mut sql, &mut params, &filter, &cols);

    assert!(
        sql.contains("r.\"closedate\" >= ?") && sql.contains("r.\"closedate\" <= ?"),
        "the window predicate must compare the bare, unwrapped stored column so the replica's \
         index stays eligible; got: {sql}"
    );
    assert!(
        !sql.contains("closedate\" +") && !sql.contains("closedate\" -"),
        "the column itself must never be wrapped in an arithmetic conversion (a disjunction's          unary plus is not one: see `append_row_scope`); got: {sql}"
    );
}

/// An inverse-denominated row, a COIN-M liquidation, a missing reason and a source without the
/// reason column must all stay OUT of the summed money while still being counted, so the published
/// subtotal is dimensionally sound and its shortfall is recoverable. Widening the summed predicate
/// would mix incomparable quotes into one figure; dropping the reconstruction count would leave the
/// reader unable to tell a partial subtotal from the whole filter total.
/// The Mini App rate must also withhold these unsafe rows before the DTO multiplies entry legs.
#[test]
fn traded_volume_sums_only_provable_rows_and_publishes_its_shortfall() {
    let conn = Connection::open_in_memory().expect("open incomplete-volume fixture");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL, newrecid INTEGER NOT NULL, closedate INTEGER,
             basecurrency INTEGER, profitbtc REAL, spentbtc REAL, boughtq REAL,
             buyprice REAL, sellprice REAL, sellreason TEXT, coin TEXT, fname TEXT
         );
         INSERT INTO orders_rep VALUES
             (2, 1, 1700000000, 1, 1.0, 9.0, 2.0, 100.0, 110.0,
              'Sell Price', 'BTC', NULL),
             (2, 2, 1700000060, 1, 2.0, 8.0, 3.0, 80.0, 70.0,
              'LIQUIDATION', 'ETH_RP', NULL),
             (1, 3, 1700000120, 1, 3.0, 7.0, 5.0, 3000.0, 3100.0,
              'Sell Price', 'ETH_0927', 'Pump_USD-ETH_0927_x'),
             (1, 4, 1700000180, 1, 4.0, 6.0, 7.0, 2000.0, 2100.0,
              'Sell Price', NULL, NULL),
             (2, 6, 1700000300, 1, 6.0, 4.0, 2.0, 40.0, 50.0,
              NULL, 'SOL', NULL);
         CREATE TABLE closed_sell_reports (
             core_uid INTEGER NOT NULL, db_id INTEGER NOT NULL, closedate INTEGER,
             basecurrency INTEGER, profitbtc REAL, spentbtc REAL, boughtq REAL,
             buyprice REAL, sellprice REAL
         );
         INSERT INTO closed_sell_reports VALUES
             (3, 5, 1700000240, 1, 5.0, 5.0, 8.0, 10.0, 11.0);",
    )
    .expect("seed incomplete-volume rows");

    let mini = super::query_mini_trades(
        &conn,
        &ReportFilter {
            valuation: super::ValuationMode::Current,
            ..Default::default()
        },
        50,
    )
    .expect("read fail-closed Mini App entry rates");
    let rate_ix = mini
        .cols
        .iter()
        .position(|c| c == super::MINI_ENTRY_VOLUME_RATE_COLUMN)
        .unwrap();
    assert_eq!(mini.rows.len(), 6);
    for ((core, id), row) in mini.core_uids.iter().zip(&mini.rec_ids).zip(&mini.rows) {
        let ordinary = *core == 2 && *id == 1;
        assert_eq!(
            row[rate_ix],
            if ordinary {
                Value::Real(1.0)
            } else {
                Value::Null
            }
        );
    }

    let totals = query_totals(&conn, &ReportFilter::default())
        .expect("query incomplete volume")
        .quotes;
    assert_eq!(totals.orders, 6);
    assert_eq!(totals.traded_volume.eligible_orders, 6);
    assert_eq!(totals.traded_volume.reconstructed_orders, 1);
    assert_eq!(totals.traded_volume.usdt, None);
    let buckets = &totals.traded_volume.totals;
    assert_eq!(
        buckets.len(),
        2,
        "the USD-quoted inverse contract keeps a bucket of its own, got {buckets:?}"
    );
    assert_eq!(buckets[0].orders, 1);
    assert_eq!(
        buckets[0].reconstructed, 0,
        "the inverse contract's USD prices never reconstruct against its own money"
    );
    assert_eq!(buckets[0].amount, 0.0);
    assert_eq!(buckets[1].currency.ticker(), "USDT");
    assert_eq!(buckets[1].orders, 5);
    assert_eq!(
        buckets[1].reconstructed, 1,
        "the liquidation, the reasonless row and the reasonless source all stay out"
    );
    assert_eq!(
        buckets[1].amount, 420.0,
        "only the one ordinary same-quote row contributes: 2 * 100 entry plus 2 * 110 exit"
    );
}

/// A liquidation on an ordinary linear market is a real trade: the core books its position size
/// and one price for both legs, so the notional rebuilds exactly like any other closed row. One
/// such row in the period used to withhold the WHOLE volume ("no estimate" for every trade beside
/// it). A nameless liquidation of a COIN-M contract shape still cannot rebuild — its quantity
/// counts contracts, so quantity × price reads millions — and keeps the volume incomplete.
#[test]
fn traded_volume_counts_a_linear_liquidation_and_withholds_a_coin_m_one() {
    let conn = Connection::open_in_memory().expect("open liquidation-volume fixture");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL, newrecid INTEGER NOT NULL, closedate INTEGER,
             basecurrency INTEGER, profitbtc REAL, spentbtc REAL, boughtq REAL,
             buyprice REAL, sellprice REAL, sellreason TEXT, coin TEXT, fname TEXT
         );
         INSERT INTO orders_rep VALUES
             (2, 1, 1700000000, 1, 1.0, 9.0, 2.0, 100.0, 110.0,
              'Sell Price', 'BTC', 'Pump_USDT-BTC_x'),
             (2, 2, 1700000060, 1, -21.0, 21.0, 3000.0, 0.035, 0.035,
              'LIQUIDATION', 'BERA', NULL);",
    )
    .expect("seed linear liquidation rows");
    let filter = ReportFilter {
        valuation: super::ValuationMode::Current,
        ..Default::default()
    };

    let volume = query_totals(&conn, &filter)
        .expect("query volume with a linear liquidation")
        .quotes
        .traded_volume;
    assert_eq!(volume.eligible_orders, 2);
    assert_eq!(
        volume.reconstructed_orders, 2,
        "the linear liquidation rebuilds like any closed trade"
    );
    let expected = 2.0 * 100.0 + 2.0 * 110.0 + 2.0 * 3000.0 * 0.035;
    assert_eq!(volume.totals.len(), 1);
    assert!((volume.totals[0].amount - expected).abs() < 1e-9);
    assert!(
        volume
            .usdt
            .is_some_and(|usdt| (usdt - expected).abs() < 1e-9),
        "a USDT scope with a liquidation publishes its whole volume, got {:?}",
        volume.usdt
    );

    conn.execute_batch(
        "INSERT INTO orders_rep VALUES
             (2, 3, 1700000120, 1, -0.00001, 0.00001, 25.0, 52403.5, 52403.5,
              'LIQUIDATION', 'BTC_RP', NULL);",
    )
    .expect("seed a COIN-M liquidation");
    let volume = query_totals(&conn, &filter)
        .expect("query volume with a COIN-M liquidation")
        .quotes
        .traded_volume;
    assert_eq!(volume.eligible_orders, 3);
    assert_eq!(
        volume.reconstructed_orders, 2,
        "a nameless liquidation of a COIN-M contract shape never rebuilds from contracts × price"
    );
    assert_eq!(volume.usdt, None);
}

/// Build two typed cores with the same signed strategy id plus an unidentifiable legacy row.
///
/// Returns:
///     An in-memory report database with strategy metadata and attribution edge cases.
fn strategy_fixture() -> Connection {
    let conn = Connection::open_in_memory().expect("open in-memory report database");
    super::super::init_db(&conn).expect("initialize report database");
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
             (1, 'CORE-A', 1, 100, 10.0, 'WRONG-CORE', -7, 0, 0, 0, '', '', 1),
             (2, 'CORE-B', 1, 200, 20.0, 'EXPECTED', -7, 0, 0, 0, '', '', 1),
             (2, 'CORE-B', 2, 300, 30.0, 'WRONG-STRATEGY', 8, 0, 0, 0, '', '', 1),
             (2, 'CORE-B', 3, 250, -5.0, 'ATTRIBUTED', 0, 0, 0, 0,
              'LIQUIDATION', 'EMA_01 ( Kind )', 1),
             (2, 'CORE-B', 4, 0, 90.0, 'UNDATED', -7, 0, 0, 0, '', '', 1),
             (2, 'CORE-B', 5, 350, -9.0, 'ONLY-ATTRIBUTED', 0, 0, 0, 0,
              'LIQUIDATION', 'ONLY-LIQ ( Kind )', 1),
             (2, 'CORE-B', 6, 360, 6.0, 'NULL-MANUAL', NULL, 0, 0, 0, '', '', 1),
             (2, 'CORE-B', 101, 220, 1.0, 'MATCH', 101, 0, 0, 0, '', '', 1),
             (3, 'CORE-C', 102, 220, 1.0, 'MATCH', 102, 0, 0, 0, '', '', 1),
             (2, 'CORE-B', 103, 189, 1.0, 'MATCH', 103, 0, 0, 0, '', '', 1),
             (2, 'CORE-B', 104, 311, 1.0, 'MATCH', 104, 0, 0, 0, '', '', 1),
             (2, 'CORE-B', 105, 220, 1.0, 'OTHER', 105, 0, 0, 0, '', '', 1),
             (2, 'CORE-B', 106, 220, 1.0, 'MATCH', 106, 0, 1, 0, '', '', 1),
             (2, 'CORE-B', 107, 220, 1.0, 'MATCH', 107, 0, 0, 1, '', '', 1),
             (2, 'CORE-B', 108, 220, 1.0, 'MATCH', 108, 1, 0, 0, '', '', 1),
             (2, 'CORE-B', 109, 0, 1.0, 'OPEN-MATCH', 109, 0, 0, 0, '', '', 1),
             (2, 'CORE-B', 110, 220, 11.0, 'MASK-LOWER', 110, 0, 0, 0, '', '', 1),
             (2, 'CORE-B', 111, 220, 12.0, 'MASK-UNDER', 111, 0, 0, 0, '', '', 1),
             (2, 'CORE-B', 112, 220, 13.0, 'MASK-PERCENT', 112, 0, 0, 0, '', '', 1),
             (2, 'CORE-B', 113, 220, 14.0, 'MASK-SLASH', 113, 0, 0, 0, '', '', 1),
             (2, 'CORE-B', 114, 220, 15.0, 'MASK-NO-UNDER', 114, 0, 0, 0, '', '', 1),
             (2, 'CORE-B', 116, 220, 17.0, 'MASK-UNICODE', 116, 0, 0, 0, '', '', 1),
             (2, 'CORE-B', 117, 220, 18.0, 'MASK-FULL-FOLD', 117, 0, 0, 0, '', '', 1),
             (1, 'CORE-A', 115, 220, 16.0, 'MASK-WRONG-CORE', 115, 0, 0, 0, '', '', 1);
         CREATE TABLE closed_sell_reports (
             core_uid INTEGER NOT NULL,
             core_name TEXT NOT NULL,
             db_id INTEGER NOT NULL,
             closedate INTEGER,
             profitbtc REAL,
             coin TEXT,
             updated_ms INTEGER
         );
         INSERT INTO closed_sell_reports
             (core_uid, core_name, db_id, closedate, profitbtc, coin, updated_ms)
         VALUES (2, 'CORE-B', 99, 400, 40.0, 'NO-STRATEGY-COLUMN', 400);
         ATTACH DATABASE ':memory:' AS strat;
         CREATE TABLE strat.strategies (
             core_uid INTEGER NOT NULL,
             strategy_id INTEGER NOT NULL,
             name TEXT NOT NULL,
             deleted INTEGER NOT NULL
         );
         INSERT INTO strat.strategies (core_uid, strategy_id, name, deleted)
         VALUES (2, -7, 'EMA_01', 0),
                (2, -9, 'ONLY-LIQ', 0),
                (2, 110, 'ema_03', 0),
                (2, 111, 'EMA_04', 0),
                (2, 112, 'EMA%05', 0),
                (2, 113, 'EMA\05', 0),
                (2, 114, 'EMAX01', 0),
                (2, 116, 'ЕМА_РУС', 0),
                (2, 117, 'STRASSE_PLAN', 0),
                (1, 115, 'EMA_07', 0);"#,
    )
    .expect("create exact-strategy fixture");
    super::super::test_support::rep_init(&conn);
    conn
}

/// Removing the `core_uid` predicate from `report_read:build_where` must expose
/// `WRONG-CORE`, while treating a source without `strategyid` as a match must expose
/// `NO-STRATEGY-COLUMN`; replacing the effective id with raw `strategyid` must also drop
/// `ATTRIBUTED`; dropping the positive-close constraint must expose `UNDATED`, and raw selector
/// discovery must omit `ONLY-LIQ`. Those edits make Report disagree with the Analytics row.
///
/// Returns:
///     Nothing; exact rows, totals, attribution, and selector discovery are asserted.
#[test]
fn exact_strategy_filters_rows_totals_and_unidentifiable_sources() {
    let conn = strategy_fixture();
    let filter = ReportFilter {
        strategies: Some(vec![ReportStrategyKey {
            core_uid: 2,
            strategy_id: -7,
        }]),
        rows: RowScope::Closed,
        ..ReportFilter::default()
    };

    let table =
        query_reports(&conn, &filter, "closedate", false, 100).expect("query filtered reports");
    let coin = table
        .cols
        .iter()
        .position(|column| column == "coin")
        .expect("coin column");

    assert_eq!(table.core_uids, vec![2, 2]);
    assert_eq!(table.rows.len(), 2);
    assert_eq!(table.rows[0][coin], Value::Text("EXPECTED".to_string()));
    assert_eq!(table.rows[1][coin], Value::Text("ATTRIBUTED".to_string()));
    let totals = query_totals(&conn, &filter)
        .expect("query filtered totals")
        .quotes;
    assert_eq!(totals.orders, 2);
    assert_eq!(totals.unknown_orders, 0);
    assert_eq!(totals.totals.len(), 1);
    assert_eq!(totals.totals[0].currency.ticker(), "USDT");
    assert_eq!(totals.totals[0].profit, 15.0);
    assert_eq!(totals.totals[0].orders, 2);
    let choice = distinct_strategies(&conn, &ReportFilter::default())
        .expect("load strategy choices")
        .into_iter()
        .find(|strategy| strategy.key == filter.strategies.as_ref().expect("exact filter")[0])
        .expect("selected strategy choice");
    assert_eq!(choice.name, "EMA_01");
    assert!(
        distinct_strategies(&conn, &ReportFilter::default())
            .expect("load attributed-only strategy choice")
            .iter()
            .any(|strategy| {
                strategy.key
                    == ReportStrategyKey {
                        core_uid: 2,
                        strategy_id: -9,
                    }
                    && strategy.name == "ONLY-LIQ"
            }),
        "an attribution-only owner must be selectable"
    );

    let manual = ReportFilter {
        strategies: Some(vec![ReportStrategyKey {
            core_uid: 2,
            strategy_id: 0,
        }]),
        rows: RowScope::Closed,
        ..ReportFilter::default()
    };
    let manual_rows =
        query_reports(&conn, &manual, "closedate", false, 100).expect("query manual reports");
    let manual_coin = manual_rows
        .cols
        .iter()
        .position(|column| column == "coin")
        .expect("manual coin column");
    assert_eq!(manual_rows.rows.len(), 1);
    assert_eq!(
        manual_rows.rows[0][manual_coin],
        Value::Text("NULL-MANUAL".to_string())
    );
}

/// `report_read::append_strategy_name_mask` must keep user text literal, case-insensitive, and
/// scoped to the current core plus effective strategy id. The mask is resolved once per read
/// through `strategy_query` into literal `(core, strategy ids)` groups, never a per-row subquery.
///
/// Plausible breakages: a resolver that treats `_` or `%` as wildcards;
/// dropping Unicode-aware folding loses lower-case or non-ASCII strategy names; matching raw
/// `strategyid` loses attributed
/// liquidations; dropping `core_uid` includes a same-pattern strategy from another core; treating
/// missing strategy metadata as implicit All exposes unrelated rows; and leaving the mask in
/// `distinct_strategies` makes the exact picker self-lock to the typed mask.
///
/// Consequence: Auto Report rows, totals, export, and its exact strategy picker disagree about
/// which trades `EMA_` represents.
#[test]
fn strategy_name_mask_is_literal_scoped_and_shared_by_rows_totals() {
    let conn = strategy_fixture();
    let coins = |filter: &ReportFilter| {
        let table = query_reports(&conn, filter, "closedate", false, 100)
            .expect("query strategy-name mask");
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
                value => panic!("expected coin text, got {value:?}"),
            })
            .collect::<std::collections::BTreeSet<_>>()
    };
    let filter = ReportFilter {
        core_uids: vec![2],
        rows: RowScope::Closed,
        strategy_name_mask: " eMa_ ".to_string(),
        ..ReportFilter::default()
    };

    assert_eq!(
        coins(&filter),
        std::collections::BTreeSet::from([
            "ATTRIBUTED".to_string(),
            "EXPECTED".to_string(),
            "MASK-LOWER".to_string(),
            "MASK-UNDER".to_string(),
        ])
    );
    let totals = query_totals(&conn, &filter)
        .expect("query masked totals")
        .quotes;
    assert_eq!(totals.orders, 4);
    assert_eq!(totals.totals.len(), 1);
    assert_eq!(totals.totals[0].profit, 38.0);

    let exact_and_mask = ReportFilter {
        strategies: Some(vec![
            ReportStrategyKey {
                core_uid: 2,
                strategy_id: -7,
            },
            ReportStrategyKey {
                core_uid: 2,
                strategy_id: 8,
            },
        ]),
        ..filter.clone()
    };
    assert_eq!(
        coins(&exact_and_mask),
        std::collections::BTreeSet::from(["ATTRIBUTED".to_string(), "EXPECTED".to_string(),])
    );

    for (mask, expected) in [("%", "MASK-PERCENT"), ("\\", "MASK-SLASH")] {
        let special = ReportFilter {
            strategy_name_mask: mask.to_string(),
            ..filter.clone()
        };
        assert_eq!(
            coins(&special),
            std::collections::BTreeSet::from([expected.to_string()]),
            "{mask:?} must remain a literal substring"
        );
    }

    let unicode = ReportFilter {
        strategy_name_mask: "ема_".to_string(),
        ..filter.clone()
    };
    assert_eq!(
        coins(&unicode),
        std::collections::BTreeSet::from(["MASK-UNICODE".to_string()]),
        "strategy-name case folding must not stop at ASCII"
    );

    let full_fold = ReportFilter {
        strategy_name_mask: "straße_".to_string(),
        ..filter.clone()
    };
    assert_eq!(
        coins(&full_fold),
        std::collections::BTreeSet::from(["MASK-FULL-FOLD".to_string()]),
        "full case folding must match multi-character Unicode equivalents"
    );

    let blank = ReportFilter {
        strategy_name_mask: " \t ".to_string(),
        ..filter.clone()
    };
    let no_mask = ReportFilter {
        strategy_name_mask: String::new(),
        ..filter.clone()
    };
    assert_eq!(coins(&blank), coins(&no_mask));

    let catalog = distinct_strategies(&conn, &filter).expect("load mask-independent catalog");
    assert!(catalog.iter().any(|strategy| {
        strategy.key
            == ReportStrategyKey {
                core_uid: 2,
                strategy_id: 8,
            }
    }));

    let no_metadata = Connection::open_in_memory().expect("open report database without names");
    super::super::init_db(&no_metadata).expect("initialize report metadata");
    no_metadata
        .execute_batch(
            "CREATE TABLE orders_rep (
                 core_uid INTEGER NOT NULL,
                 core_name TEXT NOT NULL,
                 newrecid INTEGER NOT NULL,
                 closedate INTEGER,
                 profitbtc REAL,
                 strategyid INTEGER,
                 basecurrency INTEGER,
                 PRIMARY KEY (core_uid, newrecid)
             );
             INSERT INTO orders_rep VALUES (2, 'CORE-B', 1, 100, 99.0, 7, 1);",
        )
        .expect("seed report without strategy metadata");
    assert!(
        query_reports(&no_metadata, &filter, "closedate", false, 100)
            .expect("a name mask without metadata must stay a valid empty query")
            .rows
            .is_empty(),
        "missing strategy metadata must not broaden a non-empty mask"
    );
}

/// Removing `build_where` from `report_read:distinct_strategies` must expose one of the core,
/// date, coin, side, emulator, or deleted decoys. Applying `filter.strategies` there instead must
/// hide strategy 101, even though it matches every non-strategy predicate. Ignoring the filter's
/// [`RowScope`] must expose the open strategy 109.
///
/// Returns:
///     Nothing; exact catalog identities are asserted from independent fixture literals.
#[test]
fn strategy_choices_follow_report_scope_without_self_filtering() {
    let conn = strategy_fixture();
    let scoped = ReportFilter {
        core_uids: vec![2],
        date_from: Some(190),
        date_to: Some(310),
        coin: " match ".to_string(),
        exact_coins: None,
        side: SideFilter::Long,
        emulator: Some(false),
        deleted_only: false,
        rows: RowScope::Closed,
        axis: crate::db::ReportAxis::identity_core_local(),
        strategies: Some(vec![ReportStrategyKey {
            core_uid: 2,
            strategy_id: -7,
        }]),
        strategy_name_mask: "ignored-catalog-mask".to_string(),
        valuation: Default::default(),
        ..Default::default()
    };
    let keys = distinct_strategies(&conn, &scoped)
        .expect("load scoped strategy choices")
        .into_iter()
        .map(|strategy| (strategy.key.core_uid, strategy.key.strategy_id))
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(keys, std::collections::BTreeSet::from([(2, 101)]));

    let deleted = ReportFilter {
        deleted_only: true,
        strategies: None,
        ..scoped.clone()
    };
    let deleted_keys = distinct_strategies(&conn, &deleted)
        .expect("load deleted strategy choices")
        .into_iter()
        .map(|strategy| (strategy.key.core_uid, strategy.key.strategy_id))
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(deleted_keys, std::collections::BTreeSet::from([(2, 108)]));

    let open = ReportFilter {
        core_uids: vec![2],
        coin: "OPEN-MATCH".to_string(),
        rows: RowScope::ClosedAndOpen,
        ..ReportFilter::default()
    };
    let open_keys = distinct_strategies(&conn, &open)
        .expect("load open strategy choice")
        .into_iter()
        .map(|strategy| (strategy.key.core_uid, strategy.key.strategy_id))
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(open_keys, std::collections::BTreeSet::from([(2, 109)]));
    assert!(
        distinct_strategies(
            &conn,
            &ReportFilter {
                rows: RowScope::Closed,
                ..open
            },
        )
        .expect("load closed-only strategy choices")
        .is_empty()
    );
}

/// Replacing the grouped exact-key predicate with only its first key must lose one selected row,
/// while treating `Some(vec![])` as implicit All must expose every fixture row. Either regression
/// makes checkbox state disagree with rows, totals, and export.
///
/// Returns:
///     Nothing; multiple and empty explicit filter semantics are asserted.
#[test]
fn multiple_and_explicit_empty_strategy_filters_remain_exact() {
    let conn = strategy_fixture();
    let multiple = ReportFilter {
        strategies: Some(vec![
            ReportStrategyKey {
                core_uid: 1,
                strategy_id: -7,
            },
            ReportStrategyKey {
                core_uid: 2,
                strategy_id: 8,
            },
        ]),
        rows: RowScope::Closed,
        ..ReportFilter::default()
    };

    let table = query_reports(&conn, &multiple, "closedate", false, 100)
        .expect("query multiple strategies");
    let coin = table
        .cols
        .iter()
        .position(|column| column == "coin")
        .expect("coin column");
    let coins = table
        .rows
        .iter()
        .map(|row| row[coin].clone())
        .collect::<Vec<_>>();
    assert_eq!(
        coins,
        vec![
            Value::Text("WRONG-CORE".to_string()),
            Value::Text("WRONG-STRATEGY".to_string()),
        ]
    );
    let totals = query_totals(&conn, &multiple)
        .expect("query multiple-strategy totals")
        .quotes;
    assert_eq!(totals.orders, 2);
    assert_eq!(totals.unknown_orders, 0);
    assert_eq!(totals.totals.len(), 1);
    assert_eq!(totals.totals[0].currency.ticker(), "USDT");
    assert_eq!(totals.totals[0].profit, 40.0);
    assert_eq!(totals.totals[0].orders, 2);

    let empty = ReportFilter {
        strategies: Some(Vec::new()),
        ..ReportFilter::default()
    };
    assert!(
        query_reports(&conn, &empty, "closedate", false, 100)
            .expect("query explicit empty strategy set")
            .rows
            .is_empty()
    );
    let empty_totals = query_totals(&conn, &empty)
        .expect("query explicit empty totals")
        .quotes;
    assert_eq!(empty_totals.orders, 0);
    assert!(empty_totals.totals.is_empty());
}

/// Returning early from `report_read:append_strategy_filter` for a multi-key complete selector
/// universe must expose `NO-STRATEGY-COLUMN`, a legacy source with no checkbox identity.
///
/// Returns:
///     Nothing; a complete explicit selector universe remains an exact database predicate.
#[test]
fn complete_explicit_strategy_universe_excludes_unidentifiable_sources() {
    let conn = strategy_fixture();
    let complete = ReportFilter {
        strategies: Some(
            distinct_strategies(&conn, &ReportFilter::default())
                .expect("load complete identifiable strategy universe")
                .into_iter()
                .map(|strategy| strategy.key)
                .collect(),
        ),
        rows: RowScope::Closed,
        ..ReportFilter::default()
    };
    let table = query_reports(&conn, &complete, "closedate", false, 100)
        .expect("query complete explicit strategy universe");
    let coin = table
        .cols
        .iter()
        .position(|column| column == "coin")
        .expect("complete-filter coin column");

    assert!(
        table
            .rows
            .iter()
            .all(|row| row[coin] != Value::Text("NO-STRATEGY-COLUMN".to_string())),
        "a complete explicit checkbox set must still exclude sources without strategy identity"
    );
}

/// Per-trade Profit % is derived safely and sorted before each source's top-N truncation.
///
/// Breakage this pins: ordering the source by raw `profitbtc` or deriving the percentage only
/// after `query_reports` applies its source-local LIMIT. The returned top trade would then be the
/// larger quote-denominated profit instead of the larger return on spent capital.
#[test]
fn profit_percent_is_derived_and_source_sorted_before_limit() {
    let conn = Connection::open_in_memory().expect("open report database");
    super::super::init_db(&conn).expect("initialize report database");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL,
             core_name TEXT NOT NULL,
             newrecid INTEGER NOT NULL,
             closedate INTEGER,
             profitbtc REAL,
             spentbtc REAL,
             PRIMARY KEY (core_uid, newrecid)
         );
         INSERT INTO orders_rep VALUES
             (1, 'CORE-A', 1, 100, 20.0, 2000.0),
             (1, 'CORE-A', 2, 200, 10.0, 100.0),
             (1, 'CORE-A', 3, 300, -5.0, 0.0);",
    )
    .expect("seed report rows");
    super::super::test_support::rep_init(&conn);

    let table = query_reports(
        &conn,
        &ReportFilter::default(),
        super::PROFIT_PERCENT_COLUMN,
        true,
        2,
    )
    .expect("query by Profit percent");
    let percent = table
        .cols
        .iter()
        .position(|column| column == super::PROFIT_PERCENT_COLUMN)
        .expect("synthetic Profit percent column");
    let record = table
        .cols
        .iter()
        .position(|column| column == "id")
        .unwrap_or_else(|| {
            table
                .cols
                .iter()
                .position(|column| column == "closedate")
                .expect("stable row identity")
        });

    assert_eq!(table.rows[0][percent], Value::Real(10.0));
    assert_eq!(table.rows[1][percent], Value::Real(1.0));
    assert_eq!(table.rows[0][record], Value::Integer(200));
    assert!(table.rows.iter().all(|row| row[percent] != Value::Null));
}

/// ProfitAbs divides the settled Profit % by leverage and stays undefined without positive spend
/// or a nonzero leverage.
///
/// Breakage: dividing by raw `lev` without `NULLIF` returns no row for zero leverage on some SQL
/// formulations or invents an infinite value on others; using raw rather than settled money also
/// makes the two adjacent percentages disagree on liquidation rows.
#[test]
fn profit_abs_is_profit_percent_divided_by_leverage() {
    let conn = Connection::open_in_memory().expect("open ProfitAbs fixture");
    super::super::init_db(&conn).expect("initialize report database");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL, core_name TEXT NOT NULL, newrecid INTEGER NOT NULL,
             closedate INTEGER, profitbtc REAL, spentbtc REAL, lev REAL,
             PRIMARY KEY (core_uid, newrecid)
         );
         INSERT INTO orders_rep VALUES
             (1, 'CORE-A', 1, 100, 20.0, 200.0, 2.0),
             (1, 'CORE-A', 2, 200, 20.0, 200.0, 0.0),
             (1, 'CORE-A', 3, 300, 20.0, 200.0, NULL),
             (1, 'CORE-A', 4, 400, 20.0, 0.0, 2.0);",
    )
    .expect("seed ProfitAbs rows");
    super::super::test_support::rep_init(&conn);

    let table = query_reports(&conn, &ReportFilter::default(), "closedate", false, 100)
        .expect("read ProfitAbs rows");
    assert_eq!(table.rec_ids, vec![1, 2, 3, 4]);
    assert_eq!(number(&table, 0, super::PROFIT_PERCENT_COLUMN), Some(10.0));
    assert_eq!(number(&table, 0, super::PROFIT_ABS_COLUMN), Some(10.0));
    for row in 1..4 {
        assert_eq!(
            cell(&table, row, super::PROFIT_ABS_COLUMN),
            &Value::Null,
            "row {} has no defined ProfitAbs",
            table.rec_ids[row]
        );
    }
}

/// A notional-basis core's ProfitAbs is the unleveraged return.
///
/// Fixture: a 10x long, 10 contracts at 10.0 = 100 USDT notional, `spentbtc` = 100 (the full
/// notional, as `analytics/basis.rs` documents for Binance/Gate/Hyperliquid cores), profit 1 USDT.
/// Hand computation: profit without leverage = 1 / 100 = 1 %; MoonBot's ProfitAbs is "profit or
/// loss as a percentage, excluding leverage" -> 1.0.
///
/// Breakage: dividing by leverage on every core, which removes it twice where `spentbtc` is
/// already the notional and shows 0.1.
#[test]
fn profit_abs_on_a_notional_core_is_not_divided_by_leverage() {
    let conn = Connection::open_in_memory().expect("open fixture");
    super::super::init_db(&conn).expect("initialize report database");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL, core_name TEXT NOT NULL, newrecid INTEGER NOT NULL,
             closedate INTEGER, profitbtc REAL, spentbtc REAL, lev REAL,
             boughtq REAL, buyprice REAL,
             PRIMARY KEY (core_uid, newrecid)
         );
         INSERT INTO orders_rep VALUES (1, 'CORE-A', 1, 100, 1.0, 100.0, 10.0, 10.0, 10.0);",
    )
    .expect("seed");
    super::super::test_support::rep_init(&conn);
    let table =
        query_reports(&conn, &ReportFilter::default(), "closedate", false, 100).expect("read");
    assert_eq!(number(&table, 0, super::PROFIT_PERCENT_COLUMN), Some(1.0));
    assert_eq!(number(&table, 0, super::PROFIT_ABS_COLUMN), Some(1.0));
}

/// A margin-basis core's ProfitAbs removes the leverage its `spentbtc` carries.
///
/// Fixture: the same 10x long, 100 USDT notional, but the core writes the MARGIN it posted,
/// `spentbtc` = 10 (notional / leverage, the Bybit case `analytics/basis.rs` documents), profit
/// 1 USDT. Hand computation: 1 / 100 = 1 % without leverage, while Profit % is 1 / 10 = 10 %.
///
/// Breakage: never dividing by leverage, which shows the leveraged 10.0 on margin cores.
#[test]
fn profit_abs_on_a_margin_core_removes_leverage() {
    let conn = Connection::open_in_memory().expect("open fixture");
    super::super::init_db(&conn).expect("initialize report database");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL, core_name TEXT NOT NULL, newrecid INTEGER NOT NULL,
             closedate INTEGER, profitbtc REAL, spentbtc REAL, lev REAL,
             boughtq REAL, buyprice REAL,
             PRIMARY KEY (core_uid, newrecid)
         );
         INSERT INTO orders_rep VALUES (1, 'CORE-A', 1, 100, 1.0, 10.0, 10.0, 10.0, 10.0);",
    )
    .expect("seed");
    super::super::test_support::rep_init(&conn);
    let table =
        query_reports(&conn, &ReportFilter::default(), "closedate", false, 100).expect("read");
    assert_eq!(number(&table, 0, super::PROFIT_PERCENT_COLUMN), Some(10.0));
    assert_eq!(number(&table, 0, super::PROFIT_ABS_COLUMN), Some(1.0));
}

/// A legacy visibility preference gains Profit % once, while a current preference may hide it.
///
/// Breakage this pins: continuing to read only `report_visible`, which either leaves the new
/// column hidden forever or re-adds it after the user deliberately disables it.
#[test]
fn report_visibility_migrates_profit_percent_only_once() {
    let conn = Connection::open_in_memory().expect("open metadata database");
    super::super::init_db(&conn).expect("initialize metadata database");
    conn.execute(
        "INSERT INTO app_meta(key, value) VALUES ('report_visible', 'coin,profitbtc')",
        [],
    )
    .expect("seed legacy visibility");
    assert_eq!(
        super::super::load_visible(&conn).expect("migrated visibility"),
        vec![
            "coin",
            "profitbtc",
            super::PROFIT_PERCENT_COLUMN,
            super::VALUATION_PROFIT_COLUMN
        ],
        "the oldest key predates both later columns and must restore them in order"
    );

    super::super::save_visible(&conn, &["coin", "profitbtc"]);
    assert_eq!(
        super::super::load_visible(&conn).expect("current visibility"),
        vec!["coin", "profitbtc"],
        "the current key respects a deliberate hide"
    );
}

/// A `v2` set predates the USDT profit column, so reading one must restore it — exactly once, and
/// never again after the user has saved a set that deliberately omits it.
///
/// Breakage: shipping `valuation_profit_usdt` without adding a `report_visible_v3` step, so the
/// column is invisible to every user who has ever opened the Columns menu — the developer who
/// asked for it first among them. Or letting the migration key off column membership rather than
/// the schema key, which would re-add the column on every load and make hiding it impossible.
#[test]
fn report_visibility_restores_the_usdt_profit_column_from_a_v2_set() {
    let conn = Connection::open_in_memory().expect("open metadata database");
    super::super::init_db(&conn).expect("initialize metadata database");
    conn.execute(
        "INSERT INTO app_meta(key, value) VALUES ('report_visible_v2', 'coin,profitbtc,profitpct')",
        [],
    )
    .expect("seed a v2 visibility set");

    assert_eq!(
        super::super::load_visible(&conn).expect("migrated visibility"),
        vec![
            "coin",
            "profitbtc",
            super::PROFIT_PERCENT_COLUMN,
            super::VALUATION_PROFIT_COLUMN
        ]
    );

    super::super::save_visible(&conn, &["coin", "profitbtc"]);
    assert_eq!(
        super::super::load_visible(&conn).expect("current visibility"),
        vec!["coin", "profitbtc"],
        "a v3 set is authoritative, so hiding the new column sticks"
    );
}

/// Create a private directory for one per-row valuation fixture.
fn per_row_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "moonterminal-report-per-row-{tag}-{}-{}",
        std::process::id(),
        crate::util::now_unix_ms_i64()
    ));
    std::fs::create_dir_all(&dir).expect("create per-row fixture directory");
    dir
}

/// Seed a report replica with a prepared trade, an identity trade, an uncovered trade, and two
/// legacy trades whose natural order disagrees with their converted profit.
///
/// The typed table deliberately carries a `status` column: the valuation joins bring their own
/// `status`, `closedate` and `core_uid` into scope, so an unqualified projection would stop
/// compiling as SQL rather than merely returning the wrong number.
///
/// Returns:
///     Open report connection, before the derived cache is attached.
fn seed_per_row_report() -> Connection {
    let conn = Connection::open_in_memory().expect("open per-row report fixture");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL, core_name TEXT NOT NULL, newrecid INTEGER NOT NULL,
             closedate INTEGER, buydate INTEGER, profitbtc REAL, spentbtc REAL,
             basecurrency INTEGER, coin TEXT, status INTEGER,
             PRIMARY KEY (core_uid, newrecid)
         );
         INSERT INTO orders_rep VALUES
             (1, 'A', 1, 1700000000, 1699999700, 20.0, 100.0, 8, 'ETHUSDC', 3),
             (1, 'A', 2, 1700000060, 1699999760, 7.5, 50.0, 1, 'BTCUSDT', 3),
             (1, 'A', 3, 1700000120, 1699999820, -1.0, 10.0, 8, 'SOLUSDC', 3);
         CREATE TABLE closed_sell_reports (
             core_uid INTEGER NOT NULL, db_id INTEGER NOT NULL, closedate INTEGER,
             basecurrency INTEGER, profitbtc REAL, spentbtc REAL, coin TEXT
         );
         INSERT INTO closed_sell_reports VALUES
             (1, 2, 1700000700, 8, 2.0, 20.0, 'ADAUSDC'),
             (1, 1, 1700000600, 8, 400.0, 4000.0, 'XRPUSDC');",
    )
    .expect("seed per-row report sources");
    conn
}

/// Seed the derived cache matching [`seed_per_row_report`].
///
/// The rate is a deliberately unrealistic 0.5 USDT per USDC so every converted figure is exactly
/// half its native one — an arithmetic relation the test can check rather than a number it has to
/// take on trust.
///
/// Args:
///     path: Valuation store path inside the fixture directory.
///
/// Returns:
///     Open valuation store, so a caller may damage it.
fn seed_per_row_valuation(path: &std::path::Path) -> Connection {
    let store = super::super::valuation::open_store(path).expect("open per-row valuation fixture");
    store
        .execute_batch(
            "INSERT INTO trade_values (
                 source_kind, core_uid, row_id, algorithm_version, closedate, quote_ordinal,
                 profit_quote, spent_quote, rate_minute_utc, rate_usdt, profit_usdt, spent_usdt,
                 valued_at_ms
             ) VALUES
                 (0, 1, 1, 2, 1700000000, 8, 20.0, 100.0, 1699999980, 0.5, 10.0, 50.0, 1700000100000),
                 (1, 1, 1, 2, 1700000600, 8, 400.0, 4000.0, 1699999980, 0.5, 200.0, 2000.0, 1700000100000),
                 (1, 1, 2, 2, 1700000700, 8, 2.0, 20.0, 1699999980, 0.5, 1.0, 10.0, 1700000100000);
             INSERT INTO rates (
                 algorithm_version, quote_ordinal, minute_utc, resolved_minute_utc, rate_usdt,
                 price_basis, provider, symbol, orientation, candle_open_ms, candle_close_ms,
                 leg1_rate, leg2_provider, leg2_symbol, leg2_orientation, leg2_rate, fetched_at_ms
             ) VALUES (2, 8, 1699999980, 1700000100, 0.5, 1, 'binance', 'USDCBTC', 0,
                       1700000100000, 1700000159999, 0.00001,
                       'bybit', 'BTCUSDT', 0, 50000.0, 1700000200000);",
        )
        .expect("seed prepared values and their rate provenance");
    store
}

/// Attach a valuation store to a report connection under the reader-facing schema name.
fn attach_valuation(conn: &Connection, path: &std::path::Path) {
    let sql = format!(
        "ATTACH DATABASE '{}' AS {}",
        path.to_string_lossy()
            .replace('\\', "/")
            .replace('\'', "''"),
        super::super::valuation::SCHEMA,
    );
    conn.execute(&sql, []).expect("attach valuation fixture");
}

/// Read one report cell by runtime column name.
fn cell<'a>(table: &'a super::ReportTable, row: usize, column: &str) -> &'a Value {
    let index = table
        .cols
        .iter()
        .position(|name| name == column)
        .unwrap_or_else(|| panic!("column {column} is present in the runtime schema"));
    &table.rows[row][index]
}

/// Read one report cell as a number.
fn number(table: &super::ReportTable, row: usize, column: &str) -> Option<f64> {
    match cell(table, row, column) {
        Value::Real(value) => Some(*value),
        Value::Integer(value) => Some(*value as f64),
        _ => None,
    }
}

/// Read one report cell as text.
fn text(table: &super::ReportTable, row: usize, column: &str) -> Option<String> {
    match cell(table, row, column) {
        Value::Text(value) => Some(value.clone()),
        _ => None,
    }
}

/// A prepared row reports its converted profit, the rate that produced it, and where that rate
/// came from; an identity row answers from the trade itself; an unvalued row stays blank.
///
/// Breakage: reading provenance through an unresolved-search row instead of the ready-rate join
/// blanks the source column on every valued row. Breakage: dropping the identity arm from any of the three
/// expressions and treating a NULL provider as "not valued", which blanks that column for USDT
/// trades — the majority. Breakage: emitting the projection unqualified once the valuation joins
/// are in the `FROM`, which makes `status` ambiguous and fails the whole read. Breakage: handing
/// the row query the aggregate join set, which omits the `ra` provenance alias this projection
/// names.
#[test]
fn per_row_columns_report_converted_profit_and_rate_provenance() {
    let _health = super::super::valuation::test_health_guard();
    let dir = per_row_dir("values");
    let valuation_path = dir.join("valuation.sqlite");
    drop(seed_per_row_valuation(&valuation_path));

    let conn = seed_per_row_report();
    attach_valuation(&conn, &valuation_path);
    let table = query_reports(&conn, &ReportFilter::default(), "closedate", false, 100)
        .expect("read rows with the derived cache attached");

    let coins: Vec<Option<String>> = (0..table.rows.len())
        .map(|row| text(&table, row, "coin"))
        .collect();
    let row_of = |coin: &str| {
        coins
            .iter()
            .position(|name| name.as_deref() == Some(coin))
            .unwrap_or_else(|| panic!("fixture row {coin} is present"))
    };

    let prepared = row_of("ETHUSDC");
    let profit = number(&table, prepared, super::VALUATION_PROFIT_COLUMN)
        .expect("a prepared row carries a converted profit");
    let rate =
        number(&table, prepared, super::VALUATION_RATE_COLUMN).expect("and the rate applied to it");
    let native = number(&table, prepared, "profitbtc").expect("beside its native profit");
    assert_ne!(
        rate, 1.0,
        "a prepared row must report the CACHED rate; rate 1.0 would mean it fell into the \
         identity arm and the relation below would hold for the wrong reason"
    );
    assert_eq!(
        profit,
        native * rate,
        "the converted profit must be the native profit at the reported rate"
    );
    assert_eq!(
        text(&table, prepared, super::VALUATION_SOURCE_COLUMN).as_deref(),
        Some("binance USDCBTC -> bybit BTCUSDT +2m"),
        "provenance names both markets and the successor delay that produced the rate"
    );

    let identity = row_of("BTCUSDT");
    assert_eq!(
        number(&table, identity, super::VALUATION_PROFIT_COLUMN),
        number(&table, identity, "profitbtc"),
        "a USDT trade is already valued and needs no cached rate"
    );
    assert_eq!(
        number(&table, identity, super::VALUATION_RATE_COLUMN),
        Some(1.0)
    );
    assert_eq!(
        text(&table, identity, super::VALUATION_SOURCE_COLUMN).as_deref(),
        Some("identity")
    );

    let uncovered = row_of("SOLUSDC");
    for column in [
        super::VALUATION_PROFIT_COLUMN,
        super::VALUATION_RATE_COLUMN,
        super::VALUATION_SOURCE_COLUMN,
    ] {
        assert!(
            matches!(cell(&table, uncovered, column), Value::Null),
            "an unvalued row must stay blank in {column} rather than invent a figure"
        );
    }

    drop(conn);
    std::fs::remove_dir_all(&dir).expect("remove per-row fixture directory");
}

/// Sorting by a synthetic valuation column must return the true global maximum, not each source's
/// arbitrary first row.
///
/// Every physical source is truncated by `LIMIT` before the Rust merge, so a column that projects
/// but cannot sort degrades that source's `ORDER BY` to the constant `1` — silently, with no error.
/// The legacy fixture rows are stored in the opposite order to their converted profit precisely so
/// that the constant ordering picks the wrong one.
///
/// Breakage: adding a synthetic column to `source_select` and forgetting `source_sort_expression`,
/// which returns 10.0 (the typed source's best) as the global maximum instead of 200.0.
#[test]
fn sorting_by_converted_profit_crosses_both_physical_sources() {
    let _health = super::super::valuation::test_health_guard();
    let dir = per_row_dir("sort");
    let valuation_path = dir.join("valuation.sqlite");
    drop(seed_per_row_valuation(&valuation_path));

    let conn = seed_per_row_report();
    attach_valuation(&conn, &valuation_path);
    let table = query_reports(
        &conn,
        &ReportFilter::default(),
        super::VALUATION_PROFIT_COLUMN,
        true,
        1,
    )
    .expect("sort across both sources by converted profit");

    assert_eq!(table.rows.len(), 1);
    assert_eq!(
        number(&table, 0, super::VALUATION_PROFIT_COLUMN),
        Some(200.0)
    );
    assert_eq!(text(&table, 0, "coin").as_deref(), Some("XRPUSDC"));

    drop(conn);
    std::fs::remove_dir_all(&dir).expect("remove per-row fixture directory");
}

/// Every synthetic column must be expressible for BOTH projection and sorting on a source that
/// carries the inputs.
///
/// Breakage: the next synthetic column wired into `source_select` only. That half-wiring produces
/// no error and no warning — just a wrong top-N — so this structural check is the only thing
/// standing between it and a release.
#[test]
fn every_synthetic_column_can_both_project_and_sort() {
    let columns: std::collections::HashSet<String> = [
        "core_uid",
        "newrecid",
        "closedate",
        "basecurrency",
        "profitbtc",
        "spentbtc",
        "lev",
    ]
    .iter()
    .map(|name| (*name).to_string())
    .collect();
    let source = super::super::ReadSource {
        table: "orders_rep",
        cols: columns.clone(),
        legacy: false,
    };
    let valuation = super::super::valuation::coverage_sql(
        "r",
        &columns,
        super::super::valuation::TradeSource::Typed,
    );

    assert!(
        !super::SYNTHETIC.is_empty(),
        "the registry must not be empty, or this test asserts nothing at all"
    );
    for entry in super::SYNTHETIC {
        let column = entry.name;
        let names = vec![column.to_string()];
        let select = super::source_select(
            &source,
            &names,
            Some(&valuation),
            &Default::default(),
            &Default::default(),
        );
        assert!(
            !select.starts_with("NULL"),
            "{column} must project an expression on a full-schema source"
        );
        // No expression means `query_reports_attempt` falls back to the constant `1`, which drops
        // this source's ordering entirely and hands the merge an arbitrary top-N.
        super::source_sort_expression(
            &source,
            column,
            Some(&valuation),
            &Default::default(),
            &Default::default(),
        )
        .unwrap_or_else(|| panic!("{column} must be sortable on a full-schema source"));
        assert!(
            super::super::DISPLAY_COLUMNS.contains(&column),
            "{column} is registered but never offered, so nothing can ever render it"
        );
    }
}

/// A corrupt derived cache must cost the USDT columns and nothing else.
///
/// `query_reports` is the read behind both the table and the export, so failing it closed would
/// blank the panel and refuse the export over a cache the user never asked for — while the report
/// replica itself is perfectly healthy. The retry must also keep the SAME column list, or the
/// panel's `cols` would desynchronise from its `rows`.
///
/// Breakage: adding the valuation join to `query_reports` without routing it through
/// `with_valuation_fallback`, which turns every row read into `Failed`. Breakage: gating
/// `display_columns` on `valuation::is_attached`, which changes the column set between the two
/// attempts.
#[test]
fn corrupt_derived_cache_blanks_the_usdt_columns_not_the_rows() {
    let _health = super::super::valuation::test_health_guard();
    let _integrity = super::super::integrity::test_state_guard();
    super::super::integrity::reset_test_state();
    let dir = per_row_dir("corrupt");
    let valuation_path = dir.join("valuation.sqlite");
    let store = seed_per_row_valuation(&valuation_path);
    // Enough rows that the damaged leaf sits away from the header, so the failure happens when a
    // query reaches that page rather than when the file opens.
    let transaction = store.unchecked_transaction().expect("begin bulk seed");
    for row_id in 100..2_100i64 {
        transaction
            .execute(
                "INSERT INTO trade_values (
                     source_kind, core_uid, row_id, algorithm_version, closedate, quote_ordinal,
                     profit_quote, spent_quote, rate_minute_utc, rate_usdt, profit_usdt,
                     spent_usdt, valued_at_ms
                 ) VALUES (0, 1, ?1, 1, 1700000000, 8, 20.0, 100.0, 1699999980,
                           0.5, 10.0, 50.0, 1700000100000)",
                [row_id],
            )
            .expect("seed filler prepared value");
    }
    transaction.commit().expect("commit filler rows");

    let conn = seed_per_row_report();
    attach_valuation(&conn, &valuation_path);
    super::super::valuation::is_attached(&conn);
    super::super::test_support::corrupt_leaf_page(
        store,
        &valuation_path,
        "sqlite_autoindex_trade_values_1",
    );

    let table = query_reports(&conn, &ReportFilter::default(), "closedate", false, 100)
        .expect("rows survive a corrupt derived cache");
    assert_eq!(table.rows.len(), 5, "every fixture row is still returned");
    assert!(
        table
            .cols
            .iter()
            .any(|name| name == super::VALUATION_PROFIT_COLUMN),
        "the column set is resolved from the report schema and does not change on retry"
    );
    for row in 0..table.rows.len() {
        assert!(
            matches!(
                cell(&table, row, super::VALUATION_PROFIT_COLUMN),
                Value::Null
            ),
            "a cache that cannot be read supplies no conversion"
        );
    }
    assert!(!super::super::integrity::writes_blocked());

    drop(conn);
    super::super::integrity::reset_test_state();
    std::fs::remove_dir_all(&dir).expect("remove per-row fixture directory");
}

/// Current-rate coverage must be published even when the historical cache is unavailable.
///
/// Breakage: `report_read/passes.rs::query_totals_attempt` gating `with_valuation` on `include_valuation`
/// — the derived cache's attach state — instead of on the projection actually existing. The
/// current-rate mode needs no cache, so a detached or recovering `valuation.sqlite` would make the
/// footer compute a perfectly good USDT total and then throw it away, degrading a convertible
/// scope to split per-currency totals for a reason that has nothing to do with it.
#[test]
fn current_rate_coverage_survives_an_unavailable_historical_cache() {
    let conn = Connection::open_in_memory().expect("in-memory database");
    conn.execute_batch(
        "CREATE TABLE orders_rep (core_uid INTEGER NOT NULL, closedate INTEGER,
                                  basecurrency INTEGER, profitbtc REAL, spentbtc REAL,
                                  newrecid INTEGER, deleted INTEGER);
         INSERT INTO orders_rep VALUES (1, 1000, 1, 7.5, 10.0, 1, 0)",
    )
    .expect("schema");
    let sources = super::read_sources_res(&conn).expect("sources");
    let filter = |mode| ReportFilter {
        valuation: mode,
        ..Default::default()
    };

    // `false` is the cache-unavailable case both modes are asked about.
    let current = super::query_totals_attempt(
        &conn,
        &filter(super::ValuationMode::Current),
        &sources,
        &super::StrategyMeta::without_mask(false),
        false,
    )
    .expect("current-rate totals")
    .quotes;
    assert!(
        current.valuation.is_some(),
        "the in-memory conversion does not depend on the derived cache"
    );
    assert_eq!(current.valuation.expect("coverage").valued_orders, 1);

    let historical = super::query_totals_attempt(
        &conn,
        &filter(super::ValuationMode::Historical),
        &sources,
        &super::StrategyMeta::without_mask(false),
        false,
    )
    .expect("historical totals")
    .quotes;
    assert!(
        historical.valuation.is_none(),
        "the historical conversion has nothing to report without its cache"
    );
}

/// USDT profit, Profit %, and ProfitAbs keep MoonBot's adjacent column order.
///
/// Breakage this pins: swapping entries in `report_read/catalog.rs:DISPLAY_COLUMNS` moves a column
/// in the table, Columns menu, and CSV export. The runtime schema-derived list is the shared
/// consumer rather than a second reading of the constant.
#[test]
fn profit_columns_keep_moonbot_order() {
    let conn = Connection::open_in_memory().expect("open column-order fixture");
    super::super::init_db(&conn).expect("initialize report database");
    // Synthetic columns are offered on their INPUTS, so the fixture carries exactly those.
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS orders_rep (
             core_uid INTEGER NOT NULL,
             core_name TEXT NOT NULL,
             newrecid INTEGER NOT NULL,
             PRIMARY KEY (core_uid, newrecid)
         );
         ALTER TABLE orders_rep ADD COLUMN closedate INTEGER;
         ALTER TABLE orders_rep ADD COLUMN basecurrency INTEGER;
         ALTER TABLE orders_rep ADD COLUMN profitbtc REAL;
         ALTER TABLE orders_rep ADD COLUMN spentbtc REAL;
         ALTER TABLE orders_rep ADD COLUMN lev REAL;",
    )
    .expect("create typed report source");

    let cols = super::display_columns(&conn).expect("a healthy schema lists its columns");
    let at = |name: &str| {
        cols.iter()
            .position(|col| col == name)
            .unwrap_or_else(|| panic!("{name} must be offered on a schema carrying its inputs"))
    };
    assert!(
        at(super::VALUATION_PROFIT_COLUMN) < at(super::PROFIT_PERCENT_COLUMN),
        "the USDT amount reads first and the percentage sits to its right: {cols:?}"
    );
    assert_eq!(
        at(super::PROFIT_ABS_COLUMN),
        at(super::PROFIT_PERCENT_COLUMN) + 1,
        "ProfitAbs sits immediately after Profit %: {cols:?}"
    );
}

/// Build a report replica carrying every column the purge predicate can name, with an attached
/// (in-memory) strategy database so liquidation attribution is live.
///
/// Returns an open connection; the caller seeds rows itself so each test states its own fixture.
fn purge_fixture() -> Connection {
    let conn = Connection::open_in_memory().expect("open purge fixture");
    super::super::init_db(&conn).expect("initialize report database");
    // The replica table is created by the schema-driven replication path, not by `init_db`, so the
    // fixture builds it the way an upgraded database looks: bare skeleton, then core-added columns.
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS orders_rep (core_uid INTEGER NOT NULL,
             core_name TEXT NOT NULL, newrecid INTEGER NOT NULL,
             PRIMARY KEY (core_uid, newrecid));
         ALTER TABLE orders_rep ADD COLUMN closedate INTEGER;
         ALTER TABLE orders_rep ADD COLUMN strategyid INTEGER;
         ALTER TABLE orders_rep ADD COLUMN deleted INTEGER;
         ALTER TABLE orders_rep ADD COLUMN channelname TEXT;
         ALTER TABLE orders_rep ADD COLUMN comment TEXT;",
    )
    .expect("extend the typed replica");
    super::super::test_support::rep_init(&conn);
    conn.execute("ATTACH DATABASE ':memory:' AS strat", [])
        .expect("attach strategy metadata");
    conn.execute_batch(
        "CREATE TABLE strat.strategies (core_uid INTEGER NOT NULL, strategy_id INTEGER NOT NULL,
             name TEXT NOT NULL, deleted INTEGER NOT NULL DEFAULT 0);",
    )
    .expect("create strategy metadata");
    conn
}

/// Seed one typed report row.
fn seed_row(
    conn: &Connection,
    core_uid: i64,
    rec_id: i64,
    strategy_id: Option<i64>,
    deleted: i64,
    channel: &str,
    comment: &str,
) {
    conn.execute(
        "INSERT INTO orders_rep (core_uid, core_name, newrecid, closedate, strategyid, deleted,
             channelname, comment) VALUES (?1, 'CORE', ?2, 1000, ?3, ?4, ?5, ?6)",
        rusqlite::params![core_uid, rec_id, strategy_id, deleted, channel, comment],
    )
    .expect("seed report row");
}

/// Scoping the purge by core alone, or forgetting the core half of the key, would hand one core's
/// rec ids to another core's soft-delete command and hide trades the user never chose.
#[test]
fn only_the_named_core_and_strategy_are_returned() {
    let conn = purge_fixture();
    seed_row(&conn, 1, 10, Some(7), 0, "", "");
    seed_row(&conn, 1, 11, Some(8), 0, "", "");
    seed_row(&conn, 2, 12, Some(7), 0, "", "");

    let rows = super::strategy_purge_rows(
        &conn,
        ReportStrategyKey {
            core_uid: 1,
            strategy_id: 7,
        },
    )
    .expect("a healthy replica reads");

    assert_eq!(rows.rec_ids, vec![10]);
    assert_eq!(rows.legacy_rows, 0);
}

/// Rows already soft-deleted are gone from the user's report, so re-addressing them would inflate
/// the count the confirmation promises above what actually disappears.
#[test]
fn already_deleted_rows_are_excluded() {
    let conn = purge_fixture();
    seed_row(&conn, 1, 20, Some(7), 0, "", "");
    seed_row(&conn, 1, 21, Some(7), 1, "", "");

    let rows = super::strategy_purge_rows(
        &conn,
        ReportStrategyKey {
            core_uid: 1,
            strategy_id: 7,
        },
    )
    .expect("a healthy replica reads");

    assert_eq!(rows.rec_ids, vec![20]);
}

/// A liquidation physically carries `strategyid = 0` and is attributed by name. Matching the raw
/// column would leave it behind, so the strategy would keep a non-zero trade count after a
/// "complete" purge and its losses would reappear under "Manual".
#[test]
fn attributed_liquidation_rows_are_included() {
    let conn = purge_fixture();
    conn.execute(
        "INSERT INTO strat.strategies (core_uid, strategy_id, name) VALUES (1, 7, 'EMA_01')",
        [],
    )
    .expect("name the strategy");
    seed_row(&conn, 1, 30, Some(7), 0, "", "");
    seed_row(&conn, 1, 31, Some(0), 0, "LIQUIDATION", "EMA_01");
    // A liquidation naming a different strategy must stay out of this purge.
    seed_row(&conn, 1, 32, Some(0), 0, "LIQUIDATION", "OTHER");

    let rows = super::strategy_purge_rows(
        &conn,
        ReportStrategyKey {
            core_uid: 1,
            strategy_id: 7,
        },
    )
    .expect("a healthy replica reads");

    assert_eq!(rows.rec_ids, vec![30, 31]);
}

/// Legacy rows have no rec id, so the protocol cannot address them. Returning their `0` placeholder
/// as a rec id would build a soft-delete command for a row that does not exist.
#[test]
fn legacy_rows_are_counted_and_never_returned() {
    let conn = purge_fixture();
    conn.execute_batch(
        "CREATE TABLE closed_sell_reports (core_uid INTEGER NOT NULL, db_id INTEGER NOT NULL,
             closedate INTEGER, strategyid INTEGER, deleted INTEGER,
             PRIMARY KEY (core_uid, db_id));
         INSERT INTO closed_sell_reports (core_uid, db_id, closedate, strategyid, deleted)
             VALUES (1, 5, 1000, 7, 0);",
    )
    .expect("create a legacy source");
    seed_row(&conn, 1, 40, Some(7), 0, "", "");

    let rows = super::strategy_purge_rows(
        &conn,
        ReportStrategyKey {
            core_uid: 1,
            strategy_id: 7,
        },
    )
    .expect("a healthy replica reads");

    assert_eq!(
        rows.rec_ids,
        vec![40],
        "no zero placeholder may leak through"
    );
    assert_eq!(rows.legacy_rows, 1);
}

/// Plausible regression: correcting a stored column in `source_select` while `source_sort_expression`
/// keeps serving it raw. Nothing fails to compile and no query errors — but each source is
/// `ORDER BY … LIMIT`-truncated in SQL BEFORE the Rust merge re-sorts by the projected value, so
/// sorting the Report by that column would order rows by one number and display another, and the
/// visible top-N would be missing rows that belong in it.
///
/// The assertion is deliberately generic over the corrected-column registry rather than naming
/// `basecurrency`: the next column to need a correction is the one that would otherwise reintroduce
/// exactly this bug.
#[test]
fn every_corrected_column_sorts_by_the_same_sql_it_projects() {
    let columns: std::collections::HashSet<String> = [
        "core_uid",
        "newrecid",
        "closedate",
        "basecurrency",
        "coin",
        "fname",
        "profitbtc",
    ]
    .iter()
    .map(|name| (*name).to_string())
    .collect();
    let source = super::super::ReadSource {
        table: "orders_rep",
        cols: columns.clone(),
        legacy: false,
    };

    let corrected: Vec<&str> = columns
        .iter()
        .map(String::as_str)
        .filter(|column| {
            super::corrected_column_expression(&source, column, &Default::default()).is_some()
        })
        .collect();
    assert!(
        !corrected.is_empty(),
        "the fixture must carry at least one corrected column, or this test asserts nothing"
    );

    for column in corrected {
        let names = vec![column.to_string()];
        let select = super::source_select(
            &source,
            &names,
            None,
            &Default::default(),
            &Default::default(),
        );
        let sort = super::source_sort_expression(
            &source,
            column,
            None,
            &Default::default(),
            &Default::default(),
        )
        .expect("a corrected column must remain sortable");
        assert_eq!(
            select,
            format!("{sort} AS \"{column}\""),
            "`{column}` is projected and sorted by different SQL"
        );
        assert_ne!(
            sort,
            format!("r.\"{column}\""),
            "`{column}` must not sort by the raw stored value"
        );
    }
}

/// Dropping the `emulator` projection from `query_chart_trade_history`, or making it REQUIRED,
/// must fail here.
///
/// The chart's two trade-kind checkboxes filter marks at drawing time, so the flag has to reach the
/// terminal per row rather than as a query predicate. Two failures matter and they point opposite
/// ways: not selecting the column at all reports every trade as real and leaves the emulator
/// checkbox inert, while treating the column as REQUIRED would make a replica whose table predates
/// it return NO trades and blank the chart. The column is therefore optional with a `0` fallback,
/// and the fallback direction is deliberate - showing an emulated trade as real is visible and
/// recoverable, hiding real trades on old data is not.
#[test]
fn chart_history_carries_the_emulator_flag_and_defaults_it_to_real() {
    let with_column = Connection::open_in_memory().expect("open emulator fixture");
    with_column
        .execute_batch(
            "CREATE TABLE orders_rep (
                 core_uid INTEGER NOT NULL,
                 newrecid INTEGER NOT NULL,
                 coin TEXT,
                 buydate INTEGER,
                 closedate INTEGER,
                 buyprice REAL,
                 sellprice REAL,
                 quantity REAL,
                 isshort INTEGER,
                 emulator INTEGER
             );
             INSERT INTO orders_rep VALUES
                 (7, 21, 'BTCUSDT', 50, 100, 10.0, 12.0, 2.0, 0, 0),
                 (7, 22, 'BTCUSDT', 60, 110, 10.0, 12.0, 2.0, 0, 1),
                 (7, 23, 'BTCUSDT', 70, 120, 10.0, 12.0, 2.0, 0, NULL);",
        )
        .expect("seed emulator fixture");

    let result = query_chart_trade_history(&with_column, 7, &["btcusdt".to_string()], None, 10)
        .expect("query chart history with an emulator column");
    let mut seen: Vec<(i64, bool)> = result
        .records
        .iter()
        .map(|record| (record.record_id, record.emulator))
        .collect();
    seen.sort_unstable();
    assert_eq!(
        seen,
        vec![(21, false), (22, true), (23, false)],
        "the per-row flag must be read, with a NULL counting as real"
    );

    // A source predating the column: every trade still returns, and every one of them reads as REAL.
    let without_column = Connection::open_in_memory().expect("open legacy fixture");
    without_column
        .execute_batch(
            "CREATE TABLE orders_rep (
                 core_uid INTEGER NOT NULL,
                 newrecid INTEGER NOT NULL,
                 coin TEXT,
                 buydate INTEGER,
                 closedate INTEGER,
                 buyprice REAL,
                 sellprice REAL,
                 quantity REAL,
                 isshort INTEGER
             );
             INSERT INTO orders_rep VALUES
                 (7, 31, 'BTCUSDT', 50, 100, 10.0, 12.0, 2.0, 0),
                 (7, 32, 'BTCUSDT', 60, 110, 10.0, 12.0, 2.0, 0);",
        )
        .expect("seed legacy fixture");

    let legacy = query_chart_trade_history(&without_column, 7, &["btcusdt".to_string()], None, 10)
        .expect("a source without the emulator column must still return every trade");
    assert_eq!(
        legacy.records.len(),
        2,
        "an absent emulator column must not filter anything out"
    );
    assert!(
        legacy.records.iter().all(|record| !record.emulator),
        "an unknown flag must read as REAL, the recoverable direction"
    );
}

/// Dropping the `strategyid` projection from `query_chart_trade_history`, making it REQUIRED, or
/// carrying the replica's `0` as an identity must fail here.
///
/// The chart paints a report trade's archived lines in its strategy's current colours (#1597), so
/// the id has to reach every row. A replica table that predates the column must still return every
/// trade, with no strategy — its lines then keep the theme's colours.
#[test]
fn chart_history_carries_the_strategy_id_and_tolerates_an_old_table() {
    let with_column = Connection::open_in_memory().expect("open strategy fixture");
    with_column
        .execute_batch(
            "CREATE TABLE orders_rep (
                 core_uid INTEGER NOT NULL,
                 newrecid INTEGER NOT NULL,
                 coin TEXT,
                 buydate INTEGER,
                 closedate INTEGER,
                 buyprice REAL,
                 sellprice REAL,
                 quantity REAL,
                 isshort INTEGER,
                 strategyid INTEGER
             );
             INSERT INTO orders_rep VALUES
                 (7, 21, 'BTCUSDT', 50, 100, 10.0, 12.0, 2.0, 0, -1234567),
                 (7, 22, 'BTCUSDT', 60, 110, 10.0, 12.0, 2.0, 0, 0),
                 (7, 23, 'BTCUSDT', 70, 120, 10.0, 12.0, 2.0, 0, NULL);",
        )
        .expect("seed strategy fixture");
    let result = query_chart_trade_history(&with_column, 7, &["btcusdt".to_string()], None, 10)
        .expect("query chart history with a strategy column");
    let mut seen: Vec<(i64, Option<i64>)> = result
        .records
        .iter()
        .map(|record| (record.record_id, record.strategy_id))
        .collect();
    seen.sort_unstable();
    assert_eq!(
        seen,
        vec![(21, Some(-1_234_567)), (22, None), (23, None)],
        "the signed id is carried as stored; zero and NULL mean no strategy"
    );

    // An old-shape table without the column: every trade still returns, none with a strategy.
    let without_column = Connection::open_in_memory().expect("open legacy fixture");
    without_column
        .execute_batch(
            "CREATE TABLE orders_rep (
                 core_uid INTEGER NOT NULL,
                 newrecid INTEGER NOT NULL,
                 coin TEXT,
                 buydate INTEGER,
                 closedate INTEGER,
                 buyprice REAL,
                 sellprice REAL,
                 quantity REAL,
                 isshort INTEGER
             );
             INSERT INTO orders_rep VALUES
                 (7, 31, 'BTCUSDT', 50, 100, 10.0, 12.0, 2.0, 0),
                 (7, 32, 'BTCUSDT', 60, 110, 10.0, 12.0, 2.0, 0);",
        )
        .expect("seed legacy fixture");
    let legacy = query_chart_trade_history(&without_column, 7, &["btcusdt".to_string()], None, 10)
        .expect("a source without the strategy column must still return every trade");
    assert_eq!(legacy.records.len(), 2);
    assert!(
        legacy
            .records
            .iter()
            .all(|record| record.strategy_id.is_none())
    );

    // A liquidation carries `strategyid = 0` and names its owner; with the strategy database
    // attached it is credited to that owner, as the Report's own rows are.
    let attributed = Connection::open_in_memory().expect("open liquidation fixture");
    attributed
        .execute_batch(
            "CREATE TABLE orders_rep (
                 core_uid INTEGER NOT NULL,
                 newrecid INTEGER NOT NULL,
                 coin TEXT,
                 buydate INTEGER,
                 closedate INTEGER,
                 buyprice REAL,
                 sellprice REAL,
                 quantity REAL,
                 isshort INTEGER,
                 strategyid INTEGER,
                 channelname TEXT,
                 signaltype TEXT
             );
             INSERT INTO orders_rep VALUES
                 (7, 41, 'BTCUSDT', 50, 100, 10.0, 12.0, 2.0, 0, 0, 'LIQUIDATION', 'EMA_01 ( Kind )'),
                 (7, 42, 'BTCUSDT', 60, 110, 10.0, 12.0, 2.0, 0, 0, 'LIQUIDATION', 'GONE ( Kind )');
             ATTACH DATABASE ':memory:' AS strat;
             CREATE TABLE strat.strategies (
                 core_uid INTEGER NOT NULL,
                 strategy_id INTEGER NOT NULL,
                 name TEXT NOT NULL,
                 deleted INTEGER NOT NULL
             );
             INSERT INTO strat.strategies VALUES (7, -7, 'EMA_01', 0);",
        )
        .expect("seed liquidation fixture");
    let result = query_chart_trade_history(&attributed, 7, &["btcusdt".to_string()], None, 10)
        .expect("query chart history with attribution");
    let mut seen: Vec<(i64, Option<i64>)> = result
        .records
        .iter()
        .map(|record| (record.record_id, record.strategy_id))
        .collect();
    seen.sort_unstable();
    assert_eq!(
        seen,
        vec![(41, Some(-7)), (42, None)],
        "a liquidation takes its owner's id; an unknown owner stays without a strategy"
    );
    // The NAME follows the same attributed id. Keyed on the stored `strategyid` instead, row 41
    // read `0`, matched nothing, and the hover card called a mark drawn in EMA_01's colours
    // unnamed.
    let mut named: Vec<(i64, Option<String>)> = result
        .records
        .iter()
        .map(|record| (record.record_id, record.strategy.clone()))
        .collect();
    named.sort();
    assert_eq!(
        named,
        vec![(41, Some("EMA_01".to_string())), (42, None)],
        "the name comes from the id attribution resolved, not from the stored column"
    );
}

/// A strategy the core has removed keeps its row, its name and its trades. `archive_strategy_names`
/// and `head_status_on` both return it, so the chart must name those trades as the Report does.
///
/// Mutation: restore `AND sn.deleted = 0` in `strategy_sql`.
#[test]
fn chart_history_names_a_deleted_strategy() {
    let conn = Connection::open_in_memory().expect("open deleted-strategy fixture");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL,
             newrecid INTEGER NOT NULL,
             coin TEXT,
             buydate INTEGER,
             closedate INTEGER,
             buyprice REAL,
             sellprice REAL,
             quantity REAL,
             isshort INTEGER,
             strategyid INTEGER
         );
         INSERT INTO orders_rep VALUES
             (7, 51, 'BTCUSDT', 50, 100, 10.0, 12.0, 2.0, 0, 11),
             (7, 52, 'BTCUSDT', 60, 110, 10.0, 12.0, 2.0, 0, 12);
         ATTACH DATABASE ':memory:' AS strat;
         CREATE TABLE strat.strategies (
             core_uid INTEGER NOT NULL,
             strategy_id INTEGER NOT NULL,
             name TEXT NOT NULL,
             deleted INTEGER NOT NULL
         );
         INSERT INTO strat.strategies VALUES
             (7, 11, 'LIVE_ONE', 0),
             (7, 12, 'REMOVED_ONE', 1);",
    )
    .expect("seed deleted-strategy fixture");
    let result = query_chart_trade_history(&conn, 7, &["btcusdt".to_string()], None, 10)
        .expect("query chart history with a deleted strategy");
    let mut named: Vec<(i64, Option<String>)> = result
        .records
        .iter()
        .map(|record| (record.record_id, record.strategy.clone()))
        .collect();
    named.sort();
    assert_eq!(
        named,
        vec![
            (51, Some("LIVE_ONE".to_string())),
            (52, Some("REMOVED_ONE".to_string()))
        ],
        "a removed strategy still names its old trades"
    );
}

/// The leading positions and the closed rows follow the same arrow independently.
#[test]
fn open_and_closed_blocks_follow_the_header_across_sources() {
    let conn = Connection::open_in_memory().expect("open row-order fixture");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL, core_name TEXT NOT NULL, newrecid INTEGER NOT NULL,
             coin TEXT, buydate INTEGER, closedate INTEGER,
             PRIMARY KEY (core_uid, newrecid)
         );
         INSERT INTO orders_rep (core_uid, core_name, newrecid, coin, buydate, closedate) VALUES
             -- Open, typed source: the oldest and the newest of the whole open block.
             (1, 'A', 1, 'OPEN-TYPED-OLD', 50, 0),
             (1, 'A', 2, 'OPEN-TYPED-NEW', 150, 0),
             -- Closed, typed source, buydate deliberately not in insertion order.
             (1, 'A', 3, 'CLOSED-TYPED', 30, 600);
         CREATE TABLE closed_sell_reports (
             core_uid INTEGER NOT NULL, db_id INTEGER NOT NULL,
             coin TEXT, buydate INTEGER, closedate INTEGER
         );
         INSERT INTO closed_sell_reports (core_uid, db_id, coin, buydate, closedate) VALUES
             -- Open, legacy source: buydate sits strictly between the two typed open rows above.
             (1, 10, 'OPEN-LEGACY-MID', 100, 0),
             -- Closed, legacy source.
             (1, 11, 'CLOSED-LEGACY', 90, 500);",
    )
    .expect("seed multi-source row-order fixture");
    super::super::test_support::rep_init(&conn);

    for (key, expected) in [
        (
            "buydate",
            [
                "OPEN-TYPED-OLD",
                "OPEN-LEGACY-MID",
                "OPEN-TYPED-NEW",
                "CLOSED-TYPED",
                "CLOSED-LEGACY",
            ],
        ),
        (
            "closedate",
            [
                "OPEN-TYPED-NEW",
                "OPEN-LEGACY-MID",
                "OPEN-TYPED-OLD",
                "CLOSED-LEGACY",
                "CLOSED-TYPED",
            ],
        ),
    ] {
        let table = query_reports(&conn, &ReportFilter::default(), key, false, 100).unwrap();
        let coins: Vec<String> = (0..table.rows.len())
            .map(|row| text(&table, row, "coin").unwrap())
            .collect();
        assert_eq!(coins, expected);
    }
}

/// `db/report_read/passes.rs:run_row_pass` must retain an ASC `NULLS LAST` equivalent while optimizing
/// its SQL order. Dropping the leading NULL discriminator without adding `NULLS LAST` promotes an
/// unset Profit % above completed trades in an ascending Report and CSV export, silently changing
/// the user's visible top rows.
#[test]
fn profit_percent_nulls_stay_last_in_both_report_directions() {
    let conn = Connection::open_in_memory().expect("open null-order fixture");
    super::super::init_db(&conn).expect("initialize report metadata");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL, core_name TEXT NOT NULL, newrecid INTEGER NOT NULL,
             closedate INTEGER, profitbtc REAL, spentbtc REAL,
             PRIMARY KEY (core_uid, newrecid)
         );
         INSERT INTO orders_rep VALUES
             (1, 'CORE', 10, 100, 10.0, 100.0),
             (1, 'CORE', 11, 200, 5.0, 100.0),
             (1, 'CORE', 20, 300, 5.0, 0.0);",
    )
    .expect("seed finite and undefined Profit percent rows");
    super::super::test_support::rep_init(&conn);

    for descending in [false, true] {
        let table = query_reports(
            &conn,
            &ReportFilter {
                rows: RowScope::Closed,
                ..ReportFilter::default()
            },
            super::PROFIT_PERCENT_COLUMN,
            descending,
            2,
        )
        .expect("read Profit percent report");

        assert_eq!(
            table.rec_ids,
            if descending {
                vec![10, 11]
            } else {
                vec![11, 10]
            },
            "the limited Report must retain both finite percentages when descending={descending}"
        );
    }
}

/// `report_read/passes.rs:run_row_pass` must retain `r.newrecid DESC` after the default closed-date
/// sort. Removing that tie-break lets SQLite choose which equal-date trades survive the
/// source-local LIMIT, so the Report grid and CSV export can silently show a different set after
/// an unrelated planner or schema change.
#[test]
fn closedate_desc_source_limit_uses_the_total_replica_key() {
    let conn = Connection::open_in_memory().expect("open closed-date tie fixture");
    super::super::init_db(&conn).expect("initialize report metadata");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL, core_name TEXT NOT NULL, newrecid INTEGER NOT NULL,
             closedate INTEGER, PRIMARY KEY (core_uid, newrecid)
         );",
    )
    .expect("create replica fixture");
    let seeded = vec![
        (3_i64, 32_i64, 1_000_i64),
        (1, 20, 1_000),
        (4, 53, 1_000),
        (2, 11, 1_000),
        (1, 50, 1_000),
        (3, 12, 1_000),
        (2, 51, 1_000),
        (4, 23, 1_000),
        (1, 30, 1_000),
        (3, 52, 1_000),
        (2, 21, 1_000),
        (4, 43, 1_000),
        (1, 10, 1_000),
        (3, 42, 1_000),
        (2, 41, 1_000),
        (4, 13, 1_000),
        (1, 40, 1_000),
        (3, 22, 1_000),
        (2, 31, 1_000),
        (4, 33, 1_000),
    ];
    let mut insert = conn
        .prepare("INSERT INTO orders_rep (core_uid, core_name, newrecid, closedate) VALUES (?1, ?2, ?3, ?4)")
        .expect("prepare tied replica rows");
    for &(core_uid, newrecid, closedate) in &seeded {
        insert
            .execute(params![
                core_uid,
                format!("CORE-{core_uid}"),
                newrecid,
                closedate
            ])
            .expect("insert tied replica row");
    }
    drop(insert);
    super::super::test_support::rep_init(&conn);

    let limit = 9;
    let mut expected = seeded;
    expected.sort_unstable_by(|left, right| right.cmp(left));
    let expected_rec_ids: Vec<i64> = expected
        .into_iter()
        .take(limit)
        .map(|(_, newrecid, _)| newrecid)
        .collect();
    let table = query_reports(
        &conn,
        &ReportFilter {
            rows: RowScope::Closed,
            ..ReportFilter::default()
        },
        "closedate",
        true,
        limit,
    )
    .expect("read default closed-date report");

    assert_eq!(
        table.rec_ids, expected_rec_ids,
        "the source-local LIMIT must retain the rows selected by closedate, core uid, and record id"
    );
}

/// `report_read/passes.rs:run_row_pass` must order equal legacy rows by `(core_uid, db_id)` in the
/// sort's own direction. Dropping `db_id` from that tie-break, or fixing its direction, lets the
/// source-local LIMIT keep a different set of trades that closed in the same second.
#[test]
fn legacy_ties_follow_the_core_and_db_id_in_both_directions() {
    let conn = Connection::open_in_memory().expect("open legacy tie fixture");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL, core_name TEXT NOT NULL, newrecid INTEGER NOT NULL,
             coin TEXT, closedate INTEGER, PRIMARY KEY (core_uid, newrecid)
         );
         CREATE TABLE closed_sell_reports (
             core_uid INTEGER NOT NULL, db_id INTEGER NOT NULL, coin TEXT, closedate INTEGER
         );
         INSERT INTO closed_sell_reports (core_uid, db_id, coin, closedate) VALUES
             (2, 11, 'C2-11', 1000), (1, 30, 'C1-30', 1000), (2, 40, 'C2-40', 1000),
             (1, 10, 'C1-10', 1000), (2, 21, 'C2-21', 1000), (1, 20, 'C1-20', 1000);",
    )
    .expect("seed legacy tie fixture");
    super::super::test_support::rep_init(&conn);

    for (descending, expected) in [
        (false, ["C1-10", "C1-20", "C1-30", "C2-11"]),
        (true, ["C2-40", "C2-21", "C2-11", "C1-30"]),
    ] {
        let table = query_reports(
            &conn,
            &ReportFilter {
                rows: RowScope::Closed,
                ..ReportFilter::default()
            },
            "closedate",
            descending,
            4,
        )
        .expect("read tied legacy report");
        let coins: Vec<Option<String>> = (0..table.rows.len())
            .map(|row| text(&table, row, "coin"))
            .collect();
        assert_eq!(
            coins,
            expected.map(|coin| Some(coin.to_string())),
            "descending={descending}"
        );
    }
}

/// `db/report_read/chart.rs:query_chart_trade_history` -- making the optional millisecond columns
/// required, coalescing an absent close value to zero, or shifting their projection positions
/// would either blank legacy chart history or draw a still-open row with a 1970 exit arrow.
#[test]
fn chart_history_preserves_optional_millisecond_columns_and_legacy_rows() {
    let with_columns = Connection::open_in_memory().expect("open millisecond fixture");
    with_columns
        .execute_batch(
            "CREATE TABLE orders_rep (
                 core_uid INTEGER NOT NULL,
                 newrecid INTEGER NOT NULL,
                 coin TEXT,
                 buydate INTEGER,
                 closedate INTEGER,
                 buyprice REAL,
                 sellprice REAL,
                 quantity REAL,
                 isshort INTEGER,
                 buydatems INTEGER,
                 closedatems INTEGER
             );
             INSERT INTO orders_rep VALUES
                 (7, 21, 'BTCUSDT', 50, 100, 10.0, 12.0, 2.0, 0, 50_766, 100_766),
                 (7, 22, 'BTCUSDT', 60, 110, 10.0, 12.0, 2.0, 0, 60_766, NULL),
                 (7, 23, 'BTCUSDT', 70, 120, 10.0, 12.0, 2.0, 0, NULL, NULL),
                 (7, 24, 'BTCUSDT', 80, 130, 10.0, 12.0, 2.0, 0, 80_766, 0);",
        )
        .expect("seed millisecond fixture");
    let result = query_chart_trade_history(&with_columns, 7, &["btcusdt".to_string()], None, 10)
        .expect("read history with optional millisecond columns");
    let mut timestamps = result
        .records
        .iter()
        .map(|record| (record.record_id, record.buy_ms, record.close_ms))
        .collect::<Vec<_>>();
    timestamps.sort_unstable_by_key(|(record_id, _, _)| *record_id);
    assert_eq!(
        timestamps,
        vec![
            (21, Some(50_766), Some(100_766)),
            (22, Some(60_766), None),
            (23, None, None),
            (24, Some(80_766), Some(0)),
        ]
    );
    let still_open = result
        .records
        .iter()
        .find(|record| record.record_id == 24)
        .expect("seeded sentinel row is returned");
    assert_eq!(
        still_open.close_stamp(),
        crate::db::ReportStamp::Seconds(130),
        "the wire's zero sentinel must fall back to the seconds close date"
    );

    let legacy = Connection::open_in_memory().expect("open legacy millisecond fixture");
    legacy
        .execute_batch(
            "CREATE TABLE orders_rep (
                 core_uid INTEGER NOT NULL,
                 newrecid INTEGER NOT NULL,
                 coin TEXT,
                 buydate INTEGER,
                 closedate INTEGER,
                 buyprice REAL,
                 sellprice REAL,
                 quantity REAL,
                 isshort INTEGER
             );
             INSERT INTO orders_rep VALUES
                 (7, 31, 'BTCUSDT', 50, 100, 10.0, 12.0, 2.0, 0),
                 (7, 32, 'BTCUSDT', 60, 110, 10.0, 12.0, 2.0, 0);",
        )
        .expect("seed legacy millisecond fixture");
    let legacy_result = query_chart_trade_history(&legacy, 7, &["btcusdt".to_string()], None, 10)
        .expect("legacy history remains readable");
    assert_eq!(legacy_result.records.len(), 2);
    assert!(
        legacy_result
            .records
            .iter()
            .all(|record| record.buy_ms.is_none() && record.close_ms.is_none()),
        "missing optional columns must project NULL for every legacy row"
    );
}

thread_local! {
    static CHART_HISTORY_SQL: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Keep expanded chart-history SELECTs so the test can `EXPLAIN` the statement the function prepared.
///
/// Args:
///     event: One SQLite trace event from the connection under test.
///
/// Returns:
///     Nothing. Matching statements are copied into the thread-local buffer.
fn capture_chart_history_sql(event: rusqlite::trace::TraceEvent<'_>) {
    let rusqlite::trace::TraceEvent::Stmt(statement, _) = event else {
        return;
    };
    let Some(sql) = statement.expanded_sql() else {
        return;
    };
    let folded = sql.to_ascii_uppercase();
    if folded.contains("FROM") && folded.contains("ORDERS_REP") && folded.contains("CORE_UID") {
        CHART_HISTORY_SQL.with(|slot| slot.borrow_mut().push(sql));
    }
}

/// `report_read/chart.rs:query_chart_trade_history_for_cores` must map an empty `core_uids` slice to
/// `NO_MATCH_CORE_UID`. Deleting the `if core_uids.is_empty()` arm and assigning
/// `core_uids.to_vec()` unconditionally makes a present-but-empty chart scope read every core in
/// the replica, so the chart draws the whole fleet's arrows with no error.
///
/// The row oracle is the fixture's own record ids and close stamps. The plan oracle is SQLite's
/// `EXPLAIN QUERY PLAN` of the SELECT this function actually prepared, which must search a
/// coin- or core-leading index (`idx_rep_coin_close` / `idx_rep_core_close`) rather than scan
/// `orders_rep`.
#[test]
fn chart_history_empty_core_set_matches_nothing_and_multi_core_uses_index() {
    let conn = Connection::open_in_memory().expect("open chart-history core-set fixture");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL,
             newrecid INTEGER NOT NULL,
             coin TEXT,
             buydate INTEGER,
             closedate INTEGER,
             buyprice REAL,
             sellprice REAL,
             quantity REAL,
             isshort INTEGER
         );
         INSERT INTO orders_rep VALUES
             (7, 11, 'BTCUSDT', 40, 100, 10.0, 11.0, 1.0, 0),
             (7, 12, 'BTCUSDT', 50, 250, 10.0, 11.0, 1.0, 0),
             (8, 22, 'BTCUSDT', 60, 300, 10.0, 11.0, 1.0, 0),
             (9, 33, 'BTCUSDT', 70, 200, 10.0, 11.0, 1.0, 0);",
    )
    .expect("seed three cores on one market");
    let seeded: i64 = conn
        .query_row("SELECT COUNT(*) FROM orders_rep", [], |row| row.get(0))
        .expect("count seeded chart rows");
    assert_eq!(
        seeded, 4,
        "the fixture must hold four trades before the query"
    );

    let coins = ["BTCUSDT".to_string()];
    let empty = query_chart_trade_history_for_cores(&conn, &[], &coins, None, 10)
        .expect("an empty core set is a successful no-match");
    assert!(
        empty.records.is_empty(),
        "empty core_uids must return no chart rows, got {:?}",
        empty
            .records
            .iter()
            .map(|record| record.record_id)
            .collect::<Vec<_>>()
    );

    let multi = query_chart_trade_history_for_cores(&conn, &[7, 8], &coins, None, 10)
        .expect("query cores 7 and 8");
    assert_eq!(
        multi
            .records
            .iter()
            .map(|record| (record.record_id, record.core_uid, record.close_date))
            .collect::<Vec<_>>(),
        vec![(22, 8, 300), (12, 7, 250), (11, 7, 100)],
        "cores 7 and 8 must both appear, newest close first, and core 9 must stay out"
    );

    let mut plan_conn = Connection::open_in_memory().expect("open chart-history plan fixture");
    plan_conn
        .execute_batch(
            "CREATE TABLE orders_rep (
                 core_uid INTEGER NOT NULL,
                 newrecid INTEGER NOT NULL,
                 coin TEXT,
                 buydate INTEGER,
                 closedate INTEGER,
                 buyprice REAL,
                 sellprice REAL,
                 quantity REAL,
                 isshort INTEGER
             );
             CREATE INDEX idx_rep_closedate ON orders_rep(closedate);
             CREATE INDEX idx_rep_core_close ON orders_rep(core_uid, closedate);
             CREATE INDEX idx_rep_coin_close ON orders_rep(coin COLLATE NOCASE, closedate);",
        )
        .expect("create chart-history plan schema");
    {
        let mut insert = plan_conn
            .prepare(
                "INSERT INTO orders_rep
                 (core_uid, newrecid, coin, buydate, closedate, buyprice, sellprice, quantity, isshort)
                 VALUES (?1, ?2, 'BTCUSDT', ?3, ?3, 10.0, 11.0, 1.0, 0)",
            )
            .expect("prepare plan-fixture insert");
        // Cores 7 and 8 are a thin slice of a much larger third core. A balanced
        // three-way split makes `core_uid IN (7, 8)` look cheaper as a scan.
        for index in 0..8_080 {
            let core = if index < 40 {
                7
            } else if index < 80 {
                8
            } else {
                9
            };
            let close = 1_700_000_000 + index;
            insert
                .execute(rusqlite::params![core, index + 1, close])
                .expect("insert plan-fixture row");
        }
    }
    plan_conn
        .execute_batch("ANALYZE")
        .expect("analyze chart-history plan fixture");
    CHART_HISTORY_SQL.with(|slot| slot.borrow_mut().clear());
    plan_conn
        .trace_v2(
            rusqlite::trace::TraceEventCodes::SQLITE_TRACE_STMT,
            Some(capture_chart_history_sql),
        )
        .unwrap();
    let window = ReportFilter {
        date_from: Some(1_700_000_000),
        date_to: Some(1_700_008_080),
        ..ReportFilter::default()
    };
    query_chart_trade_history_for_cores(&plan_conn, &[7, 8], &coins, Some(&window), 10)
        .expect("query the indexed multi-core window");
    plan_conn
        .trace_v2(
            rusqlite::trace::TraceEventCodes::SQLITE_TRACE_STMT,
            None::<fn(rusqlite::trace::TraceEvent<'_>)>,
        )
        .unwrap();
    let sql = CHART_HISTORY_SQL.with(|slot| slot.borrow().last().cloned());
    let sql = sql.expect("the multi-core chart query must prepare a SELECT");
    let mut explained = plan_conn
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .unwrap_or_else(|error| panic!("explain failed: {error}; sql: {sql}"));
    let plan = explained
        .query_map([], |row| row.get::<_, String>(3))
        .expect("read the query plan")
        .map(|row| row.expect("plan row"))
        .collect::<Vec<_>>()
        .join(" | ");
    assert!(
        plan.contains("idx_rep_coin_close") || plan.contains("idx_rep_core_close"),
        "multi-core chart history must search the coin or core index: {plan}; sql: {sql}"
    );
    assert!(
        !plan.contains("SCAN orders_rep") && !plan.contains("SCAN TABLE orders_rep"),
        "multi-core chart history scanned orders_rep: {plan}"
    );
}

/// `report_read/select.rs::corrected_column_expression` must print, and sort by, the configured name of a
/// renamed core on every one of its trades, while a core no longer configured keeps the name its
/// rows stored.
#[test]
fn report_core_column_shows_and_sorts_by_the_configured_name() {
    let conn = Connection::open_in_memory().expect("open core-name fixture");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL, core_name TEXT, newrecid INTEGER NOT NULL,
             closedate INTEGER, coin TEXT
         );
         INSERT INTO orders_rep VALUES
             (1, 'core-z-old', 1, 1700000000, 'BTCUSDT'),
             (1, 'core-z-older', 2, 1700000060, 'ETHUSDT'),
             (2, 'core-b-gone', 3, 1700000120, 'SOLUSDT');",
    )
    .expect("seed core-name fixture");
    let filter = ReportFilter {
        core_names: super::super::CoreNames::from_pairs([(1, "a-core-renamed")]),
        ..ReportFilter::default()
    };

    let table = query_reports(&conn, &filter, "core_name", false, 100).expect("query Report rows");
    let at = table
        .cols
        .iter()
        .position(|col| col == "core_name")
        .expect("core_name column");
    let names: Vec<Value> = table.rows.iter().map(|row| row[at].clone()).collect();

    assert_eq!(
        names,
        vec![
            Value::Text("a-core-renamed".into()),
            Value::Text("a-core-renamed".into()),
            Value::Text("core-b-gone".into()),
        ],
        "a renamed core reads one current name and sorts under it; a removed core keeps its own"
    );
}

/// Fixture for the period-basis tests: four synthetic rows on one identity-offset core, placed
/// relative to `now` so "today" and "yesterday" windows separate them.
///
/// - 1: opened yesterday, closed today;
/// - 2: opened and closed yesterday;
/// - 3: still open, opened yesterday;
/// - 4: still open, opened today.
fn period_basis_fixture(now: i64) -> Connection {
    let yesterday = now - 86_400;
    let today = now - 600;
    let conn = Connection::open_in_memory().expect("open period-basis fixture");
    conn.execute_batch(&format!(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL, newrecid INTEGER NOT NULL, buydate INTEGER,
             closedate INTEGER, basecurrency INTEGER, profitbtc REAL, coin TEXT
         );
         INSERT INTO orders_rep VALUES
             (1, 1, {yesterday}, {today}, 1, 1.0, 'OPENED-Y-CLOSED-T'),
             (1, 2, {yesterday}, {}, 1, 2.0, 'OPENED-Y-CLOSED-Y'),
             (1, 3, {yesterday}, 0, 1, 4.0, 'OPEN-SINCE-Y'),
             (1, 4, {today}, 0, 1, 8.0, 'OPEN-SINCE-T');",
        yesterday + 100,
    ))
    .expect("seed period-basis fixture");
    conn
}

/// Rows (by rec id, sorted) and the closed/open footer counts one filter yields.
fn basis_summary(conn: &Connection, filter: &ReportFilter) -> (Vec<i64>, i64, i64) {
    let table = query_reports(conn, filter, "closedate", false, 100)
        .expect("query period-basis Report rows");
    let totals = query_totals(conn, filter).expect("query period-basis Report totals");
    let mut ids = table.rec_ids.clone();
    ids.sort_unstable();
    (ids, totals.quotes.orders, totals.open.orders)
}

/// `report_read/scope.rs::append_open_basis_scope` -- under `PeriodBasis::OpenDate` the period bounds
/// apply to `buydate` for every row, open positions included, in both the row query and the
/// totals query. Bounding `closedate` there instead admits trade 1 (closed today) into "today"
/// and loses trades 1 and 2 from "yesterday"; letting open rows bypass the window (the close-date
/// "window reaches now" rule) admits position 3 into "today".
#[test]
fn open_date_basis_places_every_row_by_its_open_time_in_rows_and_totals() {
    let now = crate::util::now_unix_ms_i64().div_euclid(1_000);
    let conn = period_basis_fixture(now);
    let today = |basis| ReportFilter {
        date_from: Some(now - 3_600),
        date_to: Some(now + 3_600),
        rows: RowScope::ClosedAndOpenIfCurrent,
        period_basis: basis,
        ..ReportFilter::default()
    };
    let yesterday = |basis| ReportFilter {
        date_from: Some(now - 86_400 - 3_600),
        date_to: Some(now - 86_400 + 3_600),
        rows: RowScope::ClosedAndOpenIfCurrent,
        period_basis: basis,
        ..ReportFilter::default()
    };

    assert_eq!(
        basis_summary(&conn, &today(PeriodBasis::CloseDate)),
        (vec![1, 3, 4], 1, 2),
        "close basis: today's close plus every open position while the window reaches now"
    );
    assert_eq!(
        basis_summary(&conn, &today(PeriodBasis::OpenDate)),
        (vec![4], 0, 1),
        "open basis: only the position opened today belongs to today"
    );
    assert_eq!(
        basis_summary(&conn, &yesterday(PeriodBasis::OpenDate)),
        (vec![1, 2, 3], 2, 1),
        "open basis: both trades and the position opened yesterday belong to yesterday"
    );
    assert_eq!(
        basis_summary(&conn, &yesterday(PeriodBasis::CloseDate)),
        (vec![2], 1, 2),
        "close basis: only yesterday's close in the rows; an ended window admits no open row; the close-basis open footer stays the fleet-wide live tally"
    );
}

/// `PeriodBasis::default()` must stay `CloseDate`: every stored filter and every caller that
/// never names a basis has always meant the close date. Defaulting to `OpenDate` changes the
/// default filter's rows and totals on this fixture.
#[test]
fn default_period_basis_is_byte_for_byte_the_close_date_result() {
    let now = crate::util::now_unix_ms_i64().div_euclid(1_000);
    let conn = period_basis_fixture(now);
    for (from, to) in [
        (now - 3_600, now + 3_600),
        (now - 86_400 - 3_600, now - 86_400 + 3_600),
    ] {
        let default = ReportFilter {
            date_from: Some(from),
            date_to: Some(to),
            rows: RowScope::ClosedAndOpenIfCurrent,
            ..ReportFilter::default()
        };
        let close = ReportFilter {
            period_basis: PeriodBasis::CloseDate,
            ..default.clone()
        };
        let default_table = query_reports(&conn, &default, "closedate", false, 100)
            .expect("query default-basis rows");
        let close_table =
            query_reports(&conn, &close, "closedate", false, 100).expect("query close-basis rows");
        assert_eq!(default_table.rows, close_table.rows);
        assert_eq!(default_table.rec_ids, close_table.rec_ids);
        assert_eq!(basis_summary(&conn, &default), basis_summary(&conn, &close));
    }
}

/// Coin fixture for the Report coin field: a short ticker, its superstrings, its contract tails,
/// and two coins that differ only where `_` would act as a LIKE wildcard.
fn coin_fixture() -> Connection {
    let conn = Connection::open_in_memory().expect("open coin fixture");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL,
             core_name TEXT,
             newrecid INTEGER NOT NULL,
             closedate INTEGER,
             coin TEXT
         );
         INSERT INTO orders_rep VALUES
             (1, 'A', 1, 10, 'IO'),
             (1, 'A', 2, 10, 'BIO'),
             (1, 'A', 3, 10, 'IOTA'),
             (1, 'A', 4, 10, 'IO_RP'),
             (1, 'A', 5, 10, 'IO_0925'),
             (1, 'A', 6, 10, 'A_B'),
             (1, 'A', 7, 10, 'AXB'),
             (1, 'A', 8, 10, 'A_B_0925'),
             (1, 'A', 9, 10, 'AXBX0925');",
    )
    .expect("seed coin fixture");
    conn
}

/// Record ids the Report returns for one raw coin field value, ascending.
fn coin_hits(conn: &Connection, raw: &str) -> Vec<i64> {
    let filter = ReportFilter {
        coin: raw.to_string(),
        ..ReportFilter::default()
    };
    let mut ids = query_reports(conn, &filter, "coin", false, 100)
        .expect("query the coin fixture")
        .rec_ids;
    ids.sort_unstable();
    ids
}

/// Dropping the trailing-space check in `report_read/scope.rs:build_where` returns BIO and IOTA for
/// `io `; applying it to a value without the space narrows today's substring search.
#[test]
fn trailing_space_selects_the_exact_ticker_and_keeps_substring_otherwise() {
    let conn = coin_fixture();
    assert_eq!(coin_hits(&conn, "io"), vec![1, 2, 3, 4, 5]);
    assert_eq!(coin_hits(&conn, "io "), vec![1, 4, 5]);
    assert_eq!(coin_hits(&conn, "IO "), vec![1, 4, 5]);
    // A leading space alone stays a substring search.
    assert_eq!(coin_hits(&conn, " io"), vec![1, 2, 3, 4, 5]);
    // Spaces only select nothing special: an empty filter.
    assert_eq!(coin_hits(&conn, "  ").len(), 9);
}

/// Matching only `coin = ?` in exact mode drops the `IO_RP` / `IO_0925` contract tails; a tail
/// pattern without the `\_` separator admits `IOTA`.
#[test]
fn exact_ticker_keeps_contract_tails_only() {
    let conn = coin_fixture();
    assert_eq!(coin_hits(&conn, "io_rp "), vec![4]);
    assert!(!coin_hits(&conn, "io ").contains(&3));
}

/// Without `escape_like`, `a_b ` would treat `_` as any character and match `AXB` and
/// `AXBX0925`.
#[test]
fn exact_ticker_escapes_like_wildcards() {
    let conn = coin_fixture();
    assert_eq!(coin_hits(&conn, "a_b "), vec![6, 8]);
    assert_eq!(coin_hits(&conn, "axb "), vec![7]);
    assert_eq!(coin_hits(&conn, "a%b "), Vec::<i64>::new());
}

/// The exact flag reads the untrimmed value: only a trailing space counts.
#[test]
fn report_coin_is_exact_reads_only_a_trailing_space() {
    assert!(super::report_coin_is_exact("io "));
    assert!(super::report_coin_is_exact(" io "));
    assert!(!super::report_coin_is_exact("io"));
    assert!(!super::report_coin_is_exact(" io"));
    assert!(!super::report_coin_is_exact("io ta"));
    assert!(!super::report_coin_is_exact(" "));
}

/// One synthetic trade of the strategy-name parity fixture.
///
/// Fields: coin label (the row's identity in every expectation), core, stored strategy id.
const PARITY_TRADES: [(&str, i64, Option<i64>); 10] = [
    ("EMA", 1, Some(1)),
    ("HOOK", 1, Some(2)),
    ("CYR", 1, Some(3)),
    ("LIT", 1, Some(4)),
    ("STR", 1, Some(5)),
    ("TST", 1, Some(6)),
    // Manual trade: strategy id 0.
    ("MAN0", 1, Some(0)),
    // Manual trade: no strategy id at all.
    ("MANNULL", 1, None),
    // A strategy id the metadata table has never heard of.
    ("UNK", 1, Some(99)),
    // Core 2 reuses id 1, but core 2 has no strategy rows: core 1's name for id 1 is not its own.
    ("OTHER", 2, Some(1)),
];

/// Strategy names of core 1 in the parity fixture, keyed by the coin label of the trade run by
/// that strategy (strategy ids are 1..=6 in this order).
const PARITY_NAMES: [(&str, &str); 6] = [
    ("EMA", "EMA_Fast [AB12]"),
    ("HOOK", "Hook_M1 [Я7]"),
    ("CYR", "Стратегия_1"),
    ("LIT", "100%_a\\b"),
    ("STR", "Straße_x"),
    ("TST", "My TEST one"),
];

/// Every coin label of [`PARITY_TRADES`], for the cases that select everything.
const PARITY_ALL: &[&str] = &[
    "EMA", "HOOK", "CYR", "LIT", "STR", "TST", "MAN0", "MANNULL", "UNK", "OTHER",
];

/// The ONE case table of the strategy-name syntax: mask text -> the coin labels of the trades every
/// window must show. Written out literally; nothing here is computed by the code under test.
///
/// A positive query drops manual, sid-0, unknown-strategy and other-core rows; an exclusion-only
/// query keeps them; a mask with no word selects everything.
const PARITY_CASES: [(&str, &[&str]); 17] = [
    ("[????]", &["EMA"]),
    ("[*]", &["EMA", "HOOK"]),
    ("h*k [??], [a???] !ema", &["HOOK"]),
    (
        "![*]",
        &[
            "CYR", "LIT", "STR", "TST", "MAN0", "MANNULL", "UNK", "OTHER",
        ],
    ),
    ("ema", &["EMA"]),
    ("ema, hook", &["EMA", "HOOK"]),
    ("СТРАТЕГИЯ", &["CYR"]),
    ("%", &["LIT"]),
    ("\\", &["LIT"]),
    ("strasse", &["STR"]),
    ("test one", &["TST"]),
    ("ema one", &[]),
    (
        "!test",
        &[
            "EMA", "HOOK", "CYR", "LIT", "STR", "MAN0", "MANNULL", "UNK", "OTHER",
        ],
    ),
    (
        "!ema !hook",
        &[
            "CYR", "LIT", "STR", "TST", "MAN0", "MANNULL", "UNK", "OTHER",
        ],
    ),
    ("e !ema", &["STR", "TST"]),
    (",", PARITY_ALL),
    (" ! ", PARITY_ALL),
];

/// Builds the typed trade table of [`PARITY_TRADES`], with or without the attached strategy names.
fn parity_fixture(with_strategies: bool) -> Connection {
    let conn = Connection::open_in_memory().expect("open parity database");
    super::super::init_db(&conn).expect("initialize report database");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL,
             core_name TEXT NOT NULL,
             newrecid INTEGER NOT NULL,
             closedate INTEGER,
             profitbtc REAL,
             coin TEXT,
             strategyid INTEGER,
             deleted INTEGER,
             isshort INTEGER,
             emulator INTEGER,
             basecurrency INTEGER,
             channelname TEXT,
             signaltype TEXT,
             PRIMARY KEY (core_uid, newrecid)
         );",
    )
    .expect("create parity trades");
    for (index, (coin, core, strategy_id)) in PARITY_TRADES.iter().enumerate() {
        conn.execute(
            "INSERT INTO orders_rep VALUES (?1, 'CORE', ?2, ?3, 1.0, ?4, ?5, 0, 0, 0, 1, '', '')",
            params![
                core,
                index as i64 + 1,
                200 + index as i64,
                coin,
                strategy_id
            ],
        )
        .expect("insert parity trade");
    }
    if with_strategies {
        conn.execute_batch(
            "ATTACH DATABASE ':memory:' AS strat;
             CREATE TABLE strat.strategies (
                 core_uid INTEGER NOT NULL,
                 strategy_id INTEGER NOT NULL,
                 name TEXT NOT NULL,
                 deleted INTEGER NOT NULL
             );",
        )
        .expect("attach parity strategies");
        for (index, (_, name)) in PARITY_NAMES.iter().enumerate() {
            conn.execute(
                "INSERT INTO strat.strategies VALUES (1, ?1, ?2, 0)",
                params![index as i64 + 1, name],
            )
            .expect("insert parity strategy");
        }
    }
    conn
}

/// Coin labels the Report shows for one strategy-name mask.
fn report_coins(conn: &Connection, mask: &str) -> std::collections::BTreeSet<String> {
    let filter = ReportFilter {
        rows: RowScope::Closed,
        strategy_name_mask: mask.to_string(),
        ..ReportFilter::default()
    };
    let table = query_reports(conn, &filter, "closedate", false, 100).expect("masked Report read");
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
            value => panic!("expected coin text, got {value:?}"),
        })
        .collect()
}

/// Coin labels the Analytics source selects for one strategy-name mask.
fn analytics_coins(conn: &Connection, mask: &str) -> std::collections::BTreeSet<String> {
    let query = crate::db::analytics::Query {
        from: 0,
        to: i64::MAX,
        strategy_name_mask: mask.to_string(),
        ..Default::default()
    };
    let source = crate::db::analytics::unified_from(conn, &query)
        .expect("masked Analytics source")
        .expect("Analytics source is ready");
    let mut statement = conn
        .prepare(&format!("SELECT o.coin FROM {source}"))
        .expect("prepare masked Analytics source");
    statement
        .query_map(params![0_i64, i64::MAX], |row| row.get::<_, String>(0))
        .expect("read masked Analytics source")
        .map(|coin| coin.expect("coin label"))
        .collect()
}

/// Expected coin set of one [`PARITY_CASES`] row.
fn parity_expected(expected: &[&str]) -> std::collections::BTreeSet<String> {
    expected.iter().map(|coin| (*coin).to_string()).collect()
}

/// `report_read::append_strategy_name_mask`'s exclusion-only branch (and `StrategyMask::term`'s
/// `Exclude` arm) must agree with `StrategyQuery::matches` and with each other on one literal case
/// table: a positive query drops manual, unknown and other-core rows, an exclusion-only query
/// keeps them.
///
/// Breakage: making the exclusion-only branch emit the positive `EXISTS ... = 1` shape drops every
/// manual trade from the Report for `!test`; the same edit on the Analytics `Exclude` arm does it
/// there. Consequence: `!test` in the Report or Analytics hides every manual trade that the
/// Strategies tree keeps listing as "not test".
#[test]
fn strategy_name_masks_select_the_same_rows_in_report_analytics_and_rust() {
    let conn = parity_fixture(true);
    for (mask, expected) in PARITY_CASES {
        let want = parity_expected(expected);
        assert_eq!(report_coins(&conn, mask), want, "Report, mask {mask:?}");
        assert_eq!(
            analytics_coins(&conn, mask),
            want,
            "Analytics, mask {mask:?}"
        );
        let query = crate::strategy_query::StrategyQuery::parse(mask);
        for (coin, name) in PARITY_NAMES {
            assert_eq!(
                query.matches(name),
                want.contains(coin),
                "StrategyQuery on {name:?}, mask {mask:?}"
            );
        }
    }
}

/// A mask that parses to no word must need no strategy metadata, while any real query still fails
/// closed without it.
///
/// Breakage: resolving the mask before checking it parses empty makes `,` or `!` fail closed, and
/// letting a real query through without metadata broadens it to every trade. Consequence: a stray
/// comma in the search box empties the Report, or a missing strategies file shows unfiltered totals.
#[test]
fn a_wordless_mask_needs_no_metadata_but_a_real_query_fails_closed() {
    let conn = parity_fixture(false);
    let all = parity_expected(PARITY_ALL);
    for mask in [",", " ! ", " , ,"] {
        assert_eq!(report_coins(&conn, mask), all, "Report, mask {mask:?}");
        assert_eq!(
            analytics_coins(&conn, mask),
            all,
            "Analytics, mask {mask:?}"
        );
    }
    for mask in ["ema", "!test"] {
        assert!(
            report_coins(&conn, mask).is_empty(),
            "Report, mask {mask:?}"
        );
        assert!(
            analytics_coins(&conn, mask).is_empty(),
            "Analytics, mask {mask:?}"
        );
    }
}

pub(super) mod seeks;

mod ascending_ties;
mod enabled_only;
mod historical_axis;
mod scale;
mod sqlite_merge;
mod unarchived;

/// The bot's and the Mini App's reads never ask for the one column whose spend basis is measured
/// by scanning the whole replica; the Report table keeps it.
#[test]
fn bot_reads_leave_out_the_column_that_scans_the_replica() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE orders_rep (core_uid INTEGER, newrecid INTEGER, closedate INTEGER,
             profitbtc REAL, spentbtc REAL, lev REAL)",
    )
    .unwrap();
    let named = |cols: &[String]| cols.iter().any(|col| col == super::PROFIT_ABS_COLUMN);
    assert!(named(&super::display_columns(&conn).unwrap()));
    let filter = ReportFilter::default();
    assert!(!named(
        &super::query_mini_trades(&conn, &filter, 5).unwrap().cols
    ));
    assert!(!named(
        &super::query_notify_trades(&conn, &filter, 5).unwrap().cols
    ));
}

/// The floor of a newest-first read comes from the close index alone, never from table rows.
#[test]
fn the_newest_close_floor_reads_only_its_index() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE orders_rep (core_uid INTEGER, newrecid INTEGER, closedate INT, coin TEXT,
             PRIMARY KEY (core_uid, newrecid));
         CREATE INDEX idx_rep_closedate ON orders_rep(closedate);
         CREATE INDEX idx_rep_core_close ON orders_rep(core_uid, closedate);
         INSERT INTO orders_rep VALUES (1,1,100,'XALPHA'),(2,1,300,'XALPHA'),(1,2,200,'XALPHA'),
             (1,3,0,'XALPHA'),(1,4,NULL,'XALPHA');",
    )
    .unwrap();
    let plan: Vec<String> = conn
        .prepare(&format!(
            "EXPLAIN QUERY PLAN {}",
            super::nth_newest_close_sql("orders_rep")
        ))
        .unwrap()
        .query_map([1], |row| row.get(3))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        plan,
        ["SEARCH orders_rep USING COVERING INDEX idx_rep_closedate (closedate>?)"]
    );
    let nth = |n| super::nth_newest_close(&conn, n).unwrap();
    assert_eq!([nth(0), nth(2), nth(3)], [Some(300), Some(100), None]);
}
