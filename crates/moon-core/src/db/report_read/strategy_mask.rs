//! strategy mask items for report reads.

use super::*;
use crate::db::strategy_trade_names::unarchived_strategy_names;

/// Return whether one filter needs the attached strategy-name metadata.
///
/// Exact keys need it only when attribution may change a physical strategy id. A non-empty name
/// mask always needs it because the report source stores ids rather than strategy names, and
/// "enabled only" needs it both for the checkbox state and so that an attributed liquidation is
/// judged by the strategy the checklist shows it under.
///
/// Args:
///     filter: Complete Report filter.
///
/// Returns:
///     Whether rows and totals should enable the shared strategy metadata path.
fn strategy_metadata_required(filter: &ReportFilter) -> bool {
    filter
        .strategies
        .as_ref()
        .is_some_and(|strategies| !strategies.is_empty())
        || strategy_name_query(filter).is_some()
        || filter.enabled_strategies_only
}

/// Parse the Report's strategy-name mask — the ONE emptiness decision for it.
///
/// Args:
///     filter: Complete Report filter.
///
/// Returns:
///     The parsed query, or `None` when it selects everything and no predicate is needed.
fn strategy_name_query(filter: &ReportFilter) -> Option<StrategyQuery> {
    let query = StrategyQuery::parse(&filter.strategy_name_mask);
    (!query.is_empty()).then_some(query)
}

/// Strategy metadata of one rows/totals read, resolved on the connection the read runs on.
///
/// Names are readable only when the filter needs them; the name mask is resolved here once, so
/// a valuation retry reuses the same pairs.
///
/// Args:
///     conn: Open report reader or snapshot.
///     f: Complete Report filter.
///
/// Errors:
///     Returns the SQLite error of the strategy-name lookup, or of the "enabled only" head scan.
///     A strategies database that is absent or fails the attach probe
///     (`analytics::strategies_attached`) is not an error: "enabled only" then keeps every row.
///     One that attaches and then fails mid-scan IS an error, and the whole Report read fails —
///     as it does for the name mask beside it, because an error is better than a report that
///     silently stopped filtering.
pub(super) fn report_strategy_meta(
    conn: &Connection,
    f: &ReportFilter,
) -> rusqlite::Result<StrategyMeta> {
    let names = strategy_metadata_required(f) && crate::db::analytics::strategies_attached(conn);
    Ok(StrategyMeta {
        names,
        name_mask: resolve_strategy_name_mask(conn, f, names)?,
        enabled: if f.enabled_strategies_only && names {
            Some(crate::db::analytics::enabled_strategies(conn)?)
        } else {
            None
        },
    })
}

/// Append the exact multi-strategy predicate without consuming SQLite bind-variable capacity.
///
/// Strategy and core ids are typed integers, so grouping their numeric literals by core is safe and
/// keeps a very large checkbox selection below SQLite's parameter limit. An explicit empty set or
/// a source without strategy identity remains a no-match constraint.
///
/// Args:
///     sql: Mutable WHERE clause receiving the strategy predicate.
///     filter: Complete Report filter containing the optional exact-key collection.
///     columns: Columns available on the current report source.
///     has_strategy_names: Whether liquidation attribution metadata is readable.
///
/// Returns:
///     Nothing; `sql` is unchanged only when the strategy filter is implicit All.
pub(super) fn append_strategy_filter(
    sql: &mut String,
    filter: &ReportFilter,
    columns: &std::collections::HashSet<String>,
    has_strategy_names: bool,
) {
    let Some(strategies) = &filter.strategies else {
        return;
    };
    if strategies.is_empty() || !columns.contains("core_uid") || !columns.contains("strategyid") {
        sql.push_str(" AND 1=0");
        return;
    }

    let mut by_core: BTreeMap<i64, BTreeSet<i64>> = BTreeMap::new();
    for strategy in strategies {
        by_core
            .entry(strategy.core_uid as i64)
            .or_default()
            .insert(strategy.strategy_id);
    }
    let sid = crate::db::analytics::effective_sid_expr("r", columns, has_strategy_names);
    let groups = core_sid_groups_sql(&sid, &by_core);
    sql.push_str(&format!(" AND ({groups})"));
}

