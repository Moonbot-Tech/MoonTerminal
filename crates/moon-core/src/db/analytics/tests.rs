//! Summary, Strategies, and quote-scope analytics regression tests.

mod real_data;

use super::super::test_support::{
    build_replica, build_replica_multi_core, corrupt_leaf_page, remove_db, spread_rows, temp_db,
};
use super::super::valuation::CoverageAggregateRow;
use super::super::{QuoteCurrency, SideFilter};
use super::*;
use crate::db::test_support::healthy as healthy_fixture;

/// Frozen pre-normalization quote aggregate, independently retaining the original SQL shape.
///
/// The oracle exercises the public coverage builder; the new path consumes explicit normalized
/// expressions instead. Comparing complete results catches stale-cache and unknown-quote drift.
fn unfenced_quote_breakdown(conn: &Connection, q: &Query) -> QuoteBreakdown {
    use rusqlite::types::Value;
    let sources = super::super::read_sources_res(conn).unwrap();
    let mask = query::StrategyMask::resolve(conn, q).unwrap();
    let axis = q.resolved_axis_sql(conn).unwrap();
    let period = q.period_predicate_on(&axis, "r");
    let attached = super::super::valuation::is_attached(conn);
    let mut groups = Vec::new();
    let mut coverage = super::super::valuation::CoverageAggregate::default();
    for src in sources {
        if !src.cols.contains("closedate") || !src.cols.contains("profitbtc") {
            continue;
        }
        let sid = effective_sid_expr("r", &src.cols, strategies_attached(conn));
        let attribution =
            query::liquidation_attribution_available(&src.cols, strategies_attached(conn));
        let (quote, group_by) = super::super::quote::trusted_quote_group("r", &src.cols);
        let valuation = super::super::valuation::projection(
            q.valuation,
            attached,
            "r",
            &src.cols,
            super::super::report_read::source_partition(&src),
        );
        let joins = valuation.as_ref().map(|v| v.joins.as_str()).unwrap_or("");
        let columns = valuation
            .as_ref()
            .map(|v| format!(", {}", v.aggregate_columns()))
            .unwrap_or_default();
        let sql = q
            .where_branches(&period, &src.cols, &sid, Some("r"), attribution, &mask)
            .iter()
            .map(|predicate| {
                format!(
                    "SELECT {quote}, COALESCE(SUM({}),0.0), COUNT(*) {columns}
                 FROM {} r{joins} WHERE {predicate}{group_by}",
                    super::super::quote::settled_amount_expr("r", &src.cols, "profitbtc"),
                    src.table
                )
            })
            .collect::<Vec<_>>()
            .join(" UNION ALL ");
        let mut statement = conn.prepare(&sql).unwrap();
        let mut rows = statement.query(rusqlite::params![q.from, q.to]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            groups.push((
                super::super::quote::report_ordinal_from_value(&row.get::<_, Value>(0).unwrap()),
                row.get::<_, f64>(1).unwrap(),
                row.get::<_, i64>(2).unwrap(),
            ));
            if valuation.is_some() {
                coverage.add_row(row, 3).unwrap();
            }
        }
    }
    let totals = QuoteBreakdown::from_groups(groups);
    if attached || q.valuation == super::super::valuation::ValuationMode::Current {
        totals.with_valuation(coverage.finish())
    } else {
        totals
    }
}

