//! Per-core spend-basis detection.
//!
//! The cached [`super::margin_cores`] wrapper is deliberately untested: it is a TTL around
//! [`super::probe`], and a process-wide cache cannot be exercised from tests that run in
//! parallel without them fighting over the same slot. Everything the verdict depends on lives
//! in the probe.

use super::*;
use moon_report_model::basis::{BasisNumber, BasisRow, BasisValue};
use rusqlite::Connection;
use rusqlite::types::ValueRef;

/// In-memory replica carrying every column the probe needs.
///
/// Args:
///     rows: `(core_uid, boughtq, buyprice, lev, spentbtc, sellreason)` fixtures.
///
/// Returns:
///     Seeded report connection.
fn seed(rows: &[(i64, f64, f64, i64, f64, &str)]) -> Connection {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(
        "CREATE TABLE orders_rep(
            core_uid INTEGER, closedate INTEGER, boughtq REAL, buyprice REAL,
            lev INTEGER, spentbtc REAL, sellreason TEXT, deleted INTEGER
         );",
    )
    .unwrap();
    for (uid, bq, bp, lev, spent, reason) in rows {
        c.execute(
            "INSERT INTO orders_rep(
                core_uid, closedate, boughtq, buyprice, lev, spentbtc, sellreason, deleted
             ) VALUES (?1, 1700000000, ?2, ?3, ?4, ?5, ?6, 0)",
            rusqlite::params![uid, bq, bp, lev, spent, reason],
        )
        .unwrap();
    }
    c
}

/// One margin row: the core posted `notional / leverage`, plus the fee already baked in.
fn margin_row(uid: i64, lev: i64) -> (i64, f64, f64, i64, f64, &'static str) {
    let (bq, bp) = (100.0, 2.0);
    (
        uid,
        bq,
        bp,
        lev,
        bq * bp / lev as f64 * 1.0002,
        "Sell Price",
    )
}

/// One notional row: the core posted the whole traded value.
fn notional_row(uid: i64, lev: i64) -> (i64, f64, f64, i64, f64, &'static str) {
    let (bq, bp) = (100.0, 2.0);
    (uid, bq, bp, lev, bq * bp * 1.0002, "Sell Price")
}

/// A core whose spend column reconstructs the notional only after multiplying by the row's
/// leverage must be flagged, or its turnover is understated by that factor.
#[test]
fn margin_core_is_detected_across_mixed_leverage() {
    // One core, four different leverages — the multiplier is per-row, not per-core.
    let rows: Vec<_> = [5, 10, 25, 100]
        .iter()
        .map(|lev| margin_row(7, *lev))
        .collect();
    let cores = probe(&seed(&rows)).unwrap();
    assert_eq!(cores, HashSet::from([7]));
}

/// The common convention must stay unflagged: multiplying a notional core by leverage would
/// inflate its volume by up to 100×.
#[test]
fn notional_core_is_not_flagged() {
    let rows: Vec<_> = [5, 20].iter().map(|lev| notional_row(3, *lev)).collect();
    assert!(probe(&seed(&rows)).unwrap().is_empty());
}

/// An inverse COIN-M core matches NEITHER candidate, because `boughtq` counts contracts. A few
/// coincidental hits must not elect it margin — the live replica had 11 such hits in 6 637 rows.
#[test]
fn inverse_core_with_coincidental_hits_defaults_to_notional() {
    let mut rows = vec![
        // Contracts against a coin-denominated spend: neither candidate reconstructs it.
        (9, 2537.0, 128_146.0, 15, 2.05, "Sell Price"),
        (9, 14374.0, 3629.0, 20, 1.28, "Sell Price"),
    ];
    // Two rows that happen to look like margin, still a minority of the core's four.
    rows.push(margin_row(9, 10));
    rows.push(margin_row(9, 10));
    assert!(probe(&seed(&rows)).unwrap().is_empty());
}

/// A bare majority is what decides it, so the tie must fall to the safe default.
#[test]
fn an_even_split_stays_notional() {
    let rows = vec![margin_row(4, 10), notional_row(4, 10)];
    assert!(probe(&seed(&rows)).unwrap().is_empty());
}

