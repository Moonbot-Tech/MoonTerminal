//! types items for report reads.

use super::*;

/// Query result containing column names and generic value rows for every column.
///
/// `cols` is a RUNTIME list from `PRAGMA table_info`, so core-added fields appear
/// without code changes: known columns keep canonical order and new ones follow.
pub struct ReportTable {
    pub cols: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    /// `core_uid` for each row, parallel to `rows`.
    ///
    /// This service column is absent from `cols` and `DISPLAY_COLUMNS`, but lets a
    /// report coin click open the chart ON THE CORE that made the trade
    /// (`core_uid` equals the runtime `CoreId`).
    pub core_uids: Vec<u64>,
    /// `newrecid` (the replica replication key) for each row, parallel to `rows`.
    ///
    /// Also a hidden service column. It is the id the soft-delete protocol addresses, so the
    /// Report panel actions read it to build `set_report_rows_deleted`. Legacy rows, which have no
    /// `newrecid` and cannot be soft-deleted, carry `0` — never a real rec id.
    pub rec_ids: Vec<i64>,
    /// Report database epoch of each core's local replica at the moment these rows were read,
    /// keyed by `core_uid`. A hide/restore of rows selected here carries it (MoonBot 7.74 F6+),
    /// so the core rejects the command if its report database has changed since. A core with no
    /// stored checkpoint is absent: its rows cannot authorize a change.
    pub epochs: HashMap<u64, i32>,
}

/// Bounded durable chart-history result with explicit truncation state.
#[derive(Debug, Clone, PartialEq)]
pub struct ChartTradeHistory {
    /// Newest-first records in the exact requested scope.
    pub records: Vec<ChartTradeRecord>,
    /// Whether at least one older matching record was omitted by the cap.
    pub truncated: bool,
}

/// Escape the LIKE wildcards `%`, `_` and the escape character itself with a backslash.
pub(super) fn escape_like(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}
