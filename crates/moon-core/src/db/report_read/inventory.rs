//! inventory items for report reads.

use rusqlite::{OptionalExtension, params_from_iter};

use super::*;
use crate::db::read_fail::read_file;
use crate::db::strategy_trade_names::unarchived_strategy_names;

/// Convert one generic Report value to its stored text identity.
///
/// Args:
///     value: SQLite value returned by the dynamic Report projection.
///
/// Returns:
///     Cloned text, or `None` for every non-text storage class.
pub(in crate::db) fn report_value_text(value: &Value) -> Option<String> {
    match value {
        Value::Text(value) => Some(value.clone()),
        Value::Null | Value::Integer(_) | Value::Real(_) | Value::Blob(_) => None,
    }
}

/// Highest `core_uid` in one table, or `Ok(None)` when it is absent or holds no rows.
///
/// Shared by both stores keyed on `core_uid`, so the negative-value drop and the
/// absent-versus-failed distinction have one definition rather than one per caller.
pub(crate) fn max_core_uid_in(
    conn: &Connection,
    table: &str,
    ctx: &'static str,
) -> ReadResult<Option<u64>> {
    let present: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
            [table],
            |r| r.get(0),
        )
        .map_err(|e| read_file(conn, ctx, e))?;
    if present == 0 {
        return Ok(None);
    }
    let found: Option<i64> = conn
        .query_row(&format!("SELECT MAX(core_uid) FROM {table}"), [], |r| {
            r.get::<_, Option<i64>>(0)
        })
        .map_err(|e| read_file(conn, ctx, e))?;
    // A negative value cannot be a uid; dropping it beats wrapping into a huge `u64`.
    Ok(found.and_then(|v| u64::try_from(v).ok()))
}

/// Row count per `core_uid` in one table, or an empty map when the table does not exist.
///
/// One grouped pass over the `core_uid`-leading key: 16 ms on a 608k-row replica (29 cores),
/// 1-2 ms on the strategy and trace stores. Shared by every store the Storage tab counts.
pub(crate) fn count_by_core(
    conn: &Connection,
    table: &str,
    ctx: &'static str,
) -> ReadResult<HashMap<u64, u64>> {
    let present: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
            [table],
            |r| r.get(0),
        )
        .map_err(|e| read_file(conn, ctx, e))?;
    if present == 0 {
        return Ok(HashMap::new());
    }
    let mut stmt = conn
        .prepare(&format!(
            "SELECT core_uid, COUNT(*) FROM {table} GROUP BY core_uid"
        ))
        .map_err(|e| read_file(conn, ctx, e))?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
        .map_err(|e| read_file(conn, ctx, e))?;
    let mut out = HashMap::new();
    for row in rows {
        let (uid, n) = row.map_err(|e| read_file(conn, ctx, e))?;
        if let (Ok(uid), Ok(n)) = (u64::try_from(uid), u64::try_from(n)) {
            out.insert(uid, n);
        }
    }
    Ok(out)
}

/// Every core with report rows, newest first, with its newest name and its row count across both
/// schemas — the Storage tab's list of whose data the replica holds.
pub fn rows_by_core(conn: &Connection) -> ReadResult<Vec<(u64, String, u64)>> {
    const CTX: &str = "отчёты: rows_by_core";
    let mut counts: HashMap<u64, u64> = HashMap::new();
    for src in read_sources_res(conn)? {
        if !src.cols.contains("core_uid") {
            continue;
        }
        for (uid, n) in count_by_core(conn, src.table, CTX)? {
            *counts.entry(uid).or_default() += n;
        }
    }
    Ok(distinct_cores(conn)?
        .into_iter()
        .map(|(uid, name)| (uid, name, counts.get(&uid).copied().unwrap_or(0)))
        .collect())
}