/// Render `(core, strategy ids)` groups as literal SQL, one per core, joined by `OR`.
///
/// Both keys are integers, so inlining them as literals is safe and spends no bind variable; the
/// expression depth grows with the number of cores, not strategies.
///
/// Args:
///     sid: SQL expression of the row's effective strategy id.
///     by_core: Strategy ids grouped by the stored (`i64`) core uid.
///
/// Returns:
///     The groups joined by ` OR `, without outer parentheses.
fn core_sid_groups_sql(sid: &str, by_core: &BTreeMap<i64, BTreeSet<i64>>) -> String {
    by_core
        .iter()
        .map(|(core_uid, strategy_ids)| {
            let ids = strategy_ids
                .iter()
                .map(|strategy_id| strategy_id.to_string())
                .collect::<Vec<_>>()
                .join(",");
            format!("(r.core_uid = {core_uid} AND COALESCE({sid}, 0) IN ({ids}))")
        })
        .collect::<Vec<_>>()
        .join(" OR ")
}

/// Render per-core id lists as CASE: 60 ms versus 1706 ms for per-row OR groups at 200k rows /
/// 100 cores.
///
/// Args:
///     sid: SQL expression of the row's effective strategy id.
///     by_core: Strategy ids grouped by the stored (`i64`) core uid; a core with an empty set
///         matches none of its rows.
///     unlisted: Result for a core absent from `by_core`, and for a NULL core.
///
/// Returns:
///     A CASE expression selecting one core's IN list, or `unlisted` for an unlisted or NULL core.
fn core_sid_case_sql(sid: &str, by_core: &BTreeMap<i64, BTreeSet<i64>>, unlisted: bool) -> String {
    let mut sql = String::from("CASE r.core_uid");
    for (core_uid, strategy_ids) in by_core {
        if strategy_ids.is_empty() {
            sql.push_str(&format!(" WHEN {core_uid} THEN 0"));
            continue;
        }
        let ids = strategy_ids
            .iter()
            .map(|strategy_id| strategy_id.to_string())
            .collect::<Vec<_>>()
            .join(",");
        sql.push_str(&format!(
            " WHEN {core_uid} THEN COALESCE({sid}, 0) IN ({ids})"
        ));
    }
    sql.push_str(if unlisted {
        " ELSE 1 END"
    } else {
        " ELSE 0 END"
    });
    sql
}

/// The `(core, strategy)` pairs a strategy-name mask selects, resolved once per read.
#[derive(Clone, Debug)]
struct NameMaskSet {
    /// Whether the mask has a positive term: keep these pairs, rather than drop them.
    positive: bool,
    /// Strategy ids keyed by the stored (`i64`) core uid.
    pairs: BTreeMap<i64, BTreeSet<i64>>,
}

/// Strategy metadata one Report read shares across its statements and its valuation retry.
#[derive(Clone, Debug)]
pub(super) struct StrategyMeta {
    /// Whether liquidation attribution metadata is readable.
    pub(super) names: bool,
    /// The resolved name mask, `None` when the filter has none or it cannot be resolved.
    name_mask: Option<NameMaskSet>,
    /// The strategies replica's enabled heads, `None` when "enabled only" is off or the strategies
    /// database is absent or fails the attach probe — then the filter cannot judge any row and
    /// keeps them all. A database that attaches but fails during the head scan never reaches this
    /// field: [`report_strategy_meta`] returns the error and the read fails.
    enabled: Option<crate::db::analytics::EnabledStrategies>,
}

impl StrategyMeta {
    /// Metadata for a read whose filter carries no strategy-name mask.
    ///
    /// Args:
    ///     names: Whether liquidation attribution metadata is readable.
    pub(super) fn without_mask(names: bool) -> Self {
        Self {
            names,
            name_mask: None,
            enabled: None,
        }
    }
}

/// Resolve the strategy-name mask to the `(core, strategy)` pairs it selects.
///
/// Positive: the pairs with at least one named row the query matches, as the old per-row
/// `EXISTS (.. match = 1)`. Exclusion-only: the pairs with at least one named row the query
/// rejects, as the old `NOT EXISTS (.. name IS NOT NULL AND match = 0)`. Like that subquery, deleted
/// strategies stay in, and one the archive never held is judged by the name its trades carry
/// ([`unarchived_strategy_names`]). Rows whose core uid is not an integer, whose strategy id is not integral,
/// or whose name is not valid text are skipped.
///
/// Args:
///     conn: Open report reader or snapshot, with `strat` attached when `has_strategy_names`.
///     f: Complete Report filter.
///     has_strategy_names: Whether the attached strategy metadata is readable.
///
/// Returns:
///     `None` when the filter has no mask or the metadata is unreadable; the caller fails closed.
///
/// Errors:
///     Returns the SQLite error of the lookup.
fn resolve_strategy_name_mask(
    conn: &Connection,
    f: &ReportFilter,
    has_strategy_names: bool,
) -> rusqlite::Result<Option<NameMaskSet>> {
    let Some(query) = strategy_name_query(f) else {
        return Ok(None);
    };
    if !has_strategy_names {
        return Ok(None);
    }
    let positive = query.has_positive();
    let mut pairs: BTreeMap<i64, BTreeSet<i64>> = BTreeMap::new();
    let mut stmt = conn.prepare(
        "SELECT core_uid, strategy_id, name FROM strat.strategies WHERE name IS NOT NULL",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        // The old SQL join compared numerically, so an integral REAL id matched too.
        let Some(core_uid) = integral_id(row.get_ref(0)?) else {
            continue;
        };
        let Some(strategy_id) = integral_id(row.get_ref(1)?) else {
            continue;
        };
        let ValueRef::Text(bytes) = row.get_ref(2)? else {
            continue;
        };
        let Ok(name) = std::str::from_utf8(bytes) else {
            continue;
        };
        if query.matches(name) == positive {
            pairs.entry(core_uid).or_default().insert(strategy_id);
        }
    }
    for ((core_uid, strategy_id), name) in unarchived_strategy_names(conn)? {
        if query.matches(&name) == positive {
            pairs.entry(core_uid).or_default().insert(strategy_id);
        }
    }
    Ok(Some(NameMaskSet { positive, pairs }))
}

