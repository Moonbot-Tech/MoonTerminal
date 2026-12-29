//! Automatic threshold tuning for the "By filter" axis: which report fields to use and which
//! ranges on them maximize period profit.
//!
//! This module owns the database side — one scan of the tuner source into column-oriented
//! memory — and hands the result to the DB-free threshold optimizer in the model's search and field-set
//! selector in the model's composition. Semantics match tuner variants: NULL fields equal 0 (COALESCE) and
//! bounds are inclusive, except a Detect field. Its number is missing on a deal of another
//! detect, and folding that NULL to 0 makes a Min look like it removed the deal. The scan stores
//! NaN there instead, and the optimizer treats that NaN as "the Min does not apply" — the same
//! rule as the what-if SQL (`IS NULL OR value >= min`). The database is scanned once and all
//! later work stays in memory, so call this ONLY from a background executor.
//!
//! The sample is ordered chronologically here, which is what makes a train/holdout split and a
//! drawdown figure mean anything at all: both read the sequence, not the set.

mod jobs;

/// Compatibility paths for terminal search jobs.
pub(crate) mod search {
    pub use super::jobs::{install_job, par_map_job};
    pub use moon_tape_model::threshold_search::search::{
        cap_global_pool, heavy_search_supported, install, search_threads,
    };
}

use super::FIELDS;
use crate::db::ReadResult;
use crate::db::analytics::Query;
use crate::db::read_fail::read_fail_on;
pub(crate) use moon_tape_model::threshold_search::train_split;
pub use moon_tape_model::threshold_search::{
    ComposeBudget, ComposeDecision, ComposeSkip, ComposedSet, EDGES_DEFAULT, EDGES_MAX,
    EDGES_MAX_LIGHT, EDGES_MIN, RESTARTS_DEFAULT, RESTARTS_MIN, SearchHandle, SearchParams,
    SearchResult, composition_budget, edges_max, restarts_max,
};
use moon_tape_model::threshold_search::{chronological_order, effective_field_value, gather};
use rusqlite::Connection;
pub use search::{
    cap_global_pool, heavy_search_supported, install, install_job, par_map_job, search_threads,
};

#[cfg(test)]
mod tests;

/// Maximize combined profit with random-restart coordinate descent while retaining at least
/// `params.min_n` trades, or — where that is `None` — one tenth of the trades fitted on.
///
/// Each attempt runs at most 16 passes. At most two Delta2/3 slot fields may carry ranges because
/// the strategy format cannot store more.
///
/// `handle` stops the search and carries its progress; build a fresh one per call. A stopped
/// search returns the best complete answer it reached. For an all-fields search, `completed()` is
/// the number of completed restarts behind that answer; during composition it is an internal
/// work counter spanning candidate rankings, folds, and the final refit.
///
/// With `params.train_frac` below 1 the search only ever sees the oldest share of the period and
/// the rest becomes the result's holdout, which is what separates a range that found something
/// from one that memorized the sample it was handed.
///
/// `Ok(None)` means the sample is too small, or the search was stopped before it had an answer;
/// `NotReady` means the replica or required schema is absent, while `Failed` means opening or
/// scanning the replica failed.
pub fn suggest(
    q: &Query,
    params: SearchParams<'_>,
    handle: &SearchHandle,
) -> ReadResult<Option<SearchResult>> {
    let ne = params.edges.clamp(EDGES_MIN, edges_max());
    // Stopped mid-scan: nothing was searched, so there is nothing to report.
    let Some((profits, vals, closes)) = scan(q, handle)? else {
        return Ok(None);
    };
    Ok(moon_tape_model::threshold_search::suggest_from_sample(
        (profits, vals, closes),
        !q.strategies.is_empty(),
        params,
        handle,
        ne,
        clock_seed,
    ))
}

/// The seed of a search nobody chose one for.
fn clock_seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

/// [`suggest`] over the trades of ONE strategy that are in memory already.
///
/// Args:
///     rows: Profits, one column of raw cells per entry of [`FIELDS`], and closes, in any order.
pub(crate) fn suggest_from_rows(
    (profits, cells, closes): (Vec<f64>, Vec<Vec<Option<f64>>>, Vec<i64>),
    params: SearchParams<'_>,
    handle: &SearchHandle,
) -> Option<SearchResult> {
    let ne = params.edges.clamp(EDGES_MIN, edges_max());
    let vals: Vec<Vec<f64>> = (FIELDS.iter().zip(cells))
        .map(|(spec, column)| {
            let effective = |cell| effective_field_value(spec.class, cell);
            column.into_iter().map(effective).collect()
        })
        .collect();
    let order = chronological_order(&closes, &profits, &vals);
    let sample = (
        gather(&profits, &order),
        vals.iter().map(|column| gather(column, &order)).collect(),
        order.iter().map(|at| closes[*at]).collect(),
    );
    moon_tape_model::threshold_search::suggest_from_sample(
        sample, true, params, handle, ne, clock_seed,
    )
}