/// Computing coverage against normalized columns must preserve raw storage and cache freshness.
/// A normalized quote substituted into a raw storage check would incorrectly accept text money.
/// Both fenced Analytics reads and the flattenable monitor path must match the frozen SQL oracle.
/// Pin cache health, rates and their clock so parallel tests cannot change the comparison input.
#[test]
fn normalized_quote_breakdown_matches_unfenced_sql() {
    use super::super::valuation::{ALGORITHM_VERSION, ValuationMode};
    let _health = super::super::valuation::test_health_guard();
    let _rates = super::super::valuation::pin_current_rates();
    let path = temp_db("normalized-coverage-parity");
    let conn = build_replica_multi_core(
        &path,
        &[
            (1, 10_000, 3.0, "XALPHA"),
            (2, 11_000, -2.0, "XALPHA"),
            (1, 8_000, 5.0, "XALPHA"),
            (2, 12_000, 3.0, "XALPHA"),
            (2, 13_000, 4.0, "XALPHA"),
            (3, 1_800_000_000, 0.5, "UNI_RP"),
            (3, 1_800_000_060, -0.01, "UNI_RP"),
        ],
    );
    conn.execute_batch(
        "ALTER TABLE orders_rep ADD COLUMN channelname TEXT;
         ALTER TABLE orders_rep ADD COLUMN signaltype TEXT;
         ALTER TABLE orders_rep ADD COLUMN fname TEXT;
         ALTER TABLE orders_rep ADD COLUMN sellreason TEXT;
         ALTER TABLE orders_rep ADD COLUMN buyprice REAL;
         UPDATE orders_rep SET core_name='CORE_A';
         UPDATE orders_rep SET profitbtc='3x' WHERE newrecid=4;
         UPDATE orders_rep SET spentbtc='100x' WHERE newrecid=5;
         UPDATE orders_rep SET fname='Pump_USD-UNI_RP_UNIT_01', buyprice=10 WHERE newrecid=6;
         UPDATE orders_rep SET fname='', sellreason='LIQUIDATION', buyprice=10 WHERE newrecid=7;
         UPDATE orders_rep SET channelname='LIQUIDATION', signaltype='UNIT_01', strategyid=0 WHERE newrecid=2;
         ATTACH ':memory:' AS strat;
         CREATE TABLE strat.strategies(core_uid INTEGER, strategy_id INTEGER, name TEXT,
             deleted INTEGER, checked INTEGER);
         CREATE TABLE strat.strategy_versions(core_uid INTEGER, strategy_id INTEGER,
             valid_from INTEGER, valid_to INTEGER, raw_json TEXT);
         INSERT INTO strat.strategies VALUES(1,7,'UNIT_01',1,0);"
    ).unwrap();
    super::super::rep::core_offset::ensure_table(&conn).unwrap();
    super::super::rep::core_offset::store_segment(&conn, 1, 0, 3600, 0, "UNIT_01").unwrap();
    assert_eq!(
        conn.query_row(
            "SELECT typeof(profitbtc) FROM orders_rep WHERE newrecid=4",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "text"
    );
    assert_eq!(
        conn.query_row(
            "SELECT typeof(spentbtc) FROM orders_rep WHERE newrecid=5",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "text"
    );
    let sources = super::super::read_sources_res(&conn).unwrap();
    super::super::quote::learn_coin_m_cores(&conn, &sources);
    let source = sources.iter().find(|s| s.table == "orders_rep").unwrap();
    let settled = super::super::quote::settled_amount_expr("r", &source.cols, "profitbtc");
    let corrected: f64 = conn
        .query_row(
            &format!("SELECT {settled} FROM orders_rep r WHERE newrecid=7"),
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!((corrected + 0.1).abs() < 1e-12);
    let cache_path = path.with_file_name("normalized-valuation.sqlite");
    remove_db(&cache_path);
    drop(super::super::valuation::open_store(&cache_path).unwrap());
    conn.execute(
        "ATTACH DATABASE ?1 AS valuation",
        [cache_path.to_str().unwrap()],
    )
    .unwrap();
    for quote in ["1", "8", "8.5", "'unknown'", "NULL"] {
        conn.execute_batch(&format!(
            "UPDATE orders_rep SET basecurrency={quote} WHERE newrecid=2"
        ))
        .unwrap();
        conn.execute("DELETE FROM valuation.trade_values", [])
            .unwrap();
        conn.execute(
            "INSERT INTO valuation.trade_values(source_kind,core_uid,row_id,algorithm_version,
                closedate,quote_ordinal,profit_quote,spent_quote,rate_minute_utc,rate_usdt,
                profit_usdt,spent_usdt,valued_at_ms)
             SELECT 0,core_uid,newrecid,?1,closedate,basecurrency,profitbtc,spentbtc,
                (closedate/60)*60,0.999,profitbtc*0.999,spentbtc*0.999,1 FROM orders_rep
             WHERE typeof(basecurrency)='integer' AND basecurrency BETWEEN 0 AND 20",
            [ALGORITHM_VERSION],
        )
        .unwrap();
        for stale in [false, true] {
            if stale {
                conn.execute("UPDATE valuation.trade_values SET profit_quote=999", [])
                    .unwrap();
            }
            for valuation in [ValuationMode::Historical, ValuationMode::Current] {
                for metric in [ProfitMetric::Quote, ProfitMetric::Percent] {
                    for all in [false, true] {
                        let mut query = Query {
                            from: if all { -1 } else { 6000 },
                            to: 2_000_000_000,
                            prefer_usdt: true,
                            metric,
                            valuation,
                            axis: super::super::ReportAxis::from_measured(
                                std::collections::HashMap::from([(
                                    1,
                                    vec![super::super::OffsetSegment {
                                        from_utc: 0,
                                        offset_secs: 3600,
                                    }],
                                )]),
                                jiff::tz::TimeZone::UTC,
                            ),
                            ..Default::default()
                        };
                        query.floor_all_history();
                        let mut old = unfenced_quote_breakdown(&conn, &query);
                        // The frozen projection has no trade column. Every fixture row is a trade.
                        old.traded_volume.eligible_orders = old.orders;
                        let new = quote_breakdown_on(&conn, &query).unwrap();
                        assert_eq!(format!("{old:?}"), format!("{new:?}"));
                        let monitor = query::quote_breakdown_unfenced_on(&conn, &query).unwrap();
                        assert_eq!(format!("{old:?}"), format!("{monitor:?}"));
                        assert_eq!(new.orders, if all { 7 } else { 6 });
                        if !all {
                            conn.execute("UPDATE core_time_offset SET offset_secs=0", [])
                                .unwrap();
                            let unshifted = quote_breakdown_on(&conn, &query).unwrap();
                            assert_eq!(unshifted.orders, 7);
                            conn.execute("UPDATE core_time_offset SET offset_secs=3600", [])
                                .unwrap();
                        }
                    }
                }
            }
        }
    }
    drop(conn);
    remove_db(&path);
    remove_db(&cache_path);
}

/// Dividing by a drawdown displayed as zero produces a misleading recovery KPI;
/// rounding the denominator before division also changes otherwise valid ratios.
#[test]
fn recovery_factor_requires_a_visible_finite_drawdown() {
    for max_dd in [
        0.0,
        0.0049,
        -0.0049,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ] {
        let stats = PeriodStats {
            profit: 12.0,
            max_dd,
            ..Default::default()
        };
        assert_eq!(stats.recovery_factor(), None);
    }
    let stats = PeriodStats {
        profit: 12.0,
        max_dd: 4.0,
        ..Default::default()
    };
    assert_eq!(stats.recovery_factor(), Some(3.0));
    let stats = PeriodStats {
        profit: 0.02,
        max_dd: 0.005,
        ..Default::default()
    };
    assert_eq!(stats.recovery_factor(), Some(4.0));
}

/// Build the minimal real-trade query used by analytics regression tests.
fn q(from: i64, to: i64) -> Query {
    Query {
        axis: crate::db::ReportAxis::from_measured(Default::default(), jiff::tz::TimeZone::UTC),
        previous_period_basis: Default::default(),
        from,
        to,
        cores: Vec::new(),
        side: SideFilter::All,
        emulator: Some(false),
        strategies: Vec::new(),
        strategy_name_mask: String::new(),
        metric: Default::default(),
        valuation: Default::default(),
        prefer_usdt: false,
        core_names: Default::default(),
    }
}

/// A fresh hiding-preset read must discover core 99 before aggregation, not after publishing a
/// configured-only total. Resolving scope from `q.cores` alone keeps the old 5 instead of 12 and
/// also wrongly admits the deliberately hidden configured core if the hidden ids are ignored.
#[test]
fn analytics_first_scoped_read_includes_replica_only_core() {
    let path = temp_db("first-scoped-replica-core");
    let conn = build_replica_multi_core(
        &path,
        &[
            (1, 1_700_000_000, 5.0, "XALPHA"),
            (2, 1_700_000_001, 1_000.0, "XALPHA"),
            (99, 1_700_000_002, 7.0, "XALPHA"),
        ],
    );
    let mut query = q(1_699_999_999, 1_700_000_010);
    query.cores = vec![1];

    let result =
        summary_data_on(&conn, &query, true, Some(&[2])).expect("first scoped Analytics read");
    let Ok(ProfitScope::Comparable { data, .. }) = result.data else {
        panic!("single-quote fixture must be comparable");
    };
    assert_eq!(
        data.cur.n, 2,
        "hidden core 2 stays out; replica core 99 belongs"
    );
    assert_eq!(data.cur.profit, 12.0);
}

/// Measure the complete first compound Summary read at ten cores and 100000 synthetic deals.
#[test]
#[ignore = "synthetic first-read timing probe"]
fn analytics_first_scoped_read_scale_probe() {
    let path = temp_db("first-scoped-read-scale");
    let conn = build_replica_multi_core(
        &path,
        &[
            (11, 1_700_100_000, 1_000.0, "XALPHA"),
            (99, 1_700_100_001, 7.0, "XALPHA"),
        ],
    );
    conn.execute_batch(
        "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<100000)
         INSERT INTO orders_rep (core_uid, core_name, newrecid, closedate, buydate,
             profitbtc, spentbtc, coin, strategyid, isshort, emulator, deleted, basecurrency)
         SELECT x%10+1, 'CORE_A', x, 1700000000+x, 1700000000+x-300,
             (x%7)-3.0, 100.0, 'XALPHA', 7, 0, 0, 0, 1 FROM n;",
    )
    .expect("seed heavy first-read fixture");
    let mut query = q(1_700_000_000, 1_700_100_010);
    query.cores = (1..=10).collect();
    let mut samples = Vec::new();
    for _ in 0..6 {
        let started = std::time::Instant::now();
        let scope = read_core_scope(&conn, &query, true, Some(&[11]));
        let query = scope.query(&query);
        std::hint::black_box(summary_on(&conn, query.as_ref(), false, false).unwrap());
        std::hint::black_box(undated_closes_on(&conn, query.as_ref()).unwrap());
        std::hint::black_box(scope.cores.unwrap().unwrap());
        samples.push(started.elapsed().as_secs_f64() * 1_000.0);
    }
    samples.sort_by(f64::total_cmp);
    println!(
        "[timing] analytics open_to_first_result: {:.3} ms",
        samples[samples.len() / 2]
    );
}

/// A single-day period switches the series grid to HOURS with no holes, so the bottom pane of
/// the profit chart draws hourly bars.
#[test]
fn single_day_uses_hourly_grid() {
    let path = temp_db("oneday");
    let day = 1_780_000_000i64 / 86_400 * 86_400;
    // Four trades spread across three different hours of ONE day.
    let conn = build_replica(
        &path,
        &[
            (day + 3_600, 10.0, "BTCUSDT"),
            (day + 3_700, -4.0, "BTCUSDT"),
            (day + 7_200, 6.0, "ETHUSDT"),
            (day + 18_000, -2.0, "ETHUSDT"),
        ],
    );

    let scoped = summary_on(&conn, &q(day, day + 86_400), false, false).expect("healthy DB reads");
    let s = scoped.data().expect("single-quote summary is comparable");
    assert_eq!(s.bucket_secs, 3_600, "a day or less → hourly grid");
    // The grid steps by exactly an hour with no holes (empty hours are zero-filled —
    // a chart's X axis has to be continuous), and three of them hold the trades.
    assert!(
        s.days.windows(2).all(|w| w[1].start - w[0].start == 3_600),
        "grid step must be one hour: {:?}",
        s.days
    );
    assert_eq!(
        s.days.iter().filter(|d| d.trades > 0).count(),
        3,
        "three hours with trades: {:?}",
        s.days
    );

    // A longer period keeps the daily grid.
    let wide_scope =
        summary_on(&conn, &q(day - 86_400, day + 86_400), false, false).expect("reads");
    let wide = wide_scope
        .data()
        .expect("single-quote wide summary is comparable");
    assert_eq!(wide.bucket_secs, 86_400, "two days → daily grid");

    drop(conn);
    remove_db(&path);
}

/// Replacing Summary's civil-span check with elapsed UTC seconds would classify Warsaw's
/// 25-hour fall-back day as a multi-day period and remove its hourly view.
#[test]
fn fall_back_civil_day_keeps_the_hourly_summary_grid() {
    let path = temp_db("fall-back-day");
    let zone = jiff::tz::TimeZone::get("Europe/Warsaw").unwrap();
    let date = jiff::civil::date(2026, 10, 25);
    let from = crate::util::display_time::day_start(date, &zone).expect("day starts");
    let to =
        crate::util::display_time::day_start(crate::util::display_time::shift_date(date, 1), &zone)
            .expect("next day starts");
    assert_eq!(
        to - from,
        90_000,
        "Warsaw fall-back day has 25 elapsed hours"
    );
    let conn = build_replica(&path, &[(from + 3_600, 5.0, "BTCUSDT")]);
    let mut query = q(from, to);
    query.axis = crate::db::ReportAxis::from_measured(Default::default(), zone);

    let scoped = summary_on(&conn, &query, false, false).expect("healthy DB reads");
    let summary = scoped.data().expect("single-quote summary is comparable");

    assert_eq!(summary.bucket_secs, 3_600);
    drop(conn);
    remove_db(&path);
}

/// Replacing `PreviousPeriodBasis::Elapsed` with the civil-span branch makes a custom Warsaw
/// `02:30-02:30` fall-back selection compare 61 elapsed minutes against only one prior minute.
#[test]
fn ambiguous_custom_range_keeps_an_equal_elapsed_comparison_window() {
    let query = Query {
        axis: crate::db::ReportAxis::from_measured(
            Default::default(),
            jiff::tz::TimeZone::get("Europe/Warsaw").unwrap(),
        ),
        previous_period_basis: PreviousPeriodBasis::Elapsed,
        from: 1_792_888_200, // 2026-10-25 02:30 CEST, the first occurrence.
        to: 1_792_891_860,   // 2026-10-25 02:31 CET, after the selected later minute.
        ..Default::default()
    };

    assert_eq!(query.to - query.from, 3_660);
    assert_eq!(previous_period_start(&query, 3_660), 1_792_884_540);
}

/// Replacing the civil basis with elapsed subtraction moves the comparison of Warsaw's 25-hour
/// fall-back day to 23:00 on the previous date instead of the previous civil midnight.
#[test]
fn fall_back_day_comparison_still_starts_at_the_previous_civil_midnight() {
    let query = Query {
        axis: crate::db::ReportAxis::from_measured(
            Default::default(),
            jiff::tz::TimeZone::get("Europe/Warsaw").unwrap(),
        ),
        previous_period_basis: PreviousPeriodBasis::Civil,
        from: 1_792_879_200, // 2026-10-25 00:00 CEST.
        to: 1_792_969_200,   // 2026-10-26 00:00 CET.
        ..Default::default()
    };

    assert_eq!(query.to - query.from, 90_000);
    assert_eq!(previous_period_start(&query, 90_000), 1_792_792_800);
}

/// A healthy replica retains exact summary metrics and empty-period semantics.
#[test]
fn healthy_summary_exact_values() {
    let path = temp_db("healthy");
    // Four same-day trades: +10, -4, +6, -2 => profit 10 and two wins.
    let day = healthy_fixture::DAY;
    let conn = build_replica(&path, &healthy_fixture::TRADES);

    let scoped = summary_on(&conn, &q(day - 86_400, day + 86_400), false, true)
        .expect("healthy database must remain readable");
    let s = scoped.data().expect("single-quote summary is comparable");
    assert_eq!(s.cur.n, 4);
    assert_eq!(s.cur.wins, 2);
    assert_eq!(s.cur.losses, 2);
    assert!(
        (s.cur.profit - 10.0).abs() < 1e-9,
        "profit={}",
        s.cur.profit
    );
    assert!((s.cur.winrate() - 50.0).abs() < 1e-9);
    // Profit factor is total wins divided by total losses: 16 / 6.
    assert!((s.cur.pf - 16.0 / 6.0).abs() < 1e-9, "pf={}", s.cur.pf);
    // Cumulative profit 10 -> 6 -> 12 -> 10 has a maximum drawdown of 4.
    assert!((s.cur.max_dd - 4.0).abs() < 1e-9, "max_dd={}", s.cur.max_dd);
    assert!((s.cur.avg - 2.5).abs() < 1e-9);
    assert_eq!(s.coins.len(), 2, "two coins");
    assert_eq!(s.cores, vec![(1u64, "CORE-A".to_string())]);
    assert_eq!(s.best.len(), 4);

    // A genuinely empty period succeeds with zero counters.
    let empty_scope = summary_on(&conn, &q(day - 10 * 86_400, day - 9 * 86_400), false, false)
        .expect("an empty period is a successful read");
    let empty = empty_scope.data().expect("empty scope retains empty data");
    assert_eq!(empty.cur.n, 0);

    drop(conn);
    remove_db(&path);
}

/// Splitting `analytics/summary_stream.rs:read` back into independent current-period queries, or
/// changing any accumulator rule, must differ from this independently calculated complete
/// Summary snapshot and expose inconsistent KPI, ranking, group, or chart values to the user.
#[test]
fn one_current_stream_preserves_every_summary_field() {
    let conn = Connection::open_in_memory().expect("in-memory database");
    conn.execute_batch(
        r#"CREATE TABLE orders_rep(
            core_uid INTEGER, core_name TEXT, coin TEXT, isshort INTEGER,
            buydate INTEGER, closedate INTEGER, profitbtc REAL, strategyid INTEGER,
            emulator INTEGER, spentbtc REAL, basecurrency INTEGER
         );
         ATTACH ':memory:' AS strat;
         CREATE TABLE strat.strategies(
            core_uid INTEGER, strategy_id INTEGER, name TEXT, deleted INTEGER, checked INTEGER
         );
         CREATE TABLE strat.strategy_versions(
            core_uid INTEGER, strategy_id INTEGER, valid_to INTEGER, raw_json TEXT
         );
         INSERT INTO strat.strategies VALUES (1, 7, 'Seven', 0, 1);
         INSERT INTO strat.strategies VALUES (2, 8, 'Eight', 1, 1);
         INSERT INTO strat.strategy_versions VALUES (
            1, 7, NULL,
            '{"SignalType":"Pump","LastEditDate":"2026-08-01","CoinsBlackList":"BTC,btc_rp","CoinsWhiteList":"ETH"}'
         );
         INSERT INTO strat.strategy_versions VALUES (
            2, 8, NULL,
            '{"SignalType":"Dump","LastEditDate":"2026-08-02","CoinsBlackList":"SOL"}'
         );"#,
    )
    .expect("summary fixture schema");
    let day = 1_800_000_000i64.div_euclid(86_400) * 86_400;
    let rows = [
        (
            1,
            "alpha",
            "BTC",
            0,
            day - 3_660,
            day - 3_600,
            3.0,
            7,
            100.0,
        ),
        (
            1,
            "alpha",
            "BTC",
            0,
            day + 3_540,
            day + 3_600,
            10.0,
            7,
            100.0,
        ),
        (
            1,
            "alpha",
            "BTC",
            1,
            day + 3_640,
            day + 3_700,
            -4.0,
            7,
            100.0,
        ),
        (2, "beta", "ETH", 0, day + 7_140, day + 7_200, 6.0, 8, 200.0),
        (
            2,
            "beta",
            "ETH",
            1,
            day + 17_940,
            day + 18_000,
            -2.0,
            8,
            200.0,
        ),
    ];
    for row in rows {
        conn.execute(
            "INSERT INTO orders_rep VALUES (?1,?2,?3,?4,?5,?6,?7,?8,0,?9,1)",
            rusqlite::params![
                row.0, row.1, row.2, row.3, row.4, row.5, row.6, row.7, row.8
            ],
        )
        .expect("summary fixture row");
    }
    let actual = summary_on(&conn, &q(day, day + 86_400), true, false)
        .expect("single-stream summary")
        .data()
        .expect("USDT fixture is comparable")
        .clone();
    let quote = QuoteScope::Single(QuoteCurrency::usdt());
    let strategy_seven = GroupStat {
        key: "7@1".into(),
        name: "Seven".into(),
        name_is_id: false,
        kind: "Pump".into(),
        core: "alpha".into(),
        cores_n: 1,
        alive: Some(2),
        n: 2,
        profit: 6.0,
        raw_profit: 6.0,
        avg_order: 100.0,
        quote,
        wins: 1,
        pf: 2.5,
        best: 10.0,
        worst: -4.0,
        lastedit: "2026-08-01".into(),
        bl: 1,
        wl: 1,
    };
    let strategy_eight = GroupStat {
        key: "8@2".into(),
        name: "Eight".into(),
        name_is_id: false,
        kind: "Dump".into(),
        core: "beta".into(),
        cores_n: 1,
        alive: Some(0),
        n: 2,
        profit: 4.0,
        raw_profit: 4.0,
        avg_order: 200.0,
        quote,
        wins: 1,
        pf: 3.0,
        best: 6.0,
        worst: -2.0,
        lastedit: "2026-08-02".into(),
        bl: 0,
        wl: 0,
    };
    let expected = Summary {
        cur: PeriodStats {
            n: 4,
            wins: 2,
            losses: 2,
            profit: 10.0,
            pf: 16.0 / 6.0,
            avg: 2.5,
            max_dd: 4.0,
            win_streak: 1,
            loss_streak: 1,
            avg_dur_min: 1.0,
        },
        prev: Some(PeriodStats {
            n: 1,
            wins: 1,
            losses: 0,
            profit: 3.0,
            pf: 99.0,
            avg: 3.0,
            max_dd: 0.0,
            win_streak: 1,
            loss_streak: 0,
            avg_dur_min: 1.0,
        }),
        bucket_secs: 3_600,
        days: vec![
            DayPoint {
                start: day + 3_600,
                profit: 6.0,
                trades: 2,
            },
            DayPoint {
                start: day + 7_200,
                profit: 6.0,
                trades: 1,
            },
            DayPoint {
                start: day + 10_800,
                profit: 0.0,
                trades: 0,
            },
            DayPoint {
                start: day + 14_400,
                profit: 0.0,
                trades: 0,
            },
            DayPoint {
                start: day + 18_000,
                profit: -2.0,
                trades: 1,
            },
        ],
        best: vec![
            TopTrade {
                closedate: day + 3_600,
                coin: "BTC".into(),
                strategy: "Seven".into(),
                strategy_is_id: false,
                strategy_id: "7".into(),
                strategy_alive: Some(2),
                core_name: "alpha".into(),
                profit: 10.0,
                is_short: false,
            },
            TopTrade {
                closedate: day + 7_200,
                coin: "ETH".into(),
                strategy: "Eight".into(),
                strategy_is_id: false,
                strategy_id: "8".into(),
                strategy_alive: Some(0),
                core_name: "beta".into(),
                profit: 6.0,
                is_short: false,
            },
            TopTrade {
                closedate: day + 18_000,
                coin: "ETH".into(),
                strategy: "Eight".into(),
                strategy_is_id: false,
                strategy_id: "8".into(),
                strategy_alive: Some(0),
                core_name: "beta".into(),
                profit: -2.0,
                is_short: true,
            },
            TopTrade {
                closedate: day + 3_700,
                coin: "BTC".into(),
                strategy: "Seven".into(),
                strategy_is_id: false,
                strategy_id: "7".into(),
                strategy_alive: Some(2),
                core_name: "alpha".into(),
                profit: -4.0,
                is_short: true,
            },
        ],
        worst: vec![
            TopTrade {
                closedate: day + 3_700,
                coin: "BTC".into(),
                strategy: "Seven".into(),
                strategy_is_id: false,
                strategy_id: "7".into(),
                strategy_alive: Some(2),
                core_name: "alpha".into(),
                profit: -4.0,
                is_short: true,
            },
            TopTrade {
                closedate: day + 18_000,
                coin: "ETH".into(),
                strategy: "Eight".into(),
                strategy_is_id: false,
                strategy_id: "8".into(),
                strategy_alive: Some(0),
                core_name: "beta".into(),
                profit: -2.0,
                is_short: true,
            },
            TopTrade {
                closedate: day + 7_200,
                coin: "ETH".into(),
                strategy: "Eight".into(),
                strategy_is_id: false,
                strategy_id: "8".into(),
                strategy_alive: Some(0),
                core_name: "beta".into(),
                profit: 6.0,
                is_short: false,
            },
            TopTrade {
                closedate: day + 3_600,
                coin: "BTC".into(),
                strategy: "Seven".into(),
                strategy_is_id: false,
                strategy_id: "7".into(),
                strategy_alive: Some(2),
                core_name: "alpha".into(),
                profit: 10.0,
                is_short: false,
            },
        ],
        strategies: vec![strategy_seven.clone(), strategy_eight.clone()],
        coins: vec![
            GroupStat {
                key: "BTC".into(),
                name: "BTC".into(),
                kind: String::new(),
                alive: None,
                lastedit: String::new(),
                bl: 0,
                wl: 0,
                ..strategy_seven
            },
            GroupStat {
                key: "ETH".into(),
                name: "ETH".into(),
                kind: String::new(),
                alive: None,
                lastedit: String::new(),
                bl: 0,
                wl: 0,
                ..strategy_eight
            },
        ],
        core_days: vec![
            CoreSeries {
                uid: 1,
                name: "alpha".into(),
                per_bucket: vec![6.0, 0.0, 0.0, 0.0, 0.0],
                per_bucket_trades: vec![2, 0, 0, 0, 0],
                total: 6.0,
                trades: 2,
                wins: 1,
                win_sum: 10.0,
                loss_sum: 4.0,
            },
            CoreSeries {
                uid: 2,
                name: "beta".into(),
                per_bucket: vec![0.0, 6.0, 0.0, 0.0, -2.0],
                per_bucket_trades: vec![0, 1, 0, 0, 1],
                total: 4.0,
                trades: 2,
                wins: 1,
                win_sum: 6.0,
                loss_sum: 2.0,
            },
        ],
        best_hour: Some((2, 6.0, 1)),
        cores: Vec::new(),
        from: day,
        to: day + 86_400,
    };

    assert_eq!(format!("{actual:#?}"), format!("{expected:#?}"));
}

/// Reintroducing `scan_period`, `core_series`, `top_trades`, `groups`, or `kind_stats` inside
/// `analytics/mod.rs:summary_on` must fail this routing contract because each call would reread
/// the same current period instead of feeding the user-visible Summary from one stream.
#[test]
fn summary_routes_current_period_only_through_the_single_stream() {
    let source = include_str!("mod.rs");
    let body = source
        .split_once("pub(super) fn summary_on")
        .expect("Summary entry point")
        .1
        .split_once("/// Read a comparison period")
        .expect("Summary function boundary")
        .0;

    assert_eq!(body.matches("summary_stream::read(").count(), 1);
    for superseded in [
        "scan_period(",
        "core_series(",
        "top_trades(",
        "groups(",
        "kind_stats(",
    ] {
        assert!(
            !body.contains(superseded),
            "superseded current scan: {superseded}"
        );
    }
}

/// Removing the `has_head` gate in `summary_stream.rs:finish_groups` must expose this orphan
/// version's blacklist in Summary even though no live strategy head can supply the list to the
/// coin tuner; the visible BL/WL markers must remain `(0, 0)`.
#[test]
fn summary_hides_lists_for_a_version_without_a_strategy_head() {
    let conn = Connection::open_in_memory().expect("in-memory database");
    conn.execute_batch(
        r#"CREATE TABLE orders_rep(
            core_uid INTEGER, core_name TEXT, coin TEXT, isshort INTEGER,
            buydate INTEGER, closedate INTEGER, profitbtc REAL, strategyid INTEGER,
            emulator INTEGER, spentbtc REAL, basecurrency INTEGER
         );
         INSERT INTO orders_rep VALUES (1, 'alpha', 'BTC', 0, 90, 100, 2.0, 10, 0, 20.0, 1);
         ATTACH ':memory:' AS strat;
         CREATE TABLE strat.strategies(
            core_uid INTEGER, strategy_id INTEGER, name TEXT, deleted INTEGER, checked INTEGER
         );
         CREATE TABLE strat.strategy_versions(
            core_uid INTEGER, strategy_id INTEGER, valid_to INTEGER, raw_json TEXT
         );
         INSERT INTO strat.strategy_versions VALUES (
            1, 10, NULL,
            '{"SignalType":"Orphan","CoinsBlackList":"BTC,ETH","CoinsWhiteList":"SOL"}'
         );"#,
    )
    .expect("orphan strategy fixture");

    let scoped = summary_on(&conn, &q(1, 200), true, false).expect("orphan strategy summary");
    let summary = scoped.data().expect("USDT fixture is comparable");
    let orphan = summary
        .strategies
        .iter()
        .find(|strategy| strategy.key == "10@1")
        .expect("orphan strategy group");
    assert_eq!((orphan.name.as_str(), orphan.alive), ("10", Some(0)));
    assert_eq!(orphan.kind, "Orphan");
    assert_eq!((orphan.bl, orphan.wl), (0, 0));
}

