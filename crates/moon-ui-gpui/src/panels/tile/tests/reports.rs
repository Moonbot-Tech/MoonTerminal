//! Measured time, money and scope checks over the real replica reader.

use super::super::report::{Generations, ReportKey, read_on};
use super::super::{Gap, Unit};
use crate::test_support::fixtures;
use jiff::tz::TimeZone;
use moon_core::config::presets::library::{ReportMetric as Metric, TilePeriod};
use moon_core::config::presets::sections::blocks::TableCores;
use moon_core::config::{WorkspaceMembership, WorkspaceMode};
use moon_core::db::{self, PeriodBasis, ReportFilter, RowScope};
use rusqlite::{Connection, params};

/// 2025-01-02 at 00:00 UTC. The third trade is a loss on the boundary.
const MIDNIGHT: i64 = 1_735_776_000;
const AHEAD: i32 = 3 * 3600;

/// Two hidden cores, an emulator row and a soft deletion must never reach the same total.
fn replica() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE orders_rep (
            core_uid INTEGER, newrecid INTEGER, buydate INTEGER, closedate INTEGER,
            profitbtc REAL, spentbtc REAL, basecurrency INTEGER, emulator INTEGER, deleted INTEGER,
            sellreason TEXT
        );",
    )
    .unwrap();
    for (core, id, close, profit, spend, emu, deleted) in [
        (1, 1, -60, 6, 100, 0, 0),
        (1, 2, -1, 0, 200, 0, 0),
        (1, 3, 0, -2, 300, 0, 0),
        (1, 4, 1, 3, 400, 0, 0),
        (1, 5, 1, 500, 100, 1, 0),
        (1, 6, 1, 800, 100, 0, 1),
        (2, 7, 1, 900, 100, 0, 0),
        (3, 8, 1, 700, 100, 0, 0),
    ] {
        let local = MIDNIGHT + i64::from(AHEAD) + close;
        conn.execute(
            "INSERT INTO orders_rep VALUES (?1,?2,?3,?4,?5,?6,1,?7,?8,
                CASE WHEN ?2=2 THEN 'Funding' ELSE 'Exit' END)",
            params![core, id, local - 15, local, profit, spend, emu, deleted],
        )
        .unwrap();
    }
    conn.execute(
        "INSERT INTO orders_rep VALUES (1,9,?1,0,13,170,1,0,0,'')",
        [MIDNIGHT + i64::from(AHEAD) - 30],
    )
    .unwrap();
    conn
}

/// The same display axis and real-only filter as the docked Report with open positions on.
fn filter() -> ReportFilter {
    let mut axis = db::ReportAxis::from_measured(Default::default(), TimeZone::UTC);
    axis.observe(
        1,
        db::OffsetSegment {
            from_utc: 0,
            offset_secs: AHEAD,
        },
    );
    ReportFilter {
        axis,
        core_uids: vec![1],
        rows: RowScope::ClosedAndOpenIfCurrent,
        emulator: Some(false),
        ..Default::default()
    }
}

/// Independently compare every published amount and count against the existing footer and wins reads.
fn check_footer(conn: &Connection, key: &ReportKey, expected: f64, expected_closed: i64) {
    let snapshot = db::read_snapshot(conn).unwrap();
    let footer = db::query_totals(&snapshot, &key.selection.filter).unwrap();
    let wins = db::query_report_wins(&snapshot, &key.selection.filter).unwrap();
    let tile = read_on(&snapshot, &key.selection).unwrap();
    assert_eq!(tile.total.totals, footer);
    assert_eq!(tile.total.totals.quotes.orders, expected_closed);
    assert_eq!(tile.total.outcomes.closed, wins.1);
    assert_eq!(tile.total.outcomes.wins, wins.0);
    let (gain, loss) = tile.total.outcomes.gains_losses().unwrap();
    let (mixed, usdt) = crate::panels::report::footer_valuation(&footer.quotes);
    let realized = if mixed {
        usdt.unwrap().profit
    } else {
        footer.quotes.totals.first().unwrap().profit
    };
    assert_eq!(gain - loss, realized);
    assert_eq!(realized, expected);
    let amount = tile.number(Metric::Profit).unwrap();
    assert_eq!(amount.value, realized);
    assert_eq!(amount.unit, Unit::Money(db::QuoteCurrency::usdt()));
    assert_eq!(
        tile.number(Metric::Deals).unwrap().value,
        expected_closed as f64
    );
    assert_eq!(
        tile.number(Metric::WinRate).unwrap().value,
        wins.0 as f64 / wins.1 as f64 * 100.0
    );
    assert_eq!(
        tile.days.iter().map(|d| d.totals.open.orders).sum::<i64>(),
        footer.open.orders
    );
    assert_eq!(
        tile.days
            .iter()
            .flat_map(|d| &d.totals.open.totals)
            .map(|q| q.profit)
            .sum::<f64>(),
        footer.open.totals.iter().map(|q| q.profit).sum::<f64>()
    );
}