/// The column-oriented sample the optimizer runs on: per-trade profits, one value column per
/// entry in `FIELDS`, and the close timestamps the split is cut on. Rows are ordered oldest
/// first — see [`chronological_order`].
type Sample = (Vec<f64>, Vec<Vec<f64>>, Vec<i64>);

/// Rows read between two cancellation checks during the scan.
///
/// The check is one relaxed atomic load, so it could run per row; batching keeps it out of the
/// inner loop's way while still answering a stop within a fraction of a scan. Now that the search
/// itself is measured in milliseconds, this scan is the longer half of a suggestion, and a Stop
/// that only takes effect after it would be the slow one.
const SCAN_CANCEL_EVERY: usize = 4096;

/// Scan profit and effective field values into column-oriented memory, oldest trade first.
///
/// Args:
///     q: Report scope and period.
///     handle: Cancellation of the search this scan feeds.
///
/// Returns:
///     Per-trade profits and one value column per entry in `FIELDS`, `None` when the search was
///     stopped mid-scan, or a classified read failure. Every value feeds the optimizer, so an
///     unreadable cell aborts the calculation. NULL maps to `0.0`, except on a Detect field,
///     where it maps to NaN so a Min does not apply to a deal that never carried the number.
///     A read error does not become either stand-in.
fn scan(q: &Query, handle: &SearchHandle) -> ReadResult<Option<Sample>> {
    super::read_tuner_rows(q, |conn, q, src| scan_on(conn, q, src, handle))
}

/// Materialize one threshold-search sample inside the quote-preflight snapshot.
///
/// Args:
///     conn: Pinned report snapshot.
///     q: Floored tuner query used by the unified source.
///     src: Unified report source built from the same snapshot.
///     handle: Cancellation state sampled during the scan.
///
/// Returns:
///     The complete sample, `None` when cancelled, or a classified read failure.
fn scan_on(
    conn: &Connection,
    q: &Query,
    src: &str,
    handle: &SearchHandle,
) -> ReadResult<Option<Sample>> {
    const CTX: &str = "tuner: threshold_search";
    let nf = FIELDS.len();
    let cols = FIELDS
        .iter()
        .map(|s| format!("o.\"{}\"", s.col))
        .collect::<Vec<_>>()
        .join(", ");
    // Ordering is imposed in memory rather than by the query: no single column of this UNION is
    // unique, so no SQL `ORDER BY` can be total, and a partial one only hides that.
    let sql = format!("SELECT {cols}, COALESCE(o.pnl,0), COALESCE(o.closedate,0) FROM {src}");
    let mut profits: Vec<f64> = Vec::new();
    let mut closes: Vec<i64> = Vec::new();
    let mut vals: Vec<Vec<f64>> = vec![Vec::new(); nf];
    let mut stmt = conn.prepare(&sql).map_err(|e| read_fail_on(conn, CTX, e))?;
    let mut rows = stmt
        .query(rusqlite::params![q.from, q.to])
        .map_err(|e| read_fail_on(conn, CTX, e))?;
    while let Some(r) = rows.next().map_err(|e| read_fail_on(conn, CTX, e))? {
        if profits.len().is_multiple_of(SCAN_CANCEL_EVERY) && handle.is_cancelled() {
            // The scan is a unit of work like any other, and dropping it mid-way is exactly what
            // `abandoned` exists to report — otherwise a stop during the scan reads as "the
            // period simply has no suggestion".
            handle.note_abandoned();
            return Ok(None);
        }
        profits.push(r.get(nf).map_err(|e| read_fail_on(conn, CTX, e))?);
        closes.push(r.get(nf + 1).map_err(|e| read_fail_on(conn, CTX, e))?);
        for (fi, col) in vals.iter_mut().enumerate() {
            let v = r
                .get::<_, Option<f64>>(fi)
                .map_err(|e| read_fail_on(conn, CTX, e))?;
            col.push(effective_field_value(FIELDS[fi].class, v));
        }
    }
    let order = chronological_order(&closes, &profits, &vals);
    let sorted_vals = vals.iter().map(|col| gather(col, &order)).collect();
    let sorted_closes = order.iter().map(|t| closes[*t]).collect();
    Ok(Some((gather(&profits, &order), sorted_vals, sorted_closes)))
}
