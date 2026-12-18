//! Load the report clock model and assemble its SQL predicates at the replica boundary.

use jiff::tz::TimeZone;
use moon_report_model::report_axis::ReportAxis;
use rusqlite::Connection;

use super::{ReadResult, rep::core_offset};

/// Construct a report axis from a replica reader or pinned snapshot.
pub trait ReportAxisLoad: Sized {
    /// Load every measured offset from the replica and pair it with a display zone.
    ///
    /// FAILS CLOSED, and that is the whole reason this returns a [`ReadResult`] rather than an
    /// axis: on a skewed core the identity axis is the WRONG-MONEY axis, so a measurement that
    /// cannot be read must stop the read rather than quietly become "no measurement". An ABSENT
    /// table is a different fact and is not a failure — a fresh install genuinely has nothing
    /// measured — and `core_offset::load_all` is what keeps the two apart.
    ///
    /// Args:
    ///     conn: Open report reader or pinned snapshot.
    ///     zone: Display zone the corrected instants are finally rendered in.
    ///
    /// Returns:
    ///     The axis in force, or a classified read failure.
    fn load(conn: &Connection, zone: &TimeZone) -> ReadResult<Self>;
}

impl ReportAxisLoad for ReportAxis {
    /// Keep persisted history on the strict path all the way from the SQLite cursor.
    fn load(conn: &Connection, zone: &TimeZone) -> ReadResult<Self> {
        core_offset::load_all(conn, zone)
    }
}

/// Most operands [`bounded_or_terms`] leaves side by side in one flat `OR` chain.
const FLAT_OR_TERMS: usize = 64;

/// Fold the operands of a per-segment disjunction so its expression depth stays bounded.
///
/// SQLite parses `a OR b OR c` as a left-deep tree and refuses to prepare one deeper than
/// `SQLITE_MAX_EXPR_DEPTH` (1000), so a long clock-offset history with one operand per
/// [`RowOffsetGroup`](moon_report_model::report_axis::RowOffsetGroup) could exceed it (#1372).
/// Past [`FLAT_OR_TERMS`] operands,
/// consecutive runs are wrapped into parenthesised sub-disjunctions, repeatedly, until at most
/// that many remain: depth grows with the logarithm of the count instead of the count. Operand
/// order is kept, so positional `?` parameters still bind in emission order, and SQLite's WHERE
/// analysis splits nested `OR`s back into one term list, so the plan does not change. At or
/// below the limit the operands come back untouched, keeping every ordinary history's SQL text.
///
/// Args:
///     terms: Disjunction operands, each a complete boolean expression.
///
/// Returns:
///     At most [`FLAT_OR_TERMS`] operands meaning the same disjunction, for the caller's own join.
pub(in crate::db) fn bounded_or_terms(mut terms: Vec<String>) -> Vec<String> {
    while terms.len() > FLAT_OR_TERMS {
        terms = terms
            .chunks(FLAT_OR_TERMS)
            .map(|chunk| format!("(({}))", chunk.join(") OR (")))
            .collect();
    }
    terms
}