/// Discarding already loaded heads when `summary_stream.rs:read_version_metadata` fails must turn
/// this top trade's independently readable `Head Name` back into numeric `7`, while group fields
/// continue to degrade together because their version-enriched statement was unavailable.
#[test]
fn summary_keeps_top_names_when_version_metadata_is_unavailable() {
    let conn = Connection::open_in_memory().expect("in-memory database");
    conn.execute_batch(
        "CREATE TABLE orders_rep(
            core_uid INTEGER, core_name TEXT, coin TEXT, isshort INTEGER,
            buydate INTEGER, closedate INTEGER, profitbtc REAL, strategyid INTEGER,
            emulator INTEGER, spentbtc REAL, basecurrency INTEGER
         );
         INSERT INTO orders_rep VALUES (1, 'alpha', 'BTC', 0, 90, 100, 2.0, 7, 0, 20.0, 1);
         ATTACH ':memory:' AS strat;
         CREATE TABLE strat.strategies(
            core_uid INTEGER, strategy_id INTEGER, name TEXT, deleted INTEGER, checked INTEGER
         );
         INSERT INTO strat.strategies VALUES (1, 7, 'Head Name', 0, 1);",
    )
    .expect("head-only metadata fixture");

    let scoped = summary_on(&conn, &q(1, 200), true, false).expect("head-only summary");
    let summary = scoped.data().expect("USDT fixture is comparable");
    assert_eq!(summary.best[0].strategy, "Head Name");
    assert_eq!(summary.worst[0].strategy, "Head Name");
    assert_eq!(summary.strategies[0].name, "7");
    assert_eq!(summary.strategies[0].alive, None);
    assert_eq!(summary.strategies[0].kind, "");
}