/// Trace the real SQLite statements. A second full money pass or calendar grouping on
/// a number-only tile wastes most of a long-period refresh even when the totals agree.
#[test]
fn a_line_and_its_headline_share_one_money_pass_and_numbers_skip_calendar_work() {
    use rusqlite::trace::{TraceEvent, TraceEventCodes};
    use std::cell::RefCell;
    thread_local! {
        static STATEMENTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }
    let mut conn = replica();
    conn.trace_v2(
        TraceEventCodes::SQLITE_TRACE_STMT,
        Some(|event: TraceEvent<'_>| {
            if let TraceEvent::Stmt(stmt, _) = event {
                STATEMENTS.with_borrow_mut(|seen| seen.push(stmt.sql().to_lowercase()));
            }
        }),
    )
    .unwrap();
    let mut key = ReportKey::at(
        filter(),
        TilePeriod::Days7,
        MIDNIGHT + 60,
        Generations::default(),
    )
    .unwrap();
    let mut figures = Vec::new();
    for daily in [false, true] {
        key.selection.daily = daily;
        STATEMENTS.take();
        let series = read_on(&conn, &key.selection).unwrap();
        let sql = STATEMENTS.take();
        let money = sql
            .iter()
            .filter(|s| s.contains("spentbtc") && s.contains("profitbtc"))
            .count();
        assert_eq!(money, 1, "{sql:?}");
        assert_eq!(sql.iter().any(|s| s.contains("group by day_start")), daily);
        assert_eq!(series.days.len(), if daily { 7 } else { 0 });
        assert_eq!(series.total.totals.open.orders, 1);
        figures.push(
            [
                Metric::Profit,
                Metric::WinRate,
                Metric::Deals,
                Metric::AverageOrder,
                Metric::ProfitFactor,
            ]
            .map(|metric| series.number(metric).unwrap()),
        );
    }
    assert_eq!(figures[0], figures[1]);
}

/// A core-local timestamp ahead of UTC still crosses the selected day at the same instant.
#[test]
fn midnight_and_open_positions_match_report() {
    let conn = replica();
    let key =
        |now| ReportKey::at(filter(), TilePeriod::Today, now, Generations::default()).unwrap();
    let before = key(MIDNIGHT - 1);
    let after = key(MIDNIGHT);
    assert_ne!(before, after);
    assert_eq!(before.selection.filter.date_from, Some(MIDNIGHT - 86400));
    assert_eq!(after.selection.filter.date_from, Some(MIDNIGHT));
    assert_eq!(after.selection.filter.date_to, None);
    // Today reaches forward with no upper bound, even if a core has already reported later rows.
    check_footer(&conn, &before, 7., 4);
    check_footer(&conn, &after, 1., 2);
    let day = read_on(&conn, &after.selection).unwrap();
    assert_eq!(day.total.totals.open.orders, 1);
    assert_eq!(day.total.totals.open.totals[0].profit, 13.);
    assert!(day.line(Metric::Profit).is_none());
    let yesterday = ReportKey::at(
        filter(),
        TilePeriod::Yesterday,
        MIDNIGHT,
        Generations::default(),
    )
    .unwrap();
    check_footer(&conn, &yesterday, 6., 2);
    assert_eq!(
        read_on(&conn, &yesterday.selection)
            .unwrap()
            .number(Metric::ProfitFactor),
        Err(Gap::NoLosses)
    );
}

/// Daily rows keep open positions once, and ratios use period sums instead of an average of days.
#[test]
fn daily_components_reconcile_on_the_realized_report_axis() {
    let conn = replica();
    let key = ReportKey::at(
        filter(),
        TilePeriod::Days7,
        MIDNIGHT + 1,
        Generations::default(),
    )
    .unwrap();
    check_footer(&conn, &key, 7., 4);
    let series = read_on(&conn, &key.selection).unwrap();
    assert_eq!(series.days.len(), 7);
    assert_eq!(series.days.last().unwrap().totals.open.orders, 1);
    for metric in [Metric::Deals, Metric::Profit] {
        let daily = series.line(metric).unwrap();
        assert_eq!(
            daily.into_iter().flatten().sum::<f64>(),
            series.number(metric).unwrap().value
        );
    }
    // The 200 belongs to funding, never the entry of an ordinary order.
    let average = series.number(Metric::AverageOrder).unwrap();
    assert_eq!(average.value, (100. + 300. + 400.) / 3.);
    assert_eq!(average.excluded_orders, 1);
    assert_eq!(series.number(Metric::ProfitFactor).unwrap().value, 4.5);
    assert_eq!(series.number(Metric::WinRate).unwrap().value, 50.);
    let mut closed_only = key;
    closed_only.selection.filter.rows = RowScope::Closed;
    check_footer(&conn, &closed_only, 7., 4);
    assert_eq!(
        read_on(&conn, &closed_only.selection)
            .unwrap()
            .total
            .totals
            .open
            .orders,
        0
    );
}