/// Highest `core_uid` any report row has ever carried, across both schemas.
///
/// Feeds the durable uid high-water mark: rows here outlive the server that wrote them, so a
/// uid still present in this replica must never be handed to a new core. `Ok(None)` means the
/// read succeeded and found no rows — the caller must keep that distinct from a failure, since
/// only the former is safe to treat as "this store contributes nothing".
///
/// A source whose schema lacks `core_uid` is skipped rather than queried: `read_sources_res`
/// always reports the modern table, which does not exist until `rep::init` has run. Negative
/// values cannot be uids and are dropped instead of wrapping into a huge `u64`.
pub fn max_core_uid(conn: &Connection) -> ReadResult<Option<u64>> {
    const CTX: &str = "отчёты: max_core_uid";
    let mut max: Option<u64> = None;
    for src in read_sources_res(conn)? {
        if !src.cols.contains("core_uid") {
            continue;
        }
        // MAX over the leading PK column is an index seek, and one seek is all this needs —
        // `distinct_cores` below walks every core because it must NAME them all.
        max = max.max(max_core_uid_in(conn, src.table, CTX)?);
    }
    Ok(max)
}

/// Load cores for the filter selector.
///
/// Source, query, and row-conversion errors map to `Failed`; only a successful
/// query may return an empty list. The open connection means this function
/// cannot return `NotReady`.
pub fn distinct_cores(conn: &Connection) -> ReadResult<Vec<(u64, String)>> {
    const CTX: &str = "отчёты: distinct_cores";
    let mut out: Vec<(u64, String)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for src in read_sources_res(conn)? {
        let table = src.table;
        // Within each source, cores come out newest-first (sources are then concatenated, so
        // every replica core still precedes a legacy-only one). HOW that order is computed
        // depends on whether the source's recency key is index-ordered, and the two answers are
        // not interchangeable — each statement is the fast one for its table and the slow one
        // for the other.
        let sql = if src.legacy {
            // The legacy table's key (`updated_ms`) sits in no index, so asking per core for
            // its newest row would sort that core's rows, once per core: measured 317 ms
            // against 150 ms for this single grouped pass on a 300k-row legacy table. This
            // read-only, transitional table therefore keeps the statement it always had —
            // including its reliance on SQLite's bare-column rule to pick the name.
            format!(
                "SELECT core_uid, core_name FROM {table}
                 GROUP BY core_uid ORDER BY MAX(COALESCE(updated_ms, 0)) DESC"
            )
        } else {
            // The replica's key IS index-ordered (`newrecid` is the second column of the
            // primary key), so walk the distinct `core_uid` values by seeking past each one — a
            // LOOSE INDEX SCAN — instead of reading every row in the table to answer a question
            // about 19 values. Measured on a 458 MB replica (529 862 rows): 250 ms for the
            // grouped pass against under a millisecond here. Both panels now throttle the core
            // list to once a minute, so it is no longer paid per reload — but it is still paid
            // on every panel construction, and `report/state.rs` pays it synchronously on the
            // UI thread. It is what the app's own "медленный query 298ms" warning was reporting.
            //
            // The rows are IDENTICAL, order included (verified one by one against the old
            // statement on that replica): the name comes from the core's newest row, which is
            // the row SQLite's bare-column rule for a lone min/max aggregate was already
            // picking — implicitly, and only while that query keeps exactly one such aggregate.
            format!(
                "WITH RECURSIVE cores(uid) AS (
                     SELECT MIN(core_uid) FROM {table}
                     UNION ALL
                     SELECT (SELECT MIN(core_uid) FROM {table} WHERE core_uid > cores.uid)
                     FROM cores WHERE cores.uid IS NOT NULL
                 )
                 SELECT uid,
                        (SELECT core_name FROM {table}
                         WHERE core_uid = cores.uid ORDER BY newrecid DESC LIMIT 1),
                        (SELECT MAX(newrecid) FROM {table} WHERE core_uid = cores.uid)
                 FROM cores WHERE uid IS NOT NULL
                 ORDER BY 3 DESC"
            )
        };
        let mut stmt = conn.prepare(&sql).map_err(|e| read_fail(CTX, e))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((r.get::<_, i64>(0)? as u64, r.get::<_, String>(1)?))
            })
            .map_err(|e| read_fail(CTX, e))?;
        for row in rows {
            // core_uid keys the whole selector, so a conversion miss here is
            // never a skippable "dirty label".
            let (uid, name) = row.map_err(|e| read_fail(CTX, e))?;
            if seen.insert(uid) {
                out.push((uid, name));
            }
        }
    }
    Ok(out)
}