/// A homogeneous USDC period must carry USDC through the typed summary boundary.
///
/// Changing `analytics::scope_decision_on` back to the historical implicit-USDT assumption makes
/// the unit assertion fail and would label valid USDC money as USDT in every consumer.
#[test]
fn homogeneous_usdc_summary_carries_its_exact_unit() {
    let path = temp_db("usdc-unit");
    let day = 1_780_000_000i64 / 86_400 * 86_400;
    let conn = build_replica(&path, &[(day + 60, 12.5, "BTCUSDC")]);
    conn.execute("UPDATE orders_rep SET basecurrency = 8", [])
        .expect("mark row as USDC");

    let scoped = summary_on(&conn, &q(day, day + 86_400), false, false).expect("summary");
    match scoped {
        ProfitScope::Comparable {
            unit: ProfitUnit::Quote(currency),
            data,
        } => {
            assert_eq!(currency.ticker(), "USDC");
            assert_eq!((data.cur.profit, data.cur.n), (12.5, 1));
        }
        other => panic!("USDC period must be comparable, got {other:?}"),
    }

    drop(conn);
    remove_db(&path);
}

/// Mixed raw quote money is split, while the same rows remain comparable in Percent mode.
///
/// Removing the raw preflight from `analytics::summary_on` makes the raw branch expose a scalar
/// 15.0 whose operands are USDT and USDC; applying that preflight to Percent breaks the second
/// assertion even though per-trade percentages are dimensionless.
#[test]
fn mixed_quote_summary_splits_raw_money_but_keeps_percent() {
    let path = temp_db("mixed-summary");
    let day = 1_780_000_000i64 / 86_400 * 86_400;
    let conn = build_replica(
        &path,
        &[(day + 60, 10.0, "BTCUSDT"), (day + 120, 5.0, "ETHUSDC")],
    );
    conn.execute(
        "UPDATE orders_rep SET basecurrency = 8 WHERE closedate = ?1",
        [day + 120],
    )
    .expect("mark second row as USDC");

    let raw = summary_on(&conn, &q(day, day + 86_400), false, false).expect("raw summary");
    let split = raw.split().expect("mixed raw money must be split");
    assert_eq!(split.orders, 2);
    assert_eq!(split.totals.len(), 2);
    assert!(
        raw.data().is_none(),
        "split scope must carry no scalar summary"
    );

    let mut percent_query = q(day, day + 86_400);
    percent_query.metric = ProfitMetric::Percent;
    let percent = summary_on(&conn, &percent_query, false, false).expect("percent summary");
    assert!(matches!(
        percent,
        ProfitScope::Comparable {
            unit: ProfitUnit::Percent,
            ..
        }
    ));

    drop(conn);
    remove_db(&path);
}