/// A mixed period must project even a single-currency day into the whole period's unit.
#[test]
fn a_new_rate_changes_both_the_footer_and_the_line() {
    let conn = replica();
    conn.execute_batch(
        "ATTACH DATABASE ':memory:' AS valuation;
         CREATE TABLE valuation.trade_values (
             source_kind INTEGER, core_uid INTEGER, row_id INTEGER, algorithm_version INTEGER,
             closedate INTEGER, quote_ordinal INTEGER, profit_quote REAL, spent_quote REAL,
             profit_usdt REAL, spent_usdt REAL, rate_usdt REAL
         );
         UPDATE orders_rep SET basecurrency=8 WHERE newrecid IN (1,2);",
    )
    .unwrap();
    let mut key = ReportKey::at(
        filter(),
        TilePeriod::Days7,
        MIDNIGHT + 1,
        Generations::default(),
    )
    .unwrap();
    let unpriced = read_on(&conn, &key.selection).unwrap();
    assert_eq!(unpriced.number(Metric::Profit), Err(Gap::Unpriced));
    assert!(unpriced.line(Metric::Profit).is_none());
    assert_eq!(unpriced.number(Metric::Deals).unwrap().value, 4.);
    assert_eq!(unpriced.number(Metric::ProfitFactor), Err(Gap::Unpriced));
    for (rate, expected) in [(2., 13.), (3., 19.)] {
        conn.execute("DELETE FROM valuation.trade_values", [])
            .unwrap();
        conn.execute(
            "INSERT INTO valuation.trade_values
             SELECT 0, core_uid, newrecid, ?1, closedate, basecurrency, profitbtc, spentbtc,
                    ?2 * profitbtc, ?2 * spentbtc, ?2 FROM orders_rep WHERE basecurrency=8",
            params![db::valuation::ALGORITHM_VERSION, rate],
        )
        .unwrap();
        let previous = key.clone();
        key.generations.valuation += 1;
        assert_ne!(key, previous);
        check_footer(&conn, &key, expected, 4);
        let tile = read_on(&conn, &key.selection).unwrap();
        let line = tile.line(Metric::Profit).unwrap();
        assert_eq!(line[5], Some(6. * rate));
        assert_eq!(line[6], Some(1.));
        assert_eq!(line.into_iter().flatten().sum::<f64>(), expected);
        let average = tile.number(Metric::AverageOrder).unwrap();
        assert_eq!(average.value, (100. * rate + 300. + 400.) / 3.);
        assert_eq!(average.excluded_orders, 1);
    }
}

/// Compare the real, freshly constructed Report filter, including its selected cores,
/// date bounds, closed/open scope and axis. Display names have no effect on a sum.
#[test]
fn the_default_report_and_the_tile_request_the_same_rows() {
    use gpui::AppContext as _;
    crate::panels::common::tests::with_panel(
        concat!(
            module_path!(),
            "::the_default_report_and_the_tile_request_the_same_rows"
        ),
        |test| {
            let panel = test.step(|backend, window, cx| {
                cx.new(|cx| {
                    crate::panels::report::ReportPanel::new(
                        backend.clone(),
                        "UNIT_01".into(),
                        window,
                        cx,
                    )
                })
            });
            let actual = panel.read_with(&test.app, |panel, cx| panel.aggregate_filter(cx));
            // Resolve at the same civil day even if this test crosses midnight.
            let now = actual.date_from.expect("the Report starts at Today");
            let read = |b: &crate::Backend| {
                ReportKey::resolve(b, "UNIT_01", &TableCores::All, TilePeriod::Today, now).unwrap()
            };
            let tile = test.backend.read_with(&test.app, |b, _| read(b));
            assert_eq!(tile.selection.filter, actual);
            test.backend.update(&mut test.app, |b, _| {
                b.config.servers[0].name = "RENAMED".into();
                assert_eq!(read(b), tile);
            });
        },
    );
}