/// Raw close stamp of the replica's `n`-th newest closed row, counted from zero over every core.
///
/// The floor of a newest-first read: the rows at or above it are few, and once a read bounded by
/// it fills its limit, no older row could have entered the answer. Walks only the first `n`
/// entries of `idx_rep_closedate`, no table row.
///
/// Args:
///     conn: Open report reader or snapshot.
///     n: How many newer rows to pass over.
///
/// Returns:
///     The core-local stamp in seconds, or `None` when the replica holds no more than `n` closed
///     rows, does not have the column yet, or keeps something other than a number there.
///
/// Errors:
///     Returns `Failed` for source, SQL, or row conversion errors.
pub fn nth_newest_close(conn: &Connection, n: usize) -> ReadResult<Option<i64>> {
    const CTX: &str = "reports: newest closes";
    for src in read_sources_res(conn)? {
        if src.legacy || !src.cols.contains("closedate") {
            continue;
        }
        let found = conn
            .query_row(&nth_newest_close_sql(src.table), [n as i64], |row| {
                row.get::<_, Value>(0)
            })
            .optional()
            .map_err(|e| read_fail(CTX, e))?;
        return Ok(match found {
            Some(Value::Integer(secs)) => Some(secs),
            // Rounded down, so the stamp's own row stays above the floor.
            Some(Value::Real(secs)) => Some(secs.floor() as i64),
            _ => None,
        });
    }
    Ok(None)
}

/// The statement of [`nth_newest_close`]; apart, so its plan is pinned as it runs.
pub(super) fn nth_newest_close_sql(table: &str) -> String {
    format!(
        "SELECT closedate FROM {table} WHERE closedate > 0 ORDER BY closedate DESC LIMIT 1 OFFSET ?1"
    )
}