/// `analytics/query/mod.rs:unified_from_mode` must project a fully covered mixed scope through
/// historical USDT values; using native `profitbtc` would publish 15.0 instead of the independently
/// calculated 14.995 USDT, while exposing coverage before every row is ready would publish partial
/// history as a complete scalar.
#[test]
fn mixed_quote_summary_becomes_usdt_only_after_complete_coverage() {
    let _health = super::super::valuation::test_health_guard();
    let path = temp_db("mixed-valued-summary");
    let day = 1_780_000_000i64 / 86_400 * 86_400;
    let conn = build_replica(
        &path,
        &[
            (day - 60, 7.0, "PREVIOUSUSDT"),
            (day + 60, 10.0, "BTCUSDT"),
            (day + 120, 5.0, "ETHUSDC"),
        ],
    );
    conn.execute(
        "UPDATE orders_rep SET basecurrency = 8 WHERE closedate = ?1",
        [day + 120],
    )
    .expect("mark second row as USDC");
    conn.execute_batch(
        "ATTACH ':memory:' AS valuation;
         CREATE TABLE valuation.rates (
             algorithm_version INTEGER, quote_ordinal INTEGER, minute_utc INTEGER,
             resolved_minute_utc INTEGER, rate_usdt REAL, price_basis INTEGER,
             provider TEXT, symbol TEXT, orientation INTEGER,
             candle_open_ms INTEGER, candle_close_ms INTEGER, leg1_rate REAL,
             leg2_provider TEXT, leg2_symbol TEXT, leg2_orientation INTEGER,
             leg2_rate REAL, fetched_at_ms INTEGER,
             PRIMARY KEY (algorithm_version, quote_ordinal, minute_utc)
         );
         CREATE TABLE valuation.trade_values (
             source_kind INTEGER, core_uid INTEGER, row_id INTEGER,
             algorithm_version INTEGER, closedate INTEGER, quote_ordinal INTEGER,
             profit_quote REAL, spent_quote REAL, rate_minute_utc INTEGER,
             rate_usdt REAL, profit_usdt REAL, spent_usdt REAL, valued_at_ms INTEGER,
             PRIMARY KEY (source_kind, core_uid, row_id)
         );",
    )
    .expect("attach empty valuation cache");

    let partial =
        summary_on(&conn, &q(day, day + 86_400), false, false).expect("partial coverage reads");
    let partial_totals = partial.split().expect("partial mixed scope remains split");
    assert_eq!(
        partial_totals
            .valuation
            .expect("coverage is attached")
            .valued_orders,
        1,
        "the USDT row is identity-valued before USDC is prepared"
    );

    conn.execute(
        "INSERT INTO valuation.trade_values (
             source_kind, core_uid, row_id, algorithm_version, closedate, quote_ordinal,
             profit_quote, spent_quote, rate_minute_utc, rate_usdt,
             profit_usdt, spent_usdt, valued_at_ms
         )
         SELECT 0, core_uid, newrecid, ?1, closedate, basecurrency,
                profitbtc, spentbtc, (closedate/60)*60, 0.999,
                profitbtc*0.999, spentbtc*0.999, 1780001000000
         FROM orders_rep WHERE basecurrency=8",
        [super::super::valuation::ALGORITHM_VERSION],
    )
    .expect("prepare exact USDC valuation");

    let current_query = q(day, day + 86_400);
    let decision = scope_decision_on(&conn, &current_query).expect("resolve current projection");
    let projection = decision.projection().expect("complete mixed projection");
    let source = unified_from_mode(&conn, &current_query, projection)
        .expect("build current USDT source")
        .expect("report source exists");
    let previous_rows = conn
        .query_row(
            "SELECT COUNT(*) FROM orders_rep
             WHERE closedate>=?1 AND closedate<?2 AND basecurrency=1 AND emulator=0",
            rusqlite::params![day - 86_400, day],
            |row| row.get::<_, i64>(0),
        )
        .expect("count raw previous rows");
    assert_eq!(previous_rows, 1);
    let direct_previous = scan_period(
        &conn,
        &source,
        day - 86_400,
        day,
        3_600,
        &crate::db::ReportAxis::identity_core_local(),
        false,
    )
    .expect("scan compatible previous period")
    .0;
    assert_eq!(
        (direct_previous.profit, direct_previous.n),
        (7.0, 1),
        "USDT projection must retain identity-valued previous rows: {source}"
    );

    let complete =
        summary_on(&conn, &q(day, day + 86_400), false, true).expect("complete coverage reads");
    match complete {
        ProfitScope::Comparable {
            unit: ProfitUnit::Quote(currency),
            data,
        } => {
            assert_eq!(currency, QuoteCurrency::usdt());
            assert!(
                (data.cur.profit - 14.995).abs() < 1e-9,
                "profit={}",
                data.cur.profit
            );
            assert_eq!(data.cur.n, 2);
            let previous = data
                .prev
                .expect("single-USDT comparison remains expressible in current USDT");
            assert_eq!((previous.profit, previous.n), (7.0, 1));
        }
        other => panic!("complete mixed scope must be USDT-comparable, got {other:?}"),
    }

    conn.execute(
        "UPDATE orders_rep SET profitbtc=6.0 WHERE basecurrency=8",
        [],
    )
    .expect("replace report inputs under the same row identity");
    let stale =
        summary_on(&conn, &q(day, day + 86_400), false, false).expect("same-key update reads");
    assert!(
        stale.split().is_some(),
        "a prepared value with stale profit inputs must stop being comparable immediately"
    );

    drop(conn);
    remove_db(&path);
}

/// Reusing per-source Analytics accumulators after attached valuation corruption would duplicate
/// the already-scanned typed row; the native retry must rebuild the whole quote breakdown from an
/// empty state and must not classify the healthy report main database as damaged.
#[test]
fn quote_breakdown_restarts_whole_scan_after_valuation_corruption() {
    let _health = super::super::valuation::test_health_guard();
    let _integrity = super::super::integrity::test_state_guard();
    super::super::integrity::reset_test_state();
    let dir = std::env::temp_dir().join(format!(
        "moonterminal-analytics-valuation-retry-{}-{}",
        std::process::id(),
        crate::util::now_unix_ms_i64()
    ));
    std::fs::create_dir_all(&dir).expect("create Analytics retry fixture");
    let valuation_path = dir.join("valuation.sqlite");
    let store = super::super::valuation::open_store(&valuation_path)
        .expect("open Analytics valuation fixture");
    let transaction = store
        .unchecked_transaction()
        .expect("begin Analytics valuation seed");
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
            .expect("seed Analytics prepared value");
    }
    transaction
        .commit()
        .expect("commit Analytics prepared values");

    let conn = rusqlite::Connection::open_in_memory().expect("open Analytics report fixture");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
             core_uid INTEGER NOT NULL, newrecid INTEGER NOT NULL,
             closedate INTEGER, profitbtc REAL
         );
         INSERT INTO orders_rep VALUES (1, 1, 1700000000, 10.0);
         CREATE TABLE closed_sell_reports (
             core_uid INTEGER NOT NULL, db_id INTEGER NOT NULL, closedate INTEGER,
             basecurrency INTEGER, profitbtc REAL, spentbtc REAL
         );
         INSERT INTO closed_sell_reports VALUES (1, 1, 1700000000, 8, 20.0, 100.0);",
    )
    .expect("seed Analytics physical sources");
    let attach = format!(
        "ATTACH DATABASE '{}' AS valuation",
        valuation_path
            .to_string_lossy()
            .replace('\\', "/")
            .replace('\'', "''")
    );
    conn.execute(&attach, [])
        .expect("attach Analytics valuation");
    assert!(super::super::valuation::is_attached(&conn));
    corrupt_leaf_page(store, &valuation_path, "sqlite_autoindex_trade_values_1");

    let totals = quote_breakdown_on(&conn, &q(1_699_999_000, 1_700_001_000))
        .expect("fall back to complete native Analytics totals");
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
    std::fs::remove_dir_all(dir).expect("remove Analytics retry fixture");
}

/// The lightweight Strategies payload enforces the same boundary before building its groups.
///
/// Omitting the preflight from `analytics::strategy_base_on` would let the Strategies tab bypass
/// the safe Summary path and expose cross-currency totals and tuner inputs after a tab switch.
#[test]
fn mixed_quote_strategy_base_never_bypasses_the_scope_boundary() {
    let path = temp_db("mixed-strategy-base");
    let day = 1_780_000_000i64 / 86_400 * 86_400;
    let conn = build_replica(
        &path,
        &[(day + 60, 10.0, "BTCUSDT"), (day + 120, 5.0, "ETHUSDC")],
    );
    conn.execute(
        "UPDATE orders_rep SET basecurrency = 8 WHERE closedate = ?1",
        [day + 120],
    )
    .expect("mark second row as USDC");

    let raw = strategy_base_on(&conn, &q(day, day + 86_400), false).expect("raw base");
    assert!(raw.data().is_none());
    assert_eq!(raw.split().expect("mixed base must split").orders, 2);

    let mut percent_query = q(day, day + 86_400);
    percent_query.metric = ProfitMetric::Percent;
    assert!(matches!(
        strategy_base_on(&conn, &percent_query, false).expect("percent base"),
        ProfitScope::Comparable {
            unit: ProfitUnit::Percent,
            ..
        }
    ));

    drop(conn);
    remove_db(&path);
}

/// Unknown quote identity quarantines raw money instead of guessing from the current core.
///
/// Treating NULL as USDT in `quote_breakdown_on` makes this become comparable and would silently
/// assign the row's amount to a currency that is absent from its persisted report data.
#[test]
fn unknown_quote_summary_never_guesses_a_currency() {
    let path = temp_db("unknown-summary");
    let day = 1_780_000_000i64 / 86_400 * 86_400;
    let conn = build_replica(&path, &[(day + 60, 10.0, "BTC")]);
    conn.execute("UPDATE orders_rep SET basecurrency = NULL", [])
        .expect("remove quote identity");

    let raw = summary_on(&conn, &q(day, day + 86_400), false, false).expect("raw summary");
    let split = raw.split().expect("unknown raw money must be split");
    assert_eq!((split.orders, split.unknown_orders), (1, 1));
    assert!(split.totals.is_empty());

    drop(conn);
    remove_db(&path);
}

/// Previous-period money is comparable only when its quote matches the current period.
///
/// Dropping the independent previous-period quote check in `analytics::previous_stats` makes the
/// USDC current KPI compare against a USDT scalar and produces a dimensionally invalid delta.
#[test]
fn summary_omits_previous_stats_when_quote_changes() {
    let path = temp_db("previous-quote");
    let day = 1_780_000_000i64 / 86_400 * 86_400;
    let conn = build_replica(
        &path,
        &[(day - 60, 4.0, "BTCUSDT"), (day + 60, 7.0, "BTCUSDC")],
    );
    conn.execute(
        "UPDATE orders_rep SET basecurrency = 8 WHERE closedate >= ?1",
        [day],
    )
    .expect("mark current row as USDC");

    let scoped = summary_on(&conn, &q(day, day + 86_400), false, false).expect("summary");
    let summary = scoped.data().expect("current USDC period is comparable");
    assert!(
        summary.prev.is_none(),
        "USDT previous must not compare with USDC"
    );
    let mut all = q(-1, day + 86400);
    all.metric = ProfitMetric::Percent;
    let summary = summary_on(&conn, &all, false, false).unwrap();
    assert!(summary.data().unwrap().prev.is_none());

    drop(conn);
    remove_db(&path);
}

