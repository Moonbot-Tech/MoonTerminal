//! One-minute days kept past their retention because a closed trade's window lies in them.
//!
//! A trade window draws its trade on the venue's one-minute bars, and the cache is where those
//! bars outlive the venue: Hyperliquid serves only its last 5 000 one-minute bars (about three and
//! a half days), while kind 1 is kept 30 days ([`super::cache::retention_days`]). Past that a trade window
//! opened on the trade has no bars left anywhere. So the days its window touches are kept for as
//! long as the report knows the trade.
//!
//! The cache knows markets and days, not trades. The terminal says which days to keep: once per
//! process it resolves the report's closed rows to the markets the cache holds and writes the
//! days their windows touch into the `kept_minutes` table — replacing it when every row resolved,
//! adding to it otherwise (`settings::storage::trades_cleanup::candles`). The startup prune then
//! spares a kind-1 chunk
//! whose `(exchange, market, day)` is listed. The list is the previous process's answer, read
//! before this process has rebuilt it: a day claimed for the first time is spared from the NEXT
//! start on, which is soon enough while the day is still inside its 30 days.
//!
//! A process that never writes the list — the station, a bench run — finds it empty and prunes
//! kind 1 exactly as before; one whose rebuild failed keeps the last list it wrote. An older
//! executable ignores the table and prunes the kept days: downgrading loses them.

/// The table of kept days, created beside the chunk tables by `init_schema`.
pub(super) const CREATE_TABLE: &str = "CREATE TABLE IF NOT EXISTS kept_minutes(
    exchange TEXT NOT NULL,
    market TEXT NOT NULL,
    day INTEGER NOT NULL,
    PRIMARY KEY(exchange, market, day)
) WITHOUT ROWID;";

/// What the cache holds of kind 1, for building the list of days to keep.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MinuteInventory {
    /// Every `(exchange, market)` with a kind-1 chunk in either table.
    pub keys: Vec<(String, String)>,
    /// The oldest kind-1 day either table holds; `None` when kind 1 is empty.
    pub floor_day: Option<i64>,
}

/// One kept day: the exchange key, the market and the UTC day number (`ms / DAY_MS`) a chunk
/// is filed under.
pub type KeptDay = (String, String, i64);

/// Read what the cache holds of kind 1.
///
/// Args:
///     conn: The worker's connection.
///
/// Returns:
///     The markets and the oldest day.
pub(super) fn minute_inventory(conn: &rusqlite::Connection) -> rusqlite::Result<MinuteInventory> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT exchange, market FROM chunks WHERE kind = 1
         UNION SELECT DISTINCT exchange, market FROM chunks_v2 WHERE kind = 1",
    )?;
    let keys = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<Vec<(String, String)>>>()?;
    let floor_day = conn.query_row(
        "SELECT MIN(day) FROM (SELECT MIN(day) AS day FROM chunks WHERE kind = 1
         UNION ALL SELECT MIN(day) FROM chunks_v2 WHERE kind = 1)",
        [],
        |row| row.get::<_, Option<i64>>(0),
    )?;
    Ok(MinuteInventory { keys, floor_day })
}

/// Write `days` into the list, in one transaction: a failure leaves the old list whole.
///
/// Args:
///     conn: The worker's connection.
///     days: The days to keep; duplicates are harmless.
///     replace: `true` drops every day not in `days` — only a claim that resolved every row may
///         say that; `false` adds `days` to what the list holds.
///
/// Returns:
///     How many distinct days the list now holds.
pub(super) fn replace_kept(
    conn: &rusqlite::Connection,
    days: &[KeptDay],
    replace: bool,
) -> rusqlite::Result<usize> {
    let tx = conn.unchecked_transaction()?;
    if replace {
        tx.execute("DELETE FROM kept_minutes", [])?;
    }
    {
        let mut insert = tx.prepare(
            "INSERT OR IGNORE INTO kept_minutes(exchange, market, day) VALUES(?1, ?2, ?3)",
        )?;
        for (exchange, market, day) in days {
            insert.execute(rusqlite::params![exchange, market, day])?;
        }
    }
    let held: i64 = tx.query_row("SELECT COUNT(*) FROM kept_minutes", [], |row| row.get(0))?;
    tx.commit()?;
    Ok(usize::try_from(held).unwrap_or(0))
}
