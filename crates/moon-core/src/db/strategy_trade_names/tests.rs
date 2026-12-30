use super::{unarchived_names_sql, unarchived_strategy_names};
use rusqlite::Connection;

/// A replica with the columns the read needs, its production index, and an attached archive.
fn fixture() -> Connection {
    let conn = Connection::open_in_memory().expect("in-memory replica");
    conn.execute_batch(
        "CREATE TABLE orders_rep (core_uid INTEGER, newrecid INTEGER, strategyid INTEGER,
             closedate INTEGER, channelname TEXT, PRIMARY KEY (core_uid, newrecid));
         CREATE INDEX idx_rep_strategy_close ON orders_rep(core_uid, strategyid, closedate);
         ATTACH ':memory:' AS strat;
         CREATE TABLE strat.strategies (core_uid INTEGER NOT NULL, strategy_id INTEGER NOT NULL,
             name TEXT, deleted INTEGER, checked INTEGER, PRIMARY KEY (core_uid, strategy_id));",
    )
    .expect("schema");
    conn
}

/// `unarchived_strategy_names` must list exactly the strategies the archive has no head for, under
/// the name of the newest trade that carries one.
///
/// Breakages: dropping `NOT EXISTS` lets the text override a head (`ARCHIVED`, renamed since);
/// ordering by the oldest trade shows the name before a rename; dropping the `instr` test loses a
/// strategy whose newest row is a liquidation; a walk that stops at the first strategy or core
/// loses the rest. Consequence: a wrong name, or a 19-digit id again.
#[test]
fn a_strategy_without_a_head_takes_its_newest_trades_name() {
    let conn = fixture();
    conn.execute_batch(
        "INSERT INTO orders_rep VALUES
             (1, 1, -5, 100, 'MoonShot: (strategy <BEFORE>)'),
             (1, 2, -5, 200, 'MoonShot: (strategy <AFTER>)'),
             (1, 3, 7, 100, '(strategy <LIQUIDATED>)'),
             (1, 4, 7, 300, 'LIQUIDATION'),
             (1, 5, 8, 100, '(strategy <TEXT>)'),
             (1, 6, 9, 100, ''),
             (1, 7, 9, 200, NULL),
             (1, 8, 0, 100, '(strategy <MANUAL>)'),
             (1, 9, NULL, 100, '(strategy <NOBODY>)'),
             (1, 10, 'odd-id', 100, '(strategy <ODD>)'),
             (2, 1, 8, 100, 'JoinKey: 4  <OTHER CORE>');
         INSERT INTO strat.strategies VALUES (1, 8, 'ARCHIVED', 1, 0);",
    )
    .expect("trades");

    let mut names = unarchived_strategy_names(&conn)
        .expect("names")
        .into_iter()
        .collect::<Vec<_>>();
    names.sort();

    let expected = [
        ((1, -5), "AFTER"),
        ((1, 7), "LIQUIDATED"),
        ((2, 8), "OTHER CORE"),
    ]
    .map(|(pair, name)| (pair, name.to_string()));
    assert_eq!(names, expected);
}

/// Before the core's schema arrives the replica lacks these columns, and that is no failure.
///
/// Breakage: preparing the statement without the probe fails the whole Report or Analytics read of
/// a terminal connecting for the first time.
#[test]
fn a_replica_without_the_channel_column_names_nobody() {
    let conn = fixture();
    conn.execute_batch(
        "INSERT INTO orders_rep VALUES (1, 1, 5, 100, '(strategy <NAME>)');
         ALTER TABLE orders_rep DROP COLUMN channelname;",
    )
    .expect("replica before the schema");
    assert!(unarchived_strategy_names(&conn).expect("names").is_empty());
}

/// The read must seek, never scan the replica: it runs inside every Report and Analytics refresh.
///
/// Breakage: a `SELECT DISTINCT`, or an ordering the index does not serve, walks every trade.
#[test]
fn the_names_are_read_by_index_seeks() {
    let conn = fixture();
    let plan = conn
        .prepare(&format!("EXPLAIN QUERY PLAN {}", unarchived_names_sql()))
        .expect("plan")
        .query_map([], |row| row.get::<_, String>(3))
        .expect("plan rows")
        .map(|line| line.expect("plan line"))
        .collect::<Vec<_>>();
    let replica = plan
        .iter()
        .filter(|line| line.contains("orders_rep") || line.contains(" r "))
        .collect::<Vec<_>>();
    assert_eq!(replica.len(), 5, "{plan:#?}");
    assert!(
        replica.iter().all(|line| line.starts_with("SEARCH")),
        "{plan:#?}"
    );
    assert!(
        !plan.iter().any(|line| line.contains("TEMP B-TREE")),
        "{plan:#?}"
    );
}