/// Index-page corruption surfaces as an error rather than an empty period.
#[test]
fn corrupt_replica_surfaces_error_not_empty() {
    // The corruption latch this test trips is process-global, and `test_state_guard` is what
    // serializes it against the tests that assert on it; without it this test can flip
    // `WRITES_BLOCKED` under an unrelated assertion.
    let _integrity = super::super::integrity::test_state_guard();
    super::super::integrity::reset_test_state();
    let path = temp_db("corrupt");
    // Enough rows keep the target index leaf away from the header page so
    // corruption surfaces during the period scan rather than file opening.
    let day = 1_780_000_000i64 / 86_400 * 86_400;
    let conn = build_replica(&path, &spread_rows(day, 2000));

    // Prove the fixture is healthy before introducing damage.
    let before_scope = summary_on(&conn, &q(day - 86_400, day + 10 * 86_400), false, false)
        .expect("до порчи БД читается");
    let before = before_scope
        .data()
        .expect("single-quote summary is comparable before corruption");
    assert_eq!(before.cur.n, 2000);

    // The scan must use the index whose leaf page is about to be damaged.
    let plan: String = conn
        .query_row(
            "EXPLAIN QUERY PLAN SELECT closedate FROM orders_rep
             WHERE closedate >= 1 AND closedate < 2 AND closedate > 0",
            [],
            |r| r.get(3),
        )
        .unwrap();
    assert!(
        plan.contains("idx_rep_closedate"),
        "план без индекса: {plan}"
    );

    corrupt_leaf_page(conn, &path, "idx_rep_closedate");

    // The intact header allows opening; the period read reaches the damage.
    let conn = Connection::open(&path).expect("битая БД всё ещё открывается");
    let wide = q(day - 86_400, day + 10 * 86_400);

    // Pin the period scan itself so another query cannot mask skipped rows
    // by failing later in the summary pipeline.
    let src = unified_from(&conn, &wide)
        .expect("схема читается")
        .expect("источник есть");
    assert!(
        scan_period(
            &conn,
            &src,
            wide.from,
            wide.to,
            86_400,
            &crate::db::ReportAxis::identity_core_local(),
            false,
        )
        .is_err(),
        "скан периода обязан вернуть ошибку, а не усечённую статистику"
    );

    let res = summary_on(&conn, &wide, false, false);

    assert!(
        !res.is_ok(),
        "ошибка чтения не должна превращаться в успешный — в том числе \
         пустой или частичный — период: это и есть чинимый баг"
    );
    match res {
        Err(ReadFail::Failed { kind, .. }) => assert_eq!(
            kind,
            super::super::FailKind::Corrupt,
            "порча должна классифицироваться как Corrupt"
        ),
        Err(ReadFail::NotReady) => {
            panic!("порча не должна выглядеть как «реплика не готова»")
        }
        Err(ReadFail::IncomparableQuote) => {
            panic!("a single-quote corruption fixture must not become a quote-scope error")
        }
        Err(ReadFail::PeriodOutOfRange) => {
            panic!("a single-quote corruption fixture must not become a period-range error")
        }
        Ok(_) => unreachable!("уже проверено выше"),
    }

    remove_db(&path);
}

/// `min_closedate` -- MIN'ing the raw stored `closedate` per source instead of the per-core
/// AXIS-CONVERTED value reopens the exact bug the per-core `GROUP BY` closed: a plain `MIN` picks
/// whichever core's clock runs furthest WEST (the smallest raw number), not whichever trade is
/// actually oldest, so "all time" would start at an instant no trade occupies.
///
/// Two cores' earliest trades share one TRUE-UTC instant but stamp different raw `closedate`
/// values because their clocks differ: an UNMEASURED core (offset 0, identity) stamps the instant
/// verbatim, while a core running four hours BEHIND UTC stamps a strictly smaller raw number for
/// that same instant. The naive per-source `MIN(closedate)` would therefore report the behind
/// core's smaller raw value as "the beginning of history" — four hours before any trade actually
/// happened. The converted floor must instead be the shared true instant.
#[test]
fn min_closedate_uses_the_axis_converted_instant_not_the_smaller_raw_value() {
    const UNMEASURED_CORE: u64 = 61;
    const BEHIND_CORE: u64 = 62;
    const BEHIND_OFFSET_SECS: i32 = -14_400; // UTC-4
    const TRUE_INSTANT: i64 = 1_700_100_000;

    let path = temp_db("min-closedate");
    let conn = build_replica_multi_core(
        &path,
        &[
            // The unmeasured core's own clock is treated as identity, so it stamps the shared
            // true instant verbatim.
            (UNMEASURED_CORE, TRUE_INSTANT, 1.0, "BTCUSDT"),
            // A later trade on the same core, so the test cannot pass by accident from reading
            // only one row per core.
            (UNMEASURED_CORE, TRUE_INSTANT + 50_000, 2.0, "BTCUSDT"),
            // The behind core's clock reads 4h earlier, so the SAME true instant lands on a
            // strictly SMALLER raw closedate than the unmeasured core's.
            (
                BEHIND_CORE,
                TRUE_INSTANT + i64::from(BEHIND_OFFSET_SECS),
                3.0,
                "ETHUSDT",
            ),
            (
                BEHIND_CORE,
                TRUE_INSTANT + 50_000 + i64::from(BEHIND_OFFSET_SECS),
                4.0,
                "ETHUSDT",
            ),
        ],
    );

    let axis = crate::db::ReportAxis::from_measured(
        std::collections::HashMap::from([(
            BEHIND_CORE,
            vec![crate::db::OffsetSegment {
                from_utc: 0,
                offset_secs: BEHIND_OFFSET_SECS,
            }],
        )]),
        jiff::tz::TimeZone::UTC,
    );

    assert_eq!(
        min_closedate(&conn, &axis).expect("min_closedate over a healthy multi-core replica"),
        TRUE_INSTANT,
        "the converted floor must be the shared true instant both cores' earliest trades occupy, \
         not the behind core's smaller raw closedate"
    );

    remove_db(&path);
}

/// `db/analytics/mod.rs:min_closedate` must preserve the `closedate > 0` predicate and compare
/// each core after its axis conversion when C2 replaces the grouped query. Including a core whose
/// only rows are non-positive would make every all-history Analytics surface start at an invented
/// epoch instead of the first real trade; an empty replica must still use the documented floor 1.
#[test]
fn min_closedate_skips_non_positive_cores_and_keeps_the_empty_floor() {
    const ONLY_NON_POSITIVE_CORE: u64 = 4;
    const OFFSET_CORE: u64 = 8;
    const OFFSET_SECS: i32 = -3_600;
    const FIRST_TRUE_INSTANT: i64 = 1_700_300_000;

    let path = temp_db("min-closedate-positive");
    let conn = build_replica_multi_core(
        &path,
        &[
            (ONLY_NON_POSITIVE_CORE, -99, 1.0, "ZEROLESS"),
            (ONLY_NON_POSITIVE_CORE, 0, 2.0, "ZEROLESS"),
            (
                OFFSET_CORE,
                FIRST_TRUE_INSTANT + i64::from(OFFSET_SECS),
                3.0,
                "OFFSET",
            ),
            (
                OFFSET_CORE,
                FIRST_TRUE_INSTANT + 86_400 + i64::from(OFFSET_SECS),
                4.0,
                "OFFSET",
            ),
        ],
    );
    let axis = crate::db::ReportAxis::from_measured(
        std::collections::HashMap::from([(
            OFFSET_CORE,
            vec![crate::db::OffsetSegment {
                from_utc: 0,
                offset_secs: OFFSET_SECS,
            }],
        )]),
        jiff::tz::TimeZone::UTC,
    );

    assert_eq!(
        min_closedate(&conn, &axis).expect("resolve positive multi-core floor"),
        FIRST_TRUE_INSTANT,
        "only the offset core contributes a positive close, and its axis converts it to the independently seeded true instant"
    );
    drop(conn);
    remove_db(&path);

    let empty_path = temp_db("min-closedate-empty");
    let empty = build_replica(&empty_path, &[]);
    assert_eq!(
        min_closedate(&empty, &crate::db::ReportAxis::identity_core_local())
            .expect("resolve empty history floor"),
        1,
        "an empty replica has no per-core minimum and therefore keeps the public all-history sentinel"
    );
    drop(empty);
    remove_db(&empty_path);
}

/// `analytics/mod.rs:undated_closes_on` — counting `closedate` NULL or `<= 0` by itself
/// puts an open position into the Analytics notice "Trades with no close date" and blames
/// the core for a close date that row does not have.
///
/// An open position is stored with `closedate` 0 and a profit already filled in. The Report
/// calls a row closed only when `closedate` is a positive number, so that open row must not
/// be counted. A closed row already has that positive `closedate`, so it has a date and must
/// not be counted as undated either: under this partition no row is both closed and dateless,
/// and the notice stays empty. Dropping either half of the conjunction fails one of the two
/// counts below (the open row, or the dated close swept in as if it had no date).
#[test]
fn undated_closes_exclude_open_rows_and_dated_closes() {
    let path = temp_db("undated-open");
    let day = 1_780_000_000i64 / 86_400 * 86_400;
    // The second row is the open position the notice used to call a closed trade: close
    // date 0, profit already present. The first row is an ordinary close inside the period.
    let conn = build_replica(
        &path,
        &[(day + 3_600, 10.0, "BTCUSDT"), (0, 1.61, "ETHUSDT")],
    );
    let raw_open: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM orders_rep WHERE closedate IS NULL OR closedate <= 0",
            [],
            |row| row.get(0),
        )
        .expect("count the fixture's dateless rows");
    assert_eq!(
        raw_open, 1,
        "the fixture must contain the open row, or a green count proves nothing"
    );

    let undated = undated_closes_on(&conn, &q(day, day + 86_400)).expect("undated read");
    assert_eq!(
        undated.totals.orders, 0,
        "an open row with closedate 0 is not counted, and a closed row has a date so it is not undated either"
    );
    assert!(
        undated.is_empty(),
        "empty undated totals are what keeps the notice silent"
    );

    let summary = summary_on(&conn, &q(day, day + 86_400), false, false).expect("period read");
    let summary = summary.data().expect("single-quote summary is comparable");
    assert_eq!(
        summary.cur.n, 1,
        "the dated close still belongs to its period"
    );
    assert!(
        (summary.cur.profit - 10.0).abs() < 1e-9,
        "period profit must be the closed trade only, not the open row's 1.61; got {}",
        summary.cur.profit
    );

    drop(conn);
    remove_db(&path);
}