/// Funding rows carry `spentbtc = boughtq` and match neither convention; counting them would
/// dilute the majority a real margin core needs.
#[test]
fn funding_rows_do_not_dilute_the_verdict() {
    let mut rows = vec![margin_row(2, 10), margin_row(2, 25)];
    // Three funding pseudo-orders on the same core, each with spend == quantity.
    for _ in 0..3 {
        rows.push((2, 350.0, 0.0013, 10, 350.0, "Funding"));
    }
    assert_eq!(probe(&seed(&rows)).unwrap(), HashSet::from([2]));
}

/// A source missing any probe input cannot be classified, and must not error the read.
#[test]
fn source_without_the_inputs_is_skipped() {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch("CREATE TABLE orders_rep(core_uid INTEGER, closedate INTEGER);")
        .unwrap();
    assert!(probe(&c).unwrap().is_empty());
}

/// Without margin cores the factor must collapse to a literal, keeping the common SQL free of a
/// per-row CASE.
#[test]
fn factor_is_one_without_margin_cores() {
    assert_eq!(notional_factor_expr("o", &HashSet::new()), "1");
}

/// The factor names the row's own leverage and floors it at 1 — the replica holds a `lev = 0` row,
/// and a zero multiplier would erase that trade from the turnover.
#[test]
fn factor_uses_row_leverage_and_floors_it() {
    let sql = notional_factor_expr("o", &HashSet::from([5]));
    assert!(sql.contains("o.core_uid IN (5)"), "{sql}");
    assert!(sql.contains("MAX(COALESCE(o.lev, 1), 1)"), "{sql}");
}

/// Preserve both storage class and the arithmetic type SQLite assigns to nonnumeric inputs.
fn basis_value(raw: ValueRef<'_>, coerced: ValueRef<'_>) -> BasisValue {
    match raw {
        ValueRef::Null => BasisValue::Null,
        ValueRef::Integer(value) => BasisValue::Integer(value),
        ValueRef::Real(value) => BasisValue::Real(value),
        _ => BasisValue::NonNumeric(match coerced {
            ValueRef::Integer(value) => BasisNumber::Integer(value),
            ValueRef::Real(value) => BasisNumber::Real(value),
            _ => panic!("SQLite arithmetic did not produce a number"),
        }),
    }
}

/// Compare the folded raw rows with the original SQL aggregate before combining sources.
fn compare_basis_rows(
    conn: &Connection,
    table: &str,
    extra: &str,
    optional_columns: &str,
) -> HashSet<u64> {
    let aggregate = format!(
        "SELECT core_uid,
                SUM(CASE WHEN abs(spentbtc * lev / (boughtq * buyprice) - 1) < 0.02
                         THEN 1 ELSE 0 END),
                COUNT(*)
           FROM {table}
          WHERE closedate > 0 AND lev > 1 AND boughtq > 0 AND buyprice > 0 AND spentbtc > 0
                {extra}
          GROUP BY core_uid",
    );
    let mut stmt = conn.prepare(&aggregate).unwrap();
    let expected = stmt
        .query_map([], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?))))
        .unwrap()
        .collect::<rusqlite::Result<std::collections::HashMap<i64, (i64, i64)>>>()
        .unwrap();

    let mut stmt = conn
        .prepare(&format!(
            "SELECT core_uid, closedate, lev, spentbtc, boughtq, buyprice,
                    closedate * 1, lev * 1, spentbtc * 1, boughtq * 1, buyprice * 1,
                    {optional_columns}
               FROM {table}",
        ))
        .unwrap();
    let mut seen = HashSet::new();
    let mut folded = BasisProbe::default();
    let mut rows = stmt.query([]).unwrap();
    while let Some(row) = rows.next().unwrap() {
        let value = |index: usize| {
            basis_value(row.get_ref(index).unwrap(), row.get_ref(index + 5).unwrap())
        };
        let core = row.get(0).unwrap();
        seen.insert(core);
        folded.observe_row(
            core,
            &BasisRow {
                closed: value(1),
                lev: value(2),
                spentbtc: value(3),
                boughtq: value(4),
                buyprice: value(5),
                funding: matches!(row.get_ref(11).unwrap(), ValueRef::Text(b"Funding")),
                deleted: !matches!(
                    row.get_ref(12).unwrap(),
                    ValueRef::Null | ValueRef::Integer(0) | ValueRef::Real(0.0)
                ),
            },
        );
    }
    for core in seen {
        assert_eq!(
            folded.counts(core),
            expected.get(&core).copied(),
            "{table} core {core}"
        );
    }
    let winners = expected
        .into_iter()
        .filter_map(|(core, (margin, total))| (margin * 2 > total).then_some(core as u64))
        .collect::<HashSet<_>>();
    assert_eq!(
        folded.margin_cores().collect::<HashSet<_>>(),
        winners,
        "{table}"
    );
    winners
}