/// Load exact strategy identities present in report sources within the active Report scope.
///
/// Identity uses the same liquidation attribution and NULL-to-Manual semantics as
/// the exact filter, so every offered option can return the rows it represents.
/// Legacy sources that cannot identify strategies are skipped. Names come from the
/// attached strategy database, then from the strategy's own trades when the archive never held it
/// ([`unarchived_strategy_names`]), and otherwise use the signed numeric id. Both
/// strategy predicates are deliberately removed so an active checkbox or name mask does not hide
/// alternative strategies that match every other Report filter.
///
/// Day-sized periods discover identities directly from scoped rows. Longer or unbounded reads
/// walk the covering identity index and stop at each identity's first match. Only Manual rows
/// need per-row liquidation attribution.
///
/// Args:
///     conn: Open report reader or snapshot with optional strategy attachment.
///     filter: Active Report filter; every non-strategy predicate scopes discovery.
///
/// Returns:
///     Sorted exact strategy choices present in report sources.
///
/// Errors:
///     Returns `Failed` for source, strategy metadata, SQL, or row conversion errors.
pub fn distinct_strategies(
    conn: &Connection,
    filter: &ReportFilter,
) -> ReadResult<Vec<ReportStrategy>> {
    const CTX: &str = "reports: distinct_strategies";
    let mut scope = filter.clone();
    scope.strategies = None;
    scope.strategy_name_mask.clear();
    // The checklist offers every strategy that traded, enabled or not, exactly as it ignores the
    // name mask: "enabled only" narrows the rows beside it, never the choices.
    scope.enabled_strategies_only = false;
    let has_strategy_names = crate::db::analytics::strategies_attached(conn);
    let mut names = std::collections::HashMap::new();
    if has_strategy_names {
        let mut stmt = conn
            .prepare("SELECT core_uid, strategy_id, name FROM strat.strategies")
            .map_err(|e| read_fail_on(conn, CTX, e))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)? as u64,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| read_fail_on(conn, CTX, e))?;
        for row in rows {
            let (core_uid, strategy_id, name) = row.map_err(|e| read_fail_on(conn, CTX, e))?;
            names.insert((core_uid, strategy_id), name);
        }
    }

    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for src in read_sources_res(conn)? {
        if !src.cols.contains("core_uid") || !src.cols.contains("strategyid") {
            continue;
        }
        let strategy_id =
            crate::db::analytics::effective_sid_expr("r", &src.cols, has_strategy_names);
        let (where_sql, params) = build_where(
            &scope,
            &src.cols,
            &StrategyMeta::without_mask(has_strategy_names),
        );
        // Discovering all historical identities doubled a one-day read on 100000 deals,
        // even though EXISTS sought both date bounds. Direct discovery wins for day-sized
        // windows; longer periods retain the covering scan and first-match probes.
        let two_arms = strategy_id != "r.\"strategyid\"";
        let short_period = scope
            .date_from
            .zip(scope.date_to)
            .is_some_and(|(from, to)| to.saturating_sub(from) < 86_400);
        let sql = if short_period && two_arms {
            // UNION deduplicates both arms; per-arm DISTINCT would build redundant sets.
            format!(
                "SELECT r.core_uid, COALESCE(r.\"strategyid\",0)
                 FROM {table} r{where_sql} AND COALESCE(r.\"strategyid\",0) <> 0
                 UNION
                 SELECT r.core_uid, COALESCE({strategy_id},0)
                 FROM {table} r{where_sql} AND COALESCE(r.\"strategyid\",0) = 0",
                table = src.table,
            )
        } else if short_period {
            format!(
                "SELECT DISTINCT r.core_uid, COALESCE({strategy_id},0) FROM {} r{where_sql}",
                src.table,
            )
        } else {
            let identities = format!(
                "WITH identities AS MATERIALIZED (
                     SELECT DISTINCT core_uid, strategyid FROM {}
                 )",
                src.table
            );
            let exists = format!(
                "EXISTS (SELECT 1 FROM {} r{where_sql}
                         AND r.core_uid IS c.core_uid AND r.strategyid IS c.strategyid)",
                src.table
            );
            if two_arms {
                format!(
                    "{identities}
                 SELECT c.core_uid, c.strategyid FROM identities c
                 WHERE COALESCE(c.strategyid,0) <> 0 AND {exists}
                 UNION
                 SELECT r.core_uid, COALESCE({strategy_id},0)
                 FROM identities c CROSS JOIN {table} r{where_sql}
                 AND COALESCE(c.strategyid,0) = 0
                 AND r.core_uid IS c.core_uid AND r.strategyid IS c.strategyid",
                    table = src.table,
                )
            } else {
                format!(
                    "{identities}
                 SELECT c.core_uid, COALESCE(c.strategyid,0)
                 FROM identities c WHERE {exists}"
                )
            }
        };
        let mut second: &[_] = &[];
        if two_arms {
            second = &params;
        }
        let mut stmt = conn.prepare(&sql).map_err(|e| read_fail_on(conn, CTX, e))?;
        let rows = stmt
            .query_map(params_from_iter(params.iter().chain(second)), |row| {
                Ok((row.get::<_, i64>(0)? as u64, row.get::<_, i64>(1)?))
            })
            .map_err(|e| read_fail_on(conn, CTX, e))?;
        for row in rows {
            let (core_uid, strategy_id) = row.map_err(|e| read_fail_on(conn, CTX, e))?;
            if seen.insert((core_uid, strategy_id)) {
                out.push(ReportStrategy {
                    key: ReportStrategyKey {
                        core_uid,
                        strategy_id,
                    },
                    name: names
                        .get(&(core_uid, strategy_id))
                        .cloned()
                        .unwrap_or_else(|| strategy_id.to_string()),
                });
            }
        }
    }
    let archived = |key: &ReportStrategyKey| names.contains_key(&(key.core_uid, key.strategy_id));
    if has_strategy_names
        && out
            .iter()
            .any(|strategy| strategy.key.strategy_id != 0 && !archived(&strategy.key))
    {
        let recovered = unarchived_strategy_names(conn).map_err(|e| read_fail_on(conn, CTX, e))?;
        for strategy in &mut out {
            let key = (strategy.key.core_uid as i64, strategy.key.strategy_id);
            if let Some(name) = recovered.get(&key) {
                strategy.name.clone_from(name);
            }
        }
    }
    out.sort_by_cached_key(|strategy| {
        (
            strategy.name.to_lowercase(),
            strategy.key.core_uid,
            strategy.key.strategy_id,
        )
    });
    Ok(out)
}