/// `query/mod.rs:unified_from_mode` must project the configured name as `core_name`, so the
/// strategy group of a renamed core is labelled with its current name rather than whichever stored
/// copy `MAX(o.core_name)` in `groups.rs:groups` happens to pick, while a core no longer configured
/// keeps its stored name.
#[test]
fn strategy_groups_name_a_renamed_core_by_its_configured_name() {
    let conn = Connection::open_in_memory().expect("in-memory database");
    conn.execute_batch(
        "CREATE TABLE orders_rep(
            core_uid INTEGER, core_name TEXT, coin TEXT, isshort INTEGER,
            buydate INTEGER, closedate INTEGER, profitbtc REAL, strategyid INTEGER,
            emulator INTEGER, spentbtc REAL, basecurrency INTEGER
         );
         INSERT INTO orders_rep VALUES
            (1, 'core-a-old', 'BTC', 0, 90, 100, 2.0, 10, 0, 20.0, 1),
            (1, 'core-z-older', 'ETH', 0, 91, 101, 1.0, 10, 0, 20.0, 1),
            (2, 'core-b-gone', 'SOL', 0, 92, 102, 1.0, 10, 0, 20.0, 1);",
    )
    .expect("renamed-core fixture");
    let mut query = q(1, 200);
    query.core_names = crate::db::CoreNames::from_pairs([(1, "core-a-renamed")]);

    let scoped = summary_on(&conn, &query, false, false).expect("renamed-core summary");
    let summary = scoped.data().expect("USDT fixture is comparable");
    let core_of = |key: &str| {
        summary
            .strategies
            .iter()
            .find(|strategy| strategy.key == key)
            .map(|strategy| strategy.core.clone())
            .unwrap_or_else(|| panic!("strategy group {key}"))
    };
    assert_eq!(core_of("10@1"), "core-a-renamed");
    assert_eq!(core_of("10@2"), "core-b-gone");
}

/// `analytics/mod.rs:min_closedate` — the per-core seek must answer exactly what the former
/// grouped `MIN(closedate) ... GROUP BY core_uid` pass answered. A seek that skipped a core,
/// lost the `closedate > 0` filter or stopped walking early would move the "all history" start
/// of every Analytics surface.
///
/// Many cores with interleaved raw stamps, several clock offsets, a core holding only
/// non-positive stamps and core uid 0: the floor equals the smallest per-core converted MIN,
/// computed here by brute force over the seeded rows.
#[test]
fn min_closedate_per_core_seek_matches_the_grouped_minimum() {
    let mut rows = Vec::new();
    let mut seed: i64 = 7;
    for i in 0..600_i64 {
        seed = (seed * 1_103_515_245 + 12_345) % 2_147_483_648;
        let core = u64::try_from(i % 9).expect("non-negative core");
        let raw = if core == 5 {
            -(seed % 50)
        } else {
            1_700_000_000 + seed % 9_000_000
        };
        rows.push((core, raw, 1.0, "SEEKCOIN"));
    }
    let offsets: std::collections::HashMap<u64, i32> =
        [(1, -14_400), (3, 7_200), (6, -3_600), (8, 19_800)].into();
    let expected = rows
        .iter()
        .filter(|(_, raw, _, _)| *raw > 0)
        .map(|(core, raw, _, _)| raw - i64::from(offsets.get(core).copied().unwrap_or(0)))
        .min()
        .expect("positive rows seeded");

    let path = temp_db("min-closedate-seek");
    let conn = build_replica_multi_core(&path, &rows);
    let axis = crate::db::ReportAxis::from_measured(
        offsets
            .iter()
            .map(|(core, secs)| {
                (
                    *core,
                    vec![crate::db::OffsetSegment {
                        from_utc: 0,
                        offset_secs: *secs,
                    }],
                )
            })
            .collect(),
        jiff::tz::TimeZone::UTC,
    );
    assert_eq!(
        min_closedate(&conn, &axis).expect("resolve seeked floor"),
        expected,
        "the per-core seek must yield the smallest converted per-core minimum"
    );
    drop(conn);
    remove_db(&path);
}

/// Previous Summary must order cross-core profits by true UTC and use the freshly resolved axis.
/// Raw order -6,-6,+5,+20 yields drawdown 12 and loss streak 2; true order +5,-6,+20,-6 yields 6/1.
#[test]
fn correctness_3_previous_summary_orders_true_utc() {
    let conn = Connection::open_in_memory().expect("in-memory previous Summary fixture");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
            core_uid INTEGER, core_name TEXT, newrecid INTEGER, coin TEXT,
            buydate INTEGER, closedate INTEGER, profitbtc REAL, spentbtc REAL,
            basecurrency INTEGER, strategyid INTEGER, emulator INTEGER
        );
        CREATE TABLE core_time_offset (
            core_uid INTEGER, from_utc INTEGER, offset_secs INTEGER,
            observed_at INTEGER, source TEXT
        );
        INSERT INTO core_time_offset VALUES
            (1,0,3600,0,'fixture'),(2,0,0,0,'fixture');
        INSERT INTO orders_rep VALUES
            (1,'CORE_A',1,'XALPHA',1050,4700,5.0,100.0,1,1,0),
            (2,'CORE_B',2,'XALPHA',1150,1200,-6.0,100.0,1,1,0),
            (1,'CORE_A',3,'XALPHA',1250,4900,20.0,100.0,1,1,0),
            (2,'CORE_B',4,'XALPHA',1350,1400,-6.0,100.0,1,1,0),
            (2,'CORE_B',5,'XALPHA',2450,2500,1.0,100.0,1,1,0);",
    )
    .expect("seed previous Summary sequence");
    let scoped = summary_on(&conn, &q(2000, 3000), false, false)
        .expect("read previous Summary")
        .data()
        .expect("single-quote Summary")
        .clone();
    let previous = scoped.prev.expect("compatible previous period");
    assert_eq!(previous.max_dd, 6.0);
    assert_eq!(previous.loss_streak, 1);
}

/// Measure current and previous Summary aggregation over 100000 previous-period deals.
#[test]
#[ignore = "synthetic reader timing probe"]
fn correctness_3_previous_summary_scale_probe() {
    let conn = Connection::open_in_memory().expect("in-memory previous Summary scale report");
    conn.execute_batch(
        "CREATE TABLE orders_rep (
            core_uid INTEGER, core_name TEXT, newrecid INTEGER, coin TEXT,
            buydate INTEGER, closedate INTEGER, profitbtc REAL, spentbtc REAL,
            basecurrency INTEGER, strategyid INTEGER, emulator INTEGER
        );
        CREATE INDEX idx_rep_core_close ON orders_rep(core_uid, closedate);
        CREATE TABLE core_time_offset (
            core_uid INTEGER, from_utc INTEGER, offset_secs INTEGER,
            observed_at INTEGER, source TEXT
        );
        INSERT INTO core_time_offset VALUES
            (1,0,3600,0,'fixture'),(2,0,0,0,'fixture');
        WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<100000)
        INSERT INTO orders_rep
            SELECT x%2+1, 'CORE_A', x, 'XALPHA', 1000+x%900-60,
                1000+x%900+CASE WHEN x%2=0 THEN 3600 ELSE 0 END,
                (x%7)-3.0, 100.0, 1, 1, 0 FROM n;
        INSERT INTO orders_rep VALUES
            (2,'CORE_B',100001,'XALPHA',2450,2500,1.0,100.0,1,1,0);
        ANALYZE;",
    )
    .expect("seed previous Summary scale report");
    let query = q(2000, 3000);
    let axis = query.resolved_axis(&conn).expect("scale axis");
    let source = unified_from(&conn, &query)
        .expect("scale source")
        .expect("scale source exists");
    let direct = scan_period(&conn, &source, 1000, 2000, 3600, &axis, false)
        .expect("direct previous scale scan");
    assert_eq!(direct.0.n, 100_000);
    let mut samples = Vec::new();
    for _ in 0..6 {
        let started = std::time::Instant::now();
        let scoped = summary_on(&conn, &query, false, false).expect("scale Summary");
        let data = scoped.data().expect("single-quote scale Summary");
        assert_eq!(data.cur.n, 1);
        let previous_n = data.prev.as_ref().map(|previous| previous.n);
        std::hint::black_box(data);
        samples.push(started.elapsed().as_secs_f64() * 1000.0);
        println!("previous Summary rows: {previous_n:?}");
    }
    samples.sort_by(f64::total_cmp);
    println!("analytics previous Summary 100000: {:.3} ms", samples[3]);
}