/// Match the original SQL's source-local vote and its notional expression on the replica fixture.
#[test]
fn rust_basis_vote_and_notional_match_sql() {
    use moon_report_model::basis::traded_notional;

    let conn = seed(&[
        margin_row(-7, 5),
        margin_row(-7, 10),
        notional_row(-7, 5),
        margin_row(4, 10),
        notional_row(4, 10),
        margin_row(5, 5),
        (5, 100.0, 2.0, 25, 100.0, "Funding"),
        (5, 100.0, 2.0, 25, 100.0, "Funding"),
    ]);
    conn.execute_batch(
        "UPDATE orders_rep SET deleted=1 WHERE core_uid=4 AND spentbtc<100;
         INSERT INTO orders_rep VALUES (5, 0, 100, 2, 20, 200, 'Sell Price', 0);
         INSERT INTO orders_rep VALUES (5, 1700000000, 100, 2, 1, 200, 'Sell Price', 0);
         INSERT INTO orders_rep VALUES (5, 1700000000, 0, 2, 20, 200, 'Sell Price', 0);
         INSERT INTO orders_rep VALUES (5, 1700000000, 100, 2, NULL, 200, 'Sell Price', 0);
         INSERT INTO orders_rep VALUES (6, 1700000000, 100, 2, 5, 50, NULL, NULL);
         INSERT INTO orders_rep VALUES (8, 1700000000, 'invalid', 2, 5, 40, NULL, NULL);
         INSERT INTO orders_rep VALUES (9, 1700000000, 100, 2, 5, NULL, NULL, NULL);
         INSERT INTO orders_rep VALUES (10, 1700000000, 100, 2, 5, 40, X'46756E64696E67', '0x0');
         CREATE TABLE closed_sell_reports (
             core_uid INTEGER, closedate INTEGER, boughtq INTEGER, buyprice INTEGER,
             lev INTEGER, spentbtc INTEGER
         );
         INSERT INTO closed_sell_reports VALUES
             (-7, 1700000000, 100, 2, 5, 200),
             (-7, 1700000000, 100, 2, 5, 200),
             (6, 1700000000, 100, 2, 5, 50);",
    )
    .unwrap();
    // The integer-affinity legacy row divides 250 by 200 as integers. Neither casting it to
    // real nor summing votes across sources would produce the original set.
    let mut expected = HashSet::new();
    for (table, extra, optional_columns) in [
        (
            "orders_rep",
            "AND COALESCE(sellreason,'') <> 'Funding' AND COALESCE(deleted,0) = 0",
            "sellreason, deleted",
        ),
        ("closed_sell_reports", "", "NULL, NULL"),
    ] {
        expected.extend(compare_basis_rows(&conn, table, extra, optional_columns));
    }
    assert_eq!(expected, HashSet::from([-7_i64 as u64, 5, 6]));
    let actual = probe(&conn).unwrap();
    assert_eq!(actual, expected);

    let factor = notional_factor_expr("o", &actual);
    let mut stmt = conn
        .prepare(&format!(
            "SELECT o.core_uid, o.spentbtc, o.lev, o.spentbtc * {factor} FROM orders_rep o WHERE o.spentbtc IS NOT NULL",
        ))
        .unwrap();
    let mut rows = stmt.query([]).unwrap();
    while let Some(row) = rows.next().unwrap() {
        let core = row.get::<_, i64>(0).unwrap();
        let spent = row.get::<_, f64>(1).unwrap();
        let leverage = row.get::<_, Option<f64>>(2).unwrap();
        let sql = row.get::<_, f64>(3).unwrap();
        assert_eq!(
            traded_notional(spent, leverage, actual.contains(&(core as u64))),
            sql
        );
    }
}