/// An id stored as INTEGER, or as an integral in-range REAL; anything else is no id.
fn integral_id(v: ValueRef<'_>) -> Option<i64> {
    match v {
        ValueRef::Integer(i) => Some(i),
        ValueRef::Real(r) if r.fract() == 0.0 && r >= i64::MIN as f64 && r < i64::MAX as f64 => {
            Some(r as i64)
        }
        _ => None,
    }
}

/// Append the strategy-name predicate in the shared `moon_core::strategy_query` syntax.
///
/// The mask is resolved ONCE per read ([`resolve_strategy_name_mask`]) to the `(core, strategy)`
/// pairs it selects, and rows are filtered by those pairs as integer literals, joined by the same
/// effective strategy id as the exact selector so liquidation attribution and physical strategy
/// ids agree. That selects exactly what the per-row subquery it replaces did: a pair is listed
/// exactly when that subquery would have found a matching (positive) or rejecting (exclusion)
/// named row. Positive `OR` depth is bounded by the number of cores, as in [`append_strategy_filter`];
/// exclusions use `CASE` to select one core's strategy ids per row.
/// A TEXT `strategyid` compares by affinity differently from the old join; the exact selector
/// already compares the same way, so both filters agree.
///
/// Two shapes. A query with a positive term keeps rows whose strategy name matches, so rows
/// without a named strategy drop out. An exclusion-only query means "everything except", so it
/// drops only rows whose named strategy fails it: manual, sid-0 and NULL-core rows, and those of
/// a strategy neither the archive nor its trades name, survive (`CASE` defaults to zero and
/// `COALESCE` keeps a NULL result from dropping the row).
///
/// Args:
///     sql: Mutable WHERE clause receiving the name predicate.
///     filter: Complete Report filter containing the optional name mask.
///     columns: Columns available on the current report source.
///     meta: Strategy metadata of this read, carrying the resolved mask.
///
/// Returns:
///     Nothing; a non-empty mask of either shape fails closed when its identity or name metadata
///     is unavailable, since not even an exclusion can be proven then.
pub(super) fn append_strategy_name_mask(
    sql: &mut String,
    filter: &ReportFilter,
    columns: &std::collections::HashSet<String>,
    meta: &StrategyMeta,
) {
    if strategy_name_query(filter).is_none() {
        return;
    }
    let mask = match &meta.name_mask {
        Some(mask)
            if meta.names && columns.contains("core_uid") && columns.contains("strategyid") =>
        {
            mask
        }
        _ => {
            sql.push_str(" AND 1=0");
            return;
        }
    };

    let sid = crate::db::analytics::effective_sid_expr("r", columns, meta.names);
    if mask.pairs.is_empty() {
        if mask.positive {
            sql.push_str(" AND 1=0");
        }
        return;
    }
    if mask.positive {
        let groups = core_sid_groups_sql(&sid, &mask.pairs);
        sql.push_str(&format!(" AND ({groups})"));
    } else {
        let case = core_sid_case_sql(&sid, &mask.pairs, false);
        sql.push_str(&format!(" AND NOT COALESCE({case}, 0)"));
    }
}

