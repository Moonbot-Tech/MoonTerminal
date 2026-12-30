//! Names of strategies the archive never held, read from their own trades.
//!
//! A core sends only the strategies it has now. One deleted before this terminal first connected
//! therefore has trades in the replica and no head in `strategies.sqlite`, and a trade row stores
//! only its numeric id. The name is still there: the core writes it into every trade's
//! `channelname`. The same goes for a strategy whose history the user purged but whose trades stay.
//!
//! Resolved at read time and never stored. A recorded head would show these strategies in the
//! Strategies window's Deleted folder with no version to restore, and would make a core look like
//! one that has delivered its strategies (`EnabledStrategies::known_cores`).

use std::collections::HashMap;

use moon_report_model::report::row::name_in_channel;
use rusqlite::{Connection, OptionalExtension};

use super::rep::TABLE;

/// Replica columns the read names. They come with the core's schema, so a fresh file lacks them.
const NEEDED: [&str; 4] = ["core_uid", "strategyid", "channelname", "closedate"];

/// Every strategy that has trades and no archived head, with the name its newest trade carries.
///
/// The ONE answer behind the Report's strategy picker, the Analytics groups and top trades, and
/// both name masks. An archived head always wins over the trades' text: such a pair is not listed
/// here at all, whatever its head says. Neither is a pair none of whose trades names it.
///
/// Reads the whole replica on purpose, not one period: a strategy keeps one name on every period.
/// It costs seeks, not a scan (`idx_rep_strategy_close`). Only the typed replica is read, since
/// the legacy table has never stored the channel text.
///
/// Args:
///     conn: Report reader or snapshot with the strategies database attached as `strat`.
///
/// Returns:
///     Names keyed by stored core uid and strategy id; empty until the core's schema arrives.
///
/// Errors:
///     Returns the SQLite error of the column probe or of the read.
pub(in crate::db) fn unarchived_strategy_names(
    conn: &Connection,
) -> rusqlite::Result<HashMap<(i64, i64), String>> {
    let mut probe =
        conn.prepare("SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2 COLLATE NOCASE")?;
    for column in NEEDED {
        let found: Option<i64> = probe
            .query_row([TABLE, column], |row| row.get(0))
            .optional()?;
        if found.is_none() {
            return Ok(HashMap::new());
        }
    }
    let mut statement = conn.prepare(&unarchived_names_sql())?;
    let mut rows = statement.query([])?;
    let mut names = HashMap::new();
    while let Some(row) = rows.next()? {
        let Some(channel) = row.get::<_, Option<String>>(2)? else {
            continue;
        };
        if let Some(name) = name_in_channel(&channel) {
            names.insert((row.get(0)?, row.get(1)?), name.to_owned());
        }
    }
    Ok(names)
}

/// The statement of [`unarchived_strategy_names`]; apart, so its plan is pinned as it runs.
///
/// Two loose index scans, as in `report_read::distinct_cores`: `SELECT DISTINCT` over the same
/// index reads every entry and takes three times as long. The channel text must hold a `<`,
/// because a strategy's newest row can be a `LIQUIDATION`, which names nobody.
fn unarchived_names_sql() -> String {
    format!(
        "WITH RECURSIVE cores(uid) AS (
             SELECT MIN(core_uid) FROM {TABLE}
             UNION ALL
             SELECT (SELECT MIN(core_uid) FROM {TABLE} WHERE core_uid > cores.uid)
             FROM cores WHERE cores.uid IS NOT NULL
         ), ids(uid, sid) AS (
             SELECT uid, (SELECT MIN(strategyid) FROM {TABLE} WHERE core_uid = cores.uid)
             FROM cores WHERE uid IS NOT NULL
             UNION ALL
             SELECT uid, (SELECT MIN(strategyid) FROM {TABLE}
                          WHERE core_uid = ids.uid AND strategyid > ids.sid)
             FROM ids WHERE sid IS NOT NULL
         )
         SELECT uid, sid, (SELECT CAST(r.channelname AS TEXT) FROM {TABLE} r
                           WHERE r.core_uid = ids.uid AND r.strategyid = ids.sid
                             AND instr(r.channelname, '<') > 0
                           ORDER BY r.closedate DESC LIMIT 1)
         FROM ids
         WHERE typeof(uid) = 'integer' AND typeof(sid) = 'integer' AND sid <> 0
           AND NOT EXISTS (SELECT 1 FROM strat.strategies st
                           WHERE st.core_uid = ids.uid AND st.strategy_id = ids.sid)"
    )
}

#[cfg(test)]
mod tests;