/// The Report can show a different slice while the tile still measures realized real trades.
#[test]
fn report_toolbar_cannot_retarget_a_tile() {
    fixtures::with_visual_backend(
        concat!(module_path!(), "::report_toolbar_cannot_retarget_a_tile"),
        1,
        |backend, cx| {
            backend.update(cx, |b, _| {
                let key = |b: &crate::Backend| {
                    ReportKey::resolve(b, "UNIT_01", &TableCores::All, TilePeriod::Days7, MIDNIGHT)
                        .unwrap()
                };
                let original = key(b);
                b.layout.report_filters.insert(
                    "report-filters:dock".into(),
                    moon_core::config::ReportFilterPrefs {
                        period: Some("p-today".into()),
                        kind: Some("emu".into()),
                        side: Some("short".into()),
                        deleted_only: Some(true),
                        period_basis: Some("open".into()),
                        show_open: Some(false),
                        enabled_strategies_only: Some(true),
                        strategy_name_mask: Some("  entry  ".into()),
                        ..Default::default()
                    },
                );
                let changed = key(b);
                assert_eq!(original, changed);
                assert_eq!(
                    changed.selection.filter.period_basis,
                    PeriodBasis::CloseDate
                );
                assert_eq!(changed.selection.filter.side, db::SideFilter::All);
                assert_eq!(changed.selection.filter.emulator, Some(false));
                assert_eq!(
                    changed.selection.filter.rows,
                    RowScope::ClosedAndOpenIfCurrent
                );
                assert!(!changed.selection.filter.deleted_only);
                assert!(!changed.selection.filter.enabled_strategies_only);
                assert!(changed.selection.filter.strategy_name_mask.is_empty());
                b.layout
                    .workspace_mode_by_group
                    .insert("UNIT_01".into(), WorkspaceMode::AutoTrading);
                let previous = key(b);
                assert_eq!(original, previous);
                let mut same_axis = previous.clone();
                same_axis.selection.filter.axis = filter().axis;
                check_footer(&replica(), &same_axis, 7., 4);
                assert_eq!(previous.selection.filter.valuation, b.valuation_mode());
                // Settings owns the saved mode. Compare the two resolved reads without
                // writing a setting from a panel or changing the other query inputs.
                let mut filter = previous.selection.filter.clone();
                filter.valuation = db::valuation::ValuationMode::Current;
                let current = ReportKey::at(
                    filter,
                    TilePeriod::Days7,
                    MIDNIGHT,
                    previous.generations.clone(),
                )
                .unwrap();
                assert_ne!(current, previous);
                assert_eq!(
                    current.selection.filter.valuation,
                    db::valuation::ValuationMode::Current
                );
            });
        },
    );
}

/// Two membership-hidden cores and a pin outside the AUTO rail cannot broaden any read.
#[test]
fn workspace_membership_and_auto_intersections_precede_the_database() {
    fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::workspace_membership_and_auto_intersections_precede_the_database"
        ),
        3,
        |backend, cx| {
            backend.update(cx, |b, _| {
                b.opening_group_windows.insert("UNIT_01".into());
                for server in b.config.servers.iter_mut().skip(1) {
                    server.workspace_membership = WorkspaceMembership::AutoOnly;
                }
                let resolve = |b: &crate::Backend, selection| {
                    ReportKey::resolve(b, "UNIT_01", &selection, TilePeriod::Days7, MIDNIGHT + 1)
                };
                let mut key = resolve(b, TableCores::All).unwrap();
                assert_eq!(key.selection.filter.core_uids, [1]);
                assert_eq!(key.selection.filter.rows, RowScope::ClosedAndOpenIfCurrent);
                assert_eq!(key.selection.filter.emulator, Some(false));
                key.selection.filter.axis = filter().axis;
                check_footer(&replica(), &key, 7., 4);
                assert_eq!(resolve(b, TableCores::Uids(vec![2, 3])), Err(Gap::NoCore));
                b.layout
                    .workspace_mode_by_group
                    .insert("UNIT_01".into(), WorkspaceMode::AutoTrading);
                b.layout
                    .auto_workspace_core_by_group
                    .insert("UNIT_01".into(), 2);
                assert_eq!(
                    resolve(b, TableCores::All)
                        .unwrap()
                        .selection
                        .filter
                        .core_uids,
                    [2]
                );
                assert_eq!(resolve(b, TableCores::Uids(vec![1])), Err(Gap::NoCore));
                assert_eq!(
                    resolve(b, TableCores::Uids(vec![1, 2])),
                    resolve(b, TableCores::Uids(vec![2]))
                );
            });
        },
    );
}