/// Append the "enabled only" predicate: keep manual rows and trades of enabled strategies.
///
/// The row's strategy is the EFFECTIVE id the checklist and the name mask use, so an attributed
/// liquidation follows the checkbox of the strategy it is listed under. The predicate fails OPEN,
/// the opposite of the mask: a mask is a request for something, and an unprovable match must not
/// claim it; this filter removes trades, and a trade it cannot judge must not silently vanish. So
/// it keeps every row when the strategies database is absent or fails the attach probe, when the
/// source lacks an identity column, and for a core whose replica holds no head yet.
/// [`enabled_filter_bypassed`] tells the caller when that happened. A head scan that fails on an
/// attached database is not one of these cases: it fails the read in [`report_strategy_meta`].
///
/// Args:
///     sql: Mutable WHERE clause receiving the predicate.
///     filter: Complete Report filter.
///     columns: Columns available on the current report source.
///     meta: Strategy metadata of this read, carrying the enabled heads.
///
/// Returns:
///     Nothing; `sql` is unchanged when the switch is off or nothing can be judged.
pub(super) fn append_enabled_strategies(
    sql: &mut String,
    filter: &ReportFilter,
    columns: &std::collections::HashSet<String>,
    meta: &StrategyMeta,
) {
    let Some(heads) = enabled_heads(filter, columns, meta) else {
        return;
    };
    let mut by_core: BTreeMap<i64, BTreeSet<i64>> = heads
        .known_cores
        .iter()
        .map(|core_uid| (*core_uid, BTreeSet::new()))
        .collect();
    for (core_uid, ids) in &heads.enabled {
        by_core.entry(*core_uid).or_default().extend(ids);
    }
    let sid = crate::db::analytics::effective_sid_expr("r", columns, meta.names);
    let case = core_sid_case_sql(&sid, &by_core, true);
    sql.push_str(&format!(" AND (COALESCE({sid}, 0) = 0 OR {case})"));
}

/// The enabled heads "enabled only" can judge this source by, or `None` when it judges nothing.
///
/// Args:
///     filter: Complete Report filter.
///     columns: Columns available on the current report source.
///     meta: Strategy metadata of this read.
///
/// Returns:
///     The heads when the switch is on, the replica was read, at least one core has arrived, and
///     the source carries both identity columns.
fn enabled_heads<'a>(
    filter: &ReportFilter,
    columns: &std::collections::HashSet<String>,
    meta: &'a StrategyMeta,
) -> Option<&'a crate::db::analytics::EnabledStrategies> {
    if !filter.enabled_strategies_only {
        return None;
    }
    let heads = meta.enabled.as_ref()?;
    (!heads.known_cores.is_empty()
        && columns.contains("core_uid")
        && columns.contains("strategyid"))
    .then_some(heads)
}

/// Whether "enabled only" kept trades it could not judge under this filter.
///
/// True when at least one row the filter returns belongs to a strategy (effective id other than 0)
/// whose core's strategies replica has not arrived, or when the strategies database is absent or
/// fails the attach probe, or a source without identity columns contributes such rows. The Report says so beside the checkbox
/// instead of presenting those trades as enabled ones.
///
/// Args:
///     conn: Open report reader or snapshot — the one the rows were read from.
///     f: Complete Report filter.
///
/// Returns:
///     `false` whenever the switch is off.
///
/// Errors:
///     Returns `Failed` for source discovery, the replica read, or the probe query.
pub fn enabled_filter_bypassed(conn: &Connection, f: &ReportFilter) -> ReadResult<bool> {
    const CTX: &str = "reports: enabled_filter_bypassed";
    if !f.enabled_strategies_only {
        return Ok(false);
    }
    let meta = report_strategy_meta(conn, f).map_err(|error| read_fail_on(conn, CTX, error))?;
    for src in read_sources_res(conn)? {
        let (mut where_sql, params) = build_where(f, &src.cols, &meta);
        match enabled_heads(f, &src.cols, &meta) {
            // Judged by core: only a strategy row of a core the replica does not cover was kept
            // unjudged. A NULL core is never covered.
            Some(heads) => {
                let sid = crate::db::analytics::effective_sid_expr("r", &src.cols, meta.names);
                let known = heads
                    .known_cores
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(",");
                where_sql.push_str(&format!(
                    " AND COALESCE({sid}, 0) <> 0 \
                     AND (r.core_uid IS NULL OR r.core_uid NOT IN ({known}))"
                ));
            }
            // Nothing judged on this source: any strategy row it returns was kept unjudged.
            None if src.cols.contains("strategyid") => {
                where_sql.push_str(" AND COALESCE(r.\"strategyid\", 0) <> 0");
            }
            None => {}
        }
        let sql = format!("SELECT 1 FROM {} r{where_sql} LIMIT 1", src.table);
        let refs: Vec<&dyn rusqlite::types::ToSql> =
            params.iter().map(|value| value.as_ref()).collect();
        let mut stmt = conn.prepare(&sql).map_err(|e| read_fail_on(conn, CTX, e))?;
        if stmt
            .exists(refs.as_slice())
            .map_err(|e| read_fail_on(conn, CTX, e))?
        {
            return Ok(true);
        }
    }
    Ok(false)
}
