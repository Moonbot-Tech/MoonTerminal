//! Differential coverage for denomination and volume guards on SQLite replica rows.

use rusqlite::Connection;
use rusqlite::types::ValueRef;

use moon_report_model::quote::coin_m_rules::{
    CoreIdentity, DenominationRow, Fact, NumericFact, TextFact, evaluate_denomination,
};

use super::*;

/// Preserve missing columns, NULL values and known SQLite text independently.
fn text(cell: ValueRef<'_>, present: bool) -> Fact<TextFact<'_>> {
    match cell {
        _ if !present => Fact::Missing,
        ValueRef::Null => Fact::Null,
        ValueRef::Text(bytes) => Fact::Value(TextFact::Text(bytes)),
        ValueRef::Blob(bytes) => Fact::Value(TextFact::Blob(bytes)),
        _ => Fact::Invalid,
    }
}

/// Preserve trusted integer storage separately from numeric similarity.
fn quote(cell: ValueRef<'_>, present: bool) -> Fact<i64> {
    match cell {
        _ if !present => Fact::Missing,
        ValueRef::Null => Fact::Null,
        ValueRef::Integer(value) => Fact::Value(value),
        _ => Fact::Invalid,
    }
}

/// Decode the keys that compare equal to signed ids in the SQL membership check.
fn core(cell: ValueRef<'_>) -> Option<CoreIdentity> {
    match cell {
        ValueRef::Integer(id) => Some(CoreIdentity {
            id,
            integer_storage: true,
        }),
        ValueRef::Real(id)
            if id.fract() == 0.0 && (i64::MIN as f64..-(i64::MIN as f64)).contains(&id) =>
        {
            Some(CoreIdentity {
                id: id as i64,
                integer_storage: false,
            })
        }
        _ => None,
    }
}

/// Keep SQLite's arithmetic conversion for non-numeric cells in numeric-affinity columns.
fn numeric(cell: ValueRef<'_>, coercion: Option<f64>) -> NumericFact {
    match cell {
        ValueRef::Null => NumericFact::Absent,
        ValueRef::Integer(value) => NumericFact::Number(value as f64),
        ValueRef::Real(value) => NumericFact::Number(value),
        _ => NumericFact::NonNumeric(coercion.expect("non-null arithmetic coercion")),
    }
}

/// Compare independent SQL and pure model interpretations for every row of one fixture source.
pub(super) fn check(conn: &Connection, table: &str, cols: &std::collections::HashSet<String>) {
    let source_column = |name: &str| {
        if cols.contains(name) {
            format!("r.{name}")
        } else {
            "NULL".to_string()
        }
    };
    let physical = [
        "basecurrency",
        "fname",
        "coin",
        "sellreason",
        "core_uid",
        "closedate",
        "buyprice",
        "spentbtc",
    ]
    .map(source_column)
    .join(", ");
    let sql = format!(
        "SELECT {physical}, ({closed}) * 1.0, ({price}) * 1.0, {settled}, {ordinal},
                {same_currency}, {unpriceable}
           FROM {table} r ORDER BY r.rowid",
        closed = source_column("closedate"),
        price = source_column("buyprice"),
        settled = settled_amount_expr("r", cols, "spentbtc"),
        ordinal = effective_ordinal_expr("r", cols),
        same_currency = prices_share_money_quote_expr("r", cols),
        unpriceable = unpriceable_liquidation_expr("r", cols),
    );
    let cores = coin_m::cores();
    let mut statement = conn.prepare(&sql).unwrap();
    let mut rows = statement.query([]).unwrap();
    let mut index = 0;
    while let Some(row) = rows.next().unwrap() {
        index += 1;
        let facts = DenominationRow {
            quote: quote(row.get_ref(0).unwrap(), cols.contains("basecurrency")),
            filename: text(row.get_ref(1).unwrap(), cols.contains("fname")),
            coin: text(row.get_ref(2).unwrap(), cols.contains("coin")),
            sell_reason: text(row.get_ref(3).unwrap(), cols.contains("sellreason")),
            core: core(row.get_ref(4).unwrap()),
            closed_at: numeric(row.get_ref(5).unwrap(), row.get(8).unwrap()),
            buy_price: numeric(row.get_ref(6).unwrap(), row.get(9).unwrap()),
        };
        let observed = evaluate_denomination(&facts, &cores);
        let fixture = format!("{table} row {index}");
        assert_eq!(
            observed.settled_amount(row.get(7).unwrap()),
            row.get::<_, Option<f64>>(10).unwrap(),
            "{fixture} amount"
        );
        assert_eq!(
            observed.ordinal,
            row.get::<_, Option<i64>>(11).unwrap(),
            "{fixture} ordinal"
        );
        assert_eq!(
            observed.prices_share_money_quote,
            row.get::<_, bool>(12).unwrap(),
            "{fixture} price eligibility"
        );
        assert_eq!(
            observed.unpriceable_liquidation,
            row.get::<_, Option<bool>>(13).unwrap(),
            "{fixture} liquidation volume"
        );
    }
}

/// Exercise the legacy, nullable, invalid and direct-market cases the amount fixtures omit.
#[test]
fn coin_m_price_and_liquidation_eligibility_follow_sql() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE orders_rep (
            core_uid, closedate INTEGER, sellreason TEXT, coin TEXT, fname TEXT,
            buyprice REAL, spentbtc REAL, basecurrency
         );
         INSERT INTO orders_rep VALUES
            (-7, 1711700027, 'Sell Price', 'ETH_0927', 'UNIT_01_USD-ETH_0927', 3600, 0.5, 1),
            (12, 1711700027, 'Sell Price', 'ETH_0927', 'UNIT_02_USD-ETH_0927', 3600, 0.5, 1),
            (-7, 1711700027, 'Sell Price', 'ETH_0927', 'USD-HEDGE_USDT-ETH_0927', 3600, 30, 1),
            (-7, 1711700027, 'Sell Price', 'ETH_0927', NULL, 3600, 30, 1),
            (-7, 1711700027, 'Sell Price', 'ETH_0927', 'UNIT_01_usd-ETH_0927', 3600, 0.5, 1),
            (-7, 1711700027, 'Sell Price', 'ETH_rp', 'UNIT_01_USD-ETH_RP', 3600, 0.5, 1),
            (-7, 1704067199, 'LIQUIDATION', 'ETH_RP', NULL, 20, 2, 1),
            (-7, 1704067200, 'LIQUIDATION', 'ETH_RP', '', 20, 2, 1),
            (-7, 1711700027, 'LIQUIDATION', 'ETH_RP', ' ', 20, 2, 1),
            (42, 1711700027, 'LIQUIDATION', 'ETH_RP', NULL, 20, 2, 1),
            (-7, 1711700027, 'liquidation', 'ETH_RP', NULL, 20, 2, 1),
            (-7, 1711700027, 'LIQUIDATION', 'ETH_RP', NULL, NULL, 2, 1),
            (-7, 1711700027, 'LIQUIDATION', 'ETH_RP', NULL, 0, 2, 1),
            (-7, 1711700027, 'LIQUIDATION', 'ETH_RP', NULL, -2, 2, 1),
            (-7, 1711700027, 'LIQUIDATION', 'ETH_RP', NULL, 'invalid', 2, 1),
            (-7, 1711700027, 'LIQUIDATION', 'ETH_RP', NULL, 1e999, 0, 1),
            (-7, 1711700027, 'LIQUIDATION', 'ETH_RP', NULL, 20, 2, 8),
            (-7, 1711700027, 'LIQUIDATION', 'ETH_RP', NULL, 20, 2, 1.0),
            (-7, 1711700027, 'LIQUIDATION', 'ETH_RP', NULL, 20, 2, '1'),
            (-7, 1711700027, 'LIQUIDATION', 'ETH_RP', NULL, 20, 2, NULL),
            (-7, 1711700027, 'LIQUIDATION', NULL, NULL, 20, 2, 1),
            (-7, 1711700027, NULL, 'ETH_RP', NULL, 20, 2, 1),
            (-7, 1711700027, NULL, 'ETH', NULL, 20, 2, 1),
            (-7.0, 1711700027, 'LIQUIDATION', 'ETH_RP', NULL, 20, 2, 1),
            (-7, 1711700027, CAST('liquidation' AS BLOB), 'BTC_RP', NULL, 20, 2, 1),
            (-7, 1711700027, CAST('LIQUIDATION' AS BLOB), 'BTC_RP', NULL, 20, 2, 1),
            (-7, 1711700027, 'LIQUIDATION', 'BTC_RP', X'', 20, 2, 1),
            (-7, 1711700027, 'Sell Price', X'FF5F525000', X'FF5553442D00', 20, 2, 1),
            (-7.5, 1711700027, 'LIQUIDATION', 'ETH_RP', NULL, 20, 2, 1);
         CREATE TABLE legacy (core_uid, basecurrency, coin TEXT, sellreason TEXT, spentbtc REAL);
         INSERT INTO legacy VALUES (-7, 1, 'ETH_RP', 'LIQUIDATION', 2);
         CREATE TABLE no_market (spentbtc REAL);
         INSERT INTO no_market VALUES (2);
         CREATE TABLE no_coin (spentbtc REAL, sellreason TEXT);
         INSERT INTO no_coin VALUES (2, 'LIQUIDATION'), (2, NULL);",
    )
    .unwrap();
    let all = columns(&[
        "core_uid",
        "closedate",
        "sellreason",
        "coin",
        "fname",
        "buyprice",
        "spentbtc",
        "basecurrency",
    ]);
    coin_m::reset();
    learn_coin_m_cores(
        &conn,
        &[crate::db::ReadSource {
            table: "orders_rep",
            cols: all.clone(),
            legacy: false,
        }],
    );
    assert_eq!(
        coin_m::cores(),
        moon_report_model::quote::coin_m_rules::CoinMCores::from([-7, 12])
    );
    assert!(settled_amount_expr("r", &all, "spentbtc").contains("r.core_uid IN (-7,12)"));
    assert_eq!(
        guard_sql(&DENOMINATION_RULES[0], "r", &all).as_deref(),
        Some(
            "(r.fname LIKE '%USD-%') AND NOT (r.fname LIKE '%USDT-%') AND (r.coin GLOB '*_RP' OR r.coin GLOB '*_[0-9][0-9][0-9][0-9]')"
        ),
    );
    check(&conn, "orders_rep", &all);
    check(
        &conn,
        "legacy",
        &columns(&["core_uid", "basecurrency", "coin", "sellreason", "spentbtc"]),
    );
    check(&conn, "no_market", &columns(&["spentbtc"]));
    check(&conn, "no_coin", &columns(&["spentbtc", "sellreason"]));
}
