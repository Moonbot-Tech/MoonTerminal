//! What the stored rows weigh, and what they would weigh cut to a part of them: the figures a
//! caller shows before it deletes anything.
//!
//! A row's bytes are known without its page: an index carries them beside its key and its bounds
//! ([`Table::weights_index`]). SQLite keeps it in step with every insert, cut and eviction, an older
//! build's too, and the first open of a file made without it builds it where that open used to add
//! the same bytes up. Without it a sum over the file is a page read per row: 57 s over 413 000 rows
//! of 22.6 GB (2026-12-25).
//!
//! A row that stays only in part is weighed by the share of its prints that does. What a cleaning
//! frees of it differs by what packing gains in a shorter piece, a per cent or so over a store; to
//! know that beforehand is to pack every such row anew for everybody who needs a part of it, which
//! took minutes of a count. In the layout of older builds a row is several times longer than what a
//! cleaning leaves of it; those are moved to the other at the start, and weighed again after it.

use std::collections::HashMap;

use rusqlite::{Transaction, params};

use super::{Table, TapeFile, trim};
use moon_tape_model::coverage::Coverage;

/// One stored row, by the index alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowWeight {
    table: Table,
    rowid: i64,
    prints: i64,
    pub from_ms: i64,
    pub to_ms: i64,
    /// Its packed bytes.
    pub bytes: i64,
}

impl RowWeight {
    /// Whether it lies in the layout of older builds, whose rows are moved and packed again without
    /// a word to anybody ([`super::repack_batch`]).
    pub fn is_legacy(&self) -> bool {
        self.table == Table::Legacy
    }
}

/// The rows of one market, and of a moment: a row weighed here is still the row that was listed.
pub struct MarketRows<'a> {
    snapshot: Transaction<'a>,
    pub rows: Vec<RowWeight>,
}

impl TapeFile {
    /// The rows of a market, ascending within each layout. Reads no page of a table.
    ///
    /// Errors:
    ///     Any SQLite failure, a file whose owner has not made the index yet included.
    pub fn market_rows(
        &mut self,
        (exchange, market): &(String, String),
    ) -> rusqlite::Result<MarketRows<'_>> {
        let snapshot = self.conn.transaction()?;
        let mut rows = Vec::new();
        for table in Table::ALL {
            let mut read = snapshot.prepare_cached(&rows_sql(table))?;
            let read = read.query_map(params![exchange, market], |r| {
                Ok(RowWeight {
                    table,
                    rowid: r.get(0)?,
                    from_ms: r.get(1)?,
                    to_ms: r.get(2)?,
                    bytes: r.get(3)?,
                    prints: r.get(4)?,
                })
            })?;
            for row in read {
                rows.push(row?);
            }
        }
        Ok(MarketRows { snapshot, rows })
    }

    /// How many rows each market has. Reads no page of a table.
    pub fn row_counts(&self) -> rusqlite::Result<HashMap<(String, String), i64>> {
        let mut counts = HashMap::new();
        for table in Table::ALL {
            let mut read = self.conn.prepare_cached(&counts_sql(table))?;
            let read = read.query_map([], |r| Ok(((r.get(0)?, r.get(1)?), r.get::<_, i64>(2)?)))?;
            for row in read {
                let (market, rows) = row?;
                *counts.entry(market).or_default() += rows;
            }
        }
        Ok(counts)
    }

    /// Whether the file gets shorter by what is deleted from it. One made before that mode does only
    /// after a whole rewrite of it, which needs room on the disk.
    pub fn gives_pages_back(&self) -> rusqlite::Result<bool> {
        super::evict::gives_pages_back(&self.conn)
    }
}

impl MarketRows<'_> {
    /// About how many of its packed bytes a row would keep if only each of these parts of it stayed:
    /// the share of its prints that lies there. Nothing is nothing and the whole row is all of it to
    /// the byte, and a part of a part is never more. The prints are read once, and only if some part
    /// is neither.
    pub fn kept_bytes(&self, row: &RowWeight, parts: &[Coverage]) -> rusqlite::Result<Vec<i64>> {
        let whole = Coverage::one((row.from_ms, row.to_ms));
        let mut stamps = None;
        let mut out: Vec<i64> = Vec::with_capacity(parts.len());
        for part in parts {
            if part.is_empty() || *part == whole {
                out.push(if part.is_empty() { 0 } else { row.bytes });
                continue;
            }
            if stamps.is_none() {
                stamps = Some(self.stamps(row)?);
            }
            out.push(match stamps.as_ref().and_then(Option::as_deref) {
                // A cleaning that has to cut a row it cannot read drops it whole.
                None => 0,
                // Silence weighs nothing to speak of, however it is cut.
                Some([]) => row.bytes,
                Some(stamps) => {
                    let before = |ms: i64| stamps.partition_point(|&at| at < ms);
                    let spans = part.spans().iter();
                    let inside: usize = spans
                        .map(|&(from, to)| before(to.saturating_add(1)) - before(from))
                        .sum();
                    row.bytes * inside as i64 / stamps.len() as i64
                }
            });
        }
        Ok(out)
    }

    /// When the prints of a row were, ascending; `None` where it cannot be read.
    fn stamps(&self, row: &RowWeight) -> rusqlite::Result<Option<Vec<i64>>> {
        let sql = format!("SELECT ticks FROM {} WHERE rowid = ?1", row.table.name());
        let mut blob = self.snapshot.prepare_cached(&sql)?;
        let blob: Vec<u8> = blob.query_row([row.rowid], |r| r.get(0))?;
        let ticks = row.table.decode(&blob, row.prints).ok();
        Ok(ticks.map(|ticks| {
            let mut stamps: Vec<i64> = ticks.iter().map(|tick| tick.time_ms as i64).collect();
            stamps.sort_unstable();
            stamps
        }))
    }
}

/// What of a coverage lies inside a row.
pub fn part_of(row: &RowWeight, held: &Coverage) -> Coverage {
    trim::part_inside(held, (row.from_ms, row.to_ms))
}

/// A market's rows with their weights.
fn rows_sql(table: Table) -> String {
    format!(
        "SELECT rowid, from_ms, to_ms, LENGTH(ticks), {} FROM {} INDEXED BY {}
         WHERE exchange = ?1 AND market = ?2 ORDER BY from_ms",
        table.prints_sql(),
        table.name(),
        table.weights_index()
    )
}

/// How many rows a table has of each market.
fn counts_sql(table: Table) -> String {
    format!(
        "SELECT exchange, market, COUNT(*) FROM {} INDEXED BY {} GROUP BY exchange, market",
        table.name(),
        table.weights_index()
    )
}

#[cfg(test)]
mod tests;