/// Funding is money without a trade: the Calendar keeps it in profit and out of every trade
/// figure (`calendar::NOT_A_TRADE`), and Summary must say the same about the same rows. One
/// +10 trade and one -0.5 funding charge are one trade, one win, no loss, profit 9.5.
#[test]
fn summary_keeps_funding_money_out_of_trade_counts() {
    let path = temp_db("summary_funding");
    let day = 1_780_000_000i64 / 86_400 * 86_400 + 3_600;
    let conn = build_replica(
        &path,
        &[(day, 10.0, "BTCUSDT"), (day + 60, -0.5, "BTCUSDT")],
    );
    conn.execute_batch(
        "ALTER TABLE orders_rep ADD COLUMN sellreason TEXT;
         UPDATE orders_rep SET sellreason = 'Sell Price' WHERE newrecid = 1;
         UPDATE orders_rep SET sellreason = 'Funding', buydate = closedate WHERE newrecid = 2;",
    )
    .unwrap();
    let scoped = summary_on(&conn, &q(day - 86_400, day + 86_400), false, false).expect("reads");
    let s = scoped.data().expect("single-quote summary is comparable");
    assert_eq!(s.cur.n, 1, "funding is not a trade");
    assert_eq!((s.cur.wins, s.cur.losses), (1, 0));
    assert!(
        (s.cur.winrate() - 100.0).abs() < 1e-9,
        "winrate={}",
        s.cur.winrate()
    );
    assert!(
        (s.cur.profit - 9.5).abs() < 1e-9,
        "funding money stays in profit"
    );
    drop(conn);
    remove_db(&path);
}

/// A replica with the same day booked twice, one day apart: a +10 trade, a -0.5 Funding charge a
/// minute later on a 1000 position, then a -2 trade. Every trade lasts five minutes; the Funding
/// row has `buydate == closedate`, as the core books it.
///
/// Returns:
///     The database path, the open replica, and the start of the second (current) day.
fn funding_replica(tag: &str) -> (std::path::PathBuf, Connection, i64) {
    let path = temp_db(tag);
    let day = 1_780_000_000i64 / 86_400 * 86_400;
    let rows = [day - 86_400 + 3_600, day + 3_600]
        .into_iter()
        .flat_map(|start| {
            [
                (start, 10.0, "BTCUSDT"),
                (start + 60, -0.5, "BTCUSDT"),
                (start + 120, -2.0, "BTCUSDT"),
            ]
        })
        .collect::<Vec<_>>();
    let conn = build_replica(&path, &rows);
    conn.execute_batch(
        "ALTER TABLE orders_rep ADD COLUMN sellreason TEXT;
         UPDATE orders_rep SET sellreason = 'Sell Price';
         UPDATE orders_rep SET sellreason = 'Funding', buydate = closedate, spentbtc = 1000.0
          WHERE newrecid IN (2, 5);",
    )
    .unwrap();
    (path, conn, day)
}

/// `summary_stream::Accumulator::push` / `GroupAccumulator::push` and `scan_period` -- counting a
/// Funding row in any trade figure, or dropping its money, makes Summary disagree with the
/// Calendar over the same rows. Each assertion below names a figure the row used to move: the
/// count, wins/losses, the average (7.5 over 2 trades, not over 3 rows), the duration (5 min, not
/// 3.3), the
/// best/worst lists, the trading hour (01:00 holds 8 over 2 trades), per-core wins, the groups'
/// counts and average order (100, not 400) — while profit (7.5) and the drawdown of the booked
/// curve (10 -> 9.5 -> 7.5) keep the money. The comparison period follows the same rule.
#[test]
fn summary_keeps_funding_out_of_every_trade_figure_in_both_periods() {
    let (path, conn, day) = funding_replica("summary_funding_figures");
    let current = q(day, day + 86_400);
    let scoped = summary_on(&conn, &current, false, false).expect("reads");
    let s = scoped.data().expect("single-quote summary is comparable");

    for (label, stats) in [
        ("current", &s.cur),
        (
            "previous",
            s.prev.as_ref().expect("comparable previous period"),
        ),
    ] {
        assert_eq!((stats.n, stats.wins, stats.losses), (2, 1, 1), "{label}");
        assert!(
            (stats.profit - 7.5).abs() < 1e-9,
            "{label} profit={}",
            stats.profit
        );
        assert!((stats.avg - 3.75).abs() < 1e-9, "{label} avg={}", stats.avg);
        assert!(
            (stats.avg_dur_min - 5.0).abs() < 1e-9,
            "{label} dur={}",
            stats.avg_dur_min
        );
        assert_eq!((stats.win_streak, stats.loss_streak), (1, 1), "{label}");
        assert!((stats.pf - 5.0).abs() < 1e-9, "{label} pf={}", stats.pf);
        assert!(
            (stats.max_dd - 2.5).abs() < 1e-9,
            "{label} max_dd={}",
            stats.max_dd
        );
    }
    assert_eq!(s.best.len(), 2, "funding is not a best trade");
    assert_eq!(s.worst.len(), 2, "funding is not a worst trade");
    assert!((s.worst[0].profit + 2.0).abs() < 1e-9);
    let (hour, hour_profit, hour_trades) = s.best_hour.expect("a profitable hour");
    assert_eq!((hour, hour_trades), (1, 2));
    assert!(
        (hour_profit - 8.0).abs() < 1e-9,
        "hour profit={hour_profit}"
    );
    assert_eq!(s.days.iter().map(|d| d.trades).sum::<i64>(), 2);
    assert!((s.days.iter().map(|d| d.profit).sum::<f64>() - 7.5).abs() < 1e-9);
    let [core] = s.core_days.as_slice() else {
        panic!("one core: {:?}", s.core_days);
    };
    assert_eq!((core.trades, core.wins), (2, 1));
    assert!((core.total - 7.5).abs() < 1e-9);
    assert!((core.pf() - 5.0).abs() < 1e-9);
    for group in s.strategies.iter().chain(&s.coins) {
        assert_eq!((group.n, group.wins), (2, 1), "{}", group.key);
        assert!((group.profit - 7.5).abs() < 1e-9, "{}", group.key);
        assert!((group.raw_profit - 7.5).abs() < 1e-9, "{}", group.key);
        assert!(
            (group.avg_order - 100.0).abs() < 1e-9,
            "{} avg_order",
            group.key
        );
        assert_eq!((group.best, group.worst), (10.0, -2.0), "{}", group.key);
    }
    assert_eq!((s.strategies.len(), s.coins.len()), (1, 1));

    // The Calendar is the independent oracle the issue names: same rows, same answers.
    let calendar =
        calendar::calendar_period_from(&conn, &current, Some(&q(day - 86_400, day)), false)
            .expect("calendar reads");
    let calendar = calendar.data().expect("calendar is comparable");
    let mut month = CellTotals::default();
    for cell in &calendar.current {
        month.merge(&cell.totals);
    }
    let previous = calendar.previous.expect("calendar comparison");
    for (label, totals, stats) in [
        ("current", &month, &s.cur),
        ("previous", &previous, s.prev.as_ref().unwrap()),
    ] {
        assert_eq!(
            (totals.trades, totals.wins),
            (stats.n, stats.wins),
            "{label}"
        );
        assert!((totals.profit - stats.profit).abs() < 1e-9, "{label}");
    }
    drop(conn);
    remove_db(&path);
}

/// `groups::groups` -- the Strategies tab reads the same `GroupStat` rows Summary lists, so a
/// Funding row counted there would show one strategy with two different trade counts.
#[test]
fn strategies_tab_keeps_funding_out_of_group_trade_figures() {
    let (path, conn, day) = funding_replica("strategies_funding");
    let base = strategy_base_on(&conn, &q(day, day + 86_400), false).expect("reads");
    let base = base.data().expect("single-quote base is comparable");
    assert_eq!(base.trades, 2);
    for group in base.strategies.iter().chain(&base.coins) {
        assert_eq!((group.n, group.wins), (2, 1), "{}", group.key);
        assert!((group.profit - 7.5).abs() < 1e-9, "{}", group.key);
        assert!(
            (group.avg_order - 100.0).abs() < 1e-9,
            "{} avg_order",
            group.key
        );
        assert_eq!((group.best, group.worst), (10.0, -2.0), "{}", group.key);
        assert!((group.pf - 5.0).abs() < 1e-9, "{}", group.key);
    }
    drop(conn);
    remove_db(&path);
}

/// The Percent lens measures a trade against its own spend, and Funding has none: like the
/// Calendar (`calendar::funding_by_bucket`), Summary and the Strategies tab leave it out of
/// that lens entirely, while the lens-neutral raw money still carries it.
#[test]
fn percent_lens_leaves_funding_out_entirely() {
    let (path, conn, day) = funding_replica("percent_funding");
    let mut current = q(day, day + 86_400);
    current.metric = crate::db::ProfitMetric::Percent;
    let scoped = summary_on(&conn, &current, false, false).expect("reads");
    let s = scoped.data().expect("percent summary is comparable");
    for (label, stats) in [("current", &s.cur), ("previous", s.prev.as_ref().unwrap())] {
        assert_eq!((stats.n, stats.wins, stats.losses), (2, 1, 1), "{label}");
        // +10 % and -2 % on a 100 spend; the funding row would add -0.05 %.
        assert!(
            (stats.profit - 8.0).abs() < 1e-9,
            "{label} profit={}",
            stats.profit
        );
        assert!(
            (stats.max_dd - 2.0).abs() < 1e-9,
            "{label} max_dd={}",
            stats.max_dd
        );
    }
    let base = strategy_base_on(&conn, &current, false).expect("percent base");
    let base = base.data().expect("percent base is comparable");
    for group in s.strategies.iter().chain(&base.strategies) {
        assert_eq!(group.n, 2, "{}", group.key);
        assert!(
            (group.profit - 8.0).abs() < 1e-9,
            "{} profit={}",
            group.key,
            group.profit
        );
        assert!(
            (group.raw_profit - 7.5).abs() < 1e-9,
            "{} raw={}",
            group.key,
            group.raw_profit
        );
        assert!(
            (group.avg_order - 100.0).abs() < 1e-9,
            "{} avg_order",
            group.key
        );
    }
    let calendar = calendar::calendar_period_from(&conn, &current, None, false).expect("reads");
    let calendar = calendar.data().expect("percent calendar is comparable");
    let profit: f64 = calendar.current.iter().map(|cell| cell.totals.profit).sum();
    assert!((profit - s.cur.profit).abs() < 1e-9, "calendar={profit}");
    drop(conn);
    remove_db(&path);
}
