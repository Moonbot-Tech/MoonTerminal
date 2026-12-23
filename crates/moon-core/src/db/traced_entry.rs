//! The report rows whose entry order was created at one instant: how the Station finds the trade an
//! automation order became once the order itself is gone from the core's list.
//!
//! The core files the entry order's creation as `buysetdatems` on its own clock — the same instant
//! its order stream carries in UTC — so one core, side and coin with that instant names one trade.
//! The read stays on the `idx_rep_coin_entry` index: a trade's entry fills at or after its order
//! was created, which bounds `buydate` from below.

use super::{ReadResult, rep};

/// One report row whose entry order was created at the instant asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct TracedEntryRow {
    /// The row's address in the core's database, which `reports_query` returns as `new_rec_id`.
    pub new_rec_id: i64,
    /// The row's signed identity across copies of that database, which `reports_query` returns as
    /// `report_uid`; `None` from a core that files none.
    pub report_uid: Option<i64>,
    /// What the entry bought.
    pub bought_quantity: Option<f64>,
    /// Entry fill, core-local seconds.
    pub buy_s: i64,
    /// Entry fill, core-local milliseconds, when the row carries them.
    pub buy_ms: Option<i64>,
    /// Whether the trade has closed; an open row is a position the core still holds.
    pub closed: bool,
}

/// Rows of `core_uid` on one of `coins` and on the given side whose entry was created within
/// `tolerance_ms` of `created_local_ms` (core-local milliseconds).
///
/// Args:
///     coins: The spellings the report may use for the market, compared ignoring case.
///
/// Returns:
///     The rows, or `None` when the replica lacks a column the key needs (a replica from before
///     the core filed entry creations). `NotReady` when the replica is absent.
pub fn rows_by_entry_creation(
    core_uid: u64,
    coins: &[String],
    short: bool,
    created_local_ms: i64,
    tolerance_ms: i64,
) -> ReadResult<Option<Vec<TracedEntryRow>>> {
    let conn = super::open_reader()?;
    read_rows(
        &conn,
        core_uid,
        coins,
        short,
        created_local_ms,
        tolerance_ms,
    )
}

/// The read itself, on an open reader.
fn read_rows(
    conn: &rusqlite::Connection,
    core_uid: u64,
    coins: &[String],
    short: bool,
    created_local_ms: i64,
    tolerance_ms: i64,
) -> ReadResult<Option<Vec<TracedEntryRow>>> {
    const CTX: &str = "reports: entry by creation";
    let cols = rep::table_cols_res(conn)?;
    if coins.is_empty()
        || !["buysetdatems", "isshort", "coin", "buydate", "closedate"]
            .iter()
            .all(|col| cols.contains(*col))
    {
        return Ok(None);
    }
    // Columns an older core does not announce.
    let optional = |name: &'static str| if cols.contains(name) { name } else { "NULL" };
    let (uid, bought, buy_ms) = (
        optional("reportuid"),
        optional("boughtq"),
        optional("buydatems"),
    );
    let coin_slots = vec!["?"; coins.len()].join(", ");
    let sql = format!(
        "SELECT newrecid, {uid}, {bought}, buydate, {buy_ms}, closedate FROM {table}
         WHERE core_uid = ?1 AND buydate > 0 AND buydate >= ?2
           AND buysetdatems BETWEEN ?3 AND ?4 AND isshort = ?5
           AND coin COLLATE NOCASE IN ({coin_slots})",
        table = rep::TABLE,
    );
    let mut params: Vec<Box<dyn rusqlite::ToSql>> = vec![
        Box::new(core_uid as i64),
        Box::new((created_local_ms - tolerance_ms).div_euclid(1000)),
        Box::new(created_local_ms - tolerance_ms),
        Box::new(created_local_ms + tolerance_ms),
        Box::new(i64::from(short)),
    ];
    params.extend(
        coins
            .iter()
            .map(|coin| Box::new(coin.clone()) as Box<dyn rusqlite::ToSql>),
    );
    let fail = |e: rusqlite::Error| super::read_fail::read_fail(CTX, e);
    let mut stmt = conn.prepare(&sql).map_err(fail)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(params.iter()), |r| {
            Ok(TracedEntryRow {
                new_rec_id: r.get(0)?,
                report_uid: r.get::<_, Option<i64>>(1)?.filter(|uid| *uid != 0),
                bought_quantity: r.get(2)?,
                buy_s: r.get(3)?,
                buy_ms: r.get::<_, Option<i64>>(4)?.filter(|ms| *ms > 0),
                closed: r.get::<_, Option<i64>>(5)?.is_some_and(|close| close > 0),
            })
        })
        .map_err(fail)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(fail)?;
    Ok(Some(rows))
}

#[cfg(test)]
mod tests;
