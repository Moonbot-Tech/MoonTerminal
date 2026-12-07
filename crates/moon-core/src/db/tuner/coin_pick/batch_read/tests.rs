//! Regressions for the batch report and metadata reader.

use super::super::coin_pick_from_rows;
use super::*;
use moon_tape_model::coin_pick::bench_api::{settings, shape, strategy_trades};

/// The scan source every in-memory test reads through, like the tuner's own.
const SRC: &str = "(SELECT * FROM trades WHERE closedate >= ?1 AND closedate < ?2) o";

/// A report of two strategies on one core plus one row with a textual strategy id, and a
/// strategy database giving strategy 2 a saved blacklist of `XBETA`.
fn seeded(versions: bool) -> rusqlite::Connection {
    let conn = rusqlite::Connection::open_in_memory().expect("in-memory report");
    conn.execute_batch(
        "CREATE TABLE trades(strategyid, core_uid INTEGER, coin TEXT, closedate INTEGER,
                             pnl REAL);
         ATTACH DATABASE ':memory:' AS strat;
         CREATE TABLE strat.strategies(core_uid INTEGER, strategy_id INTEGER, name TEXT,
                                       deleted INTEGER, checked INTEGER);
         INSERT INTO strat.strategies VALUES (7, 1, 'UNIT_01', 0, 1), (7, 2, 'UNIT_02', 0, 1);",
    )
    .expect("schema");
    if versions {
        conn.execute_batch(
            "CREATE TABLE strat.strategy_versions(core_uid INTEGER, strategy_id INTEGER,
                                                  raw_json TEXT, valid_to INTEGER);
             INSERT INTO strat.strategy_versions VALUES
                 (7, 1, '{}', NULL),
                 (7, 2, '{\"CoinsBlackList\":\"XBETA\"}', NULL);",
        )
        .expect("versions");
    }
    let mut insert = conn
        .prepare("INSERT INTO trades VALUES (?1, 7, ?2, ?3, ?4)")
        .expect("insert");
    let a = strategy_trades(-10.0, 0);
    let b = strategy_trades(100.0, 1_000);
    for (id, trades) in [(1_i64, &a), (2, &b)] {
        for t in trades {
            insert
                .execute(rusqlite::params![id, t.token, t.close, t.profit])
                .expect("trade");
        }
    }
    insert
        .execute(rusqlite::params!["CORE_A", "XALPHA", 5, -1.0])
        .expect("textual id trade");
    drop(insert);
    conn
}

/// The period every in-memory test reads.
fn whole_period() -> Query {
    Query {
        from: 0,
        to: i64::MAX,
        ..Default::default()
    }
}

/// Through the real SQL and metadata path: each strategy's batch pick equals the pick of its
/// own trades read alone with its own saved lists, and a textual strategy id gets a pick
/// without failing the whole batch.
#[test]
fn the_database_batch_equals_a_single_strategy_read() {
    let conn = seeded(true);
    let q = whole_period();
    let (rows, lists) = read_keyed(&conn, &q, SRC).expect("batch read");
    assert_eq!(
        lists["2@7"].black,
        HashSet::from(["XBETA".to_string()]),
        "strategy 2's saved blacklist is its baseline"
    );
    let picks = coin_picks_from_rows(rows, &lists, settings(), &BatchProgress::default())
        .expect("not cancelled");
    assert!(picks.contains_key("CORE_A@7"), "a textual id keeps its row");
    for (id, key) in [(1, "1@7"), (2, "2@7")] {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT o.coin, o.closedate, o.pnl FROM {SRC} WHERE o.strategyid = ?3"
            ))
            .expect("single read");
        let single: Vec<CoinTrade> = stmt
            .query_map(rusqlite::params![q.from, q.to, id], |r| {
                Ok(CoinTrade {
                    token: r.get(0)?,
                    close: r.get(1)?,
                    profit: r.get(2)?,
                })
            })
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("rows");
        let alone = coin_pick_from_rows(&single, &settings().params_for(lists.get(key)));
        assert_eq!(shape(&picks[key]), shape(&alone), "{key}");
    }
}

/// A strategy database that answers heads but not versions must fail the batch, not fit every
/// strategy against an empty baseline that would pass for its real lists.
#[test]
fn an_unreadable_list_baseline_fails_the_batch() {
    let conn = seeded(false);
    assert!(read_keyed(&conn, &whole_period(), SRC).is_err());
}
