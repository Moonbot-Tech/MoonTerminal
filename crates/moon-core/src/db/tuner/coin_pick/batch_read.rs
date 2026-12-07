//! Read the report rows and saved lists used by the batch coin fitter.

use super::{
    BatchProgress, CoinPick, CoinTrade, KeyedTrade, ManualLists, PickSettings, coin_picks_from_rows,
};
use crate::db::analytics::Query;
use crate::db::read_fail::read_fail_on;
use crate::db::{FailCode, FailKind, ReadFail, ReadResult};
use rusqlite::types::Value;
use std::collections::{HashMap, HashSet};

/// Read the period's trades and every strategy's saved lists in ONE snapshot, then fit.
///
/// Run on a background executor: this scans the whole query period once for all strategies.
///
/// Args:
///     q: The strategy list's scope and period (no strategy restriction, or the list's own).
///     settings: The pick settings shared by the whole batch.
///     progress: Progress and cancellation shared with the caller.
///
/// Returns:
///     One pick per strategy key with trades (`Ok(None)` when cancelled), or the read failure.
pub fn suggest_coins_by_strategy(
    q: &Query,
    settings: PickSettings,
    progress: &BatchProgress,
) -> ReadResult<Option<HashMap<String, CoinPick>>> {
    let (rows, lists) = super::super::read_tuner_rows(q, read_keyed)?;
    Ok(coin_picks_from_rows(rows, &lists, settings, progress))
}

/// Every trade of the period tagged with its strategy-list row key, plus each strategy's saved
/// lists, from one pinned connection.
///
/// Args:
///     conn: Report snapshot, the strategy database attached as `strat` when present.
///     q: Scope and period; `src` binds `?1`/`?2` to its bounds.
///     src: The tuner source expression, aliased `o`.
///
/// Returns:
///     The keyed trades and the lists, or the read failure (a failed list read included: a
///     verdict against an invented empty baseline would pass for a real one).
pub(super) fn read_keyed(
    conn: &rusqlite::Connection,
    q: &Query,
    src: &str,
) -> ReadResult<(Vec<KeyedTrade>, HashMap<String, ManualLists>)> {
    let ctx = "tuner: suggest_coins_by_strategy";
    // The key expression is the strategy list's own (`analytics::groups`), so every pick lands
    // on the row the user is looking at.
    let sql = format!(
        "SELECT CAST(o.strategyid AS TEXT) || '@' || CAST(o.core_uid AS TEXT),
                o.strategyid, o.core_uid,
                o.coin, COALESCE(o.closedate,0), COALESCE(o.pnl,0)
         FROM {src}"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| read_fail_on(conn, ctx, e))?;
    let integer = |v: Value| match v {
        Value::Integer(i) => Some(i),
        _ => None,
    };
    let mapped = stmt
        .query_map(rusqlite::params![q.from, q.to], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                // Only a numeric identity has saved lists; a textual strategy id still gets
                // its pick, against no lists, exactly like its row in the strategy table.
                integer(r.get(1)?).zip(integer(r.get(2)?)),
                CoinTrade {
                    // Raw report name: `coin_pick_from_rows` owns the normalization.
                    token: r.get(3)?,
                    close: r.get(4)?,
                    profit: r.get(5)?,
                },
            ))
        })
        .map_err(|e| read_fail_on(conn, ctx, e))?;
    let mut rows = Vec::new();
    let mut pairs: HashMap<String, (i64, i64)> = HashMap::new();
    for row in mapped {
        let (key, pair, trade) = row.map_err(|e| read_fail_on(conn, ctx, e))?;
        // A trade without a strategy identity has no row in the list to answer for.
        let Some(key) = key else { continue };
        if let Some(pair) = pair {
            pairs.entry(key.clone()).or_insert(pair);
        }
        rows.push(KeyedTrade { key, trade });
    }
    drop(stmt);
    Ok((rows, saved_lists(conn, &pairs)?))
}

/// Saved lists of the given strategies, keyed as the caller keys them, from the strategy database
/// attached to `conn`.
///
/// The same read the batch pick makes, for a caller that gathered its trades through another pass
/// and must fit them against exactly the lists the tuner would.
///
/// Args:
///     conn: Report reader with the strategy database attached as `strat` when present.
///     pairs: Caller key to stored `(core_uid, strategy_id)`.
///
/// Errors:
///     A strategy database that is attached but unreadable.
pub fn saved_lists_for(
    conn: &rusqlite::Connection,
    pairs: &HashMap<String, (i64, i64)>,
) -> ReadResult<HashMap<String, ManualLists>> {
    saved_lists(conn, pairs)
}

/// Every strategy's saved lists from the attached strategy database, in the read's snapshot.
///
/// An absent strategy database means no strategy has lists, as in the strategy table. A
/// present one that fails to answer is a read failure, not an empty baseline.
fn saved_lists(
    conn: &rusqlite::Connection,
    pairs: &HashMap<String, (i64, i64)>,
) -> ReadResult<HashMap<String, ManualLists>> {
    if pairs.is_empty() || !crate::db::analytics::strategies_attached(conn) {
        return Ok(HashMap::new());
    }
    let wanted: HashSet<(i64, i64)> = pairs.values().copied().collect();
    let Some(by_pair) = crate::db::analytics::read_metadata(conn, &wanted)?.groups else {
        return Err(ReadFail::failed(
            FailKind::Other,
            "strategy versions unreadable",
            "strategies.sqlite",
            "tuner: suggest_coins_by_strategy lists",
            FailCode::None,
        ));
    };
    Ok(pairs
        .iter()
        .filter_map(|(key, pair)| {
            let (black, white) = by_pair.get(pair)?.coin_lists();
            Some((key.clone(), ManualLists { black, white }))
        })
        .collect())
}

#[cfg(test)]
mod tests;
