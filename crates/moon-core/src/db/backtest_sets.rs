//! The saved sets of the tuner's Backtest page, in `backtest_sets.sqlite`.
//!
//! A set is one of two things. A RULE is a condition over the recorded tapes — which exchanges,
//! which kinds of strategy fired there, which coins — and holds no tape itself: it fills up as the
//! terminal records. A COLLECTION is a list of stretches, each of which may be a part of a longer
//! tape. Neither holds a period: a set is seen through the page's own.
//!
//! The prints and the candles stay once in the common stores whatever the sets say: two collections
//! may hold the same stretch, and deleting a set deletes neither. The other way round a collection
//! protects them: what cleans the stores asks [`stretches`] what may not go.
//!
//! What a set names is spelled as the tape store spells it. A database of its own, and backed up like
//! the archives that cannot be read off anything else: a collection is put together by hand and may
//! hold a hundred thousand stretches, of which a change touches a few.
//!
//! Everything here blocks: off the UI thread only.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Once;
use std::time::Duration;

use anyhow::Context as _;
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};
use serde::{Deserialize, Serialize};

use crate::config::paths;
use crate::market::trade_replay::Coverage;
use crate::market::trade_replay::trade_cache::KeepMap;

const SCHEMA_VERSION: &str = "1";
const BUSY_TIMEOUT: Duration = Duration::from_secs(3);

/// What of a tape a stretch is run up to from: the recorder keeps as much before a trade.
const RUN_UP_MS: i64 = 10 * 60_000;

/// A market of an exchange.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SetMarket {
    pub exchange: String,
    pub market: String,
}

/// A stretch of a market's prints, both ends included, Unix ms.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Stretch {
    pub at: SetMarket,
    pub from_ms: i64,
    pub to_ms: i64,
}

/// A condition over the tapes. An empty field leaves its question open.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SetRule {
    pub exchanges: Vec<String>,
    /// The kinds of strategy that fired on a tape, by their ordinals.
    pub kinds: Vec<u8>,
    /// What the coin's name holds.
    pub coin: String,
    /// Only tapes with every candle a run looks back on.
    pub whole: bool,
    /// The coins that are listed but not played.
    pub off: Vec<SetMarket>,
}

/// One saved set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetHead {
    pub id: i64,
    pub name: String,
    /// Its condition; `None` is a collection.
    pub rule: Option<SetRule>,
}

/// What adding to a collection changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Added {
    /// The coins it did not have.
    pub coins: usize,
    /// The stretches it did not hold whole.
    pub stretches: usize,
}

/// How much a collection holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub coins: usize,
    pub stretches: usize,
    /// The first moment of it and the last one, Unix ms; zeros of an empty one.
    pub reach: (i64, i64),
}

/// Refuse a file of a build this one does not know.
fn check_version(conn: &Connection) -> anyhow::Result<()> {
    let stored: Option<String> = conn
        .query_row(
            "SELECT value FROM app_meta WHERE key='schema_version'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    anyhow::ensure!(
        stored.as_deref() == Some(SCHEMA_VERSION),
        "backtest sets schema_version {stored:?}, this build knows {SCHEMA_VERSION}"
    );
    Ok(())
}

fn init(conn: &mut Connection) -> anyhow::Result<()> {
    conn.busy_timeout(BUSY_TIMEOUT)?;
    super::wal::enable(conn)?;
    conn.pragma_update(None, "synchronous", "FULL")?;
    conn.pragma_update(None, "foreign_keys", true)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS app_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO app_meta (key, value) VALUES ('schema_version', ?1)",
        [SCHEMA_VERSION],
    )?;
    check_version(&tx)?;
    // `deleted` keeps a set for the way back until the next start.
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS sets (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             name TEXT NOT NULL,
             rule TEXT,
             deleted INTEGER NOT NULL DEFAULT 0
         );
         CREATE TABLE IF NOT EXISTS stretches (
             set_id INTEGER NOT NULL REFERENCES sets ON DELETE CASCADE,
             exchange TEXT NOT NULL,
             market TEXT NOT NULL,
             from_ms INTEGER NOT NULL,
             to_ms INTEGER NOT NULL,
             PRIMARY KEY (set_id, exchange, market, from_ms)
         ) WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS stretches_by_market
             ON stretches(exchange, market, from_ms, to_ms);",
    )?;
    tx.commit()?;
    Ok(())
}

/// Open for writing, making the file when there is none.
fn open_at(path: &Path) -> anyhow::Result<Connection> {
    let mut conn = Connection::open(path)?;
    init(&mut conn)?;
    Ok(conn)
}

fn writer() -> anyhow::Result<Connection> {
    static PURGED: Once = Once::new();
    let conn = open_at(&paths::backtest_sets_db_path()).context("the backtest's sets")?;
    let mut purged = Ok(0);
    // What was deleted before this start has had its way back.
    PURGED.call_once(|| purged = conn.execute("DELETE FROM sets WHERE deleted", []));
    purged.context("the backtest's deleted sets")?;
    Ok(conn)
}

/// Open for reading; `None` where there is no file.
fn opened(path: &Path) -> anyhow::Result<Option<Connection>> {
    if !path.try_exists()? {
        return Ok(None);
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags)?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    Ok(Some(conn))
}

/// Open for reading; `None` where no set was ever saved. The first save makes the file before the
/// tables, all of which come with one commit ([`init`]), so one without any is of that moment, or of
/// a terminal that ended in it.
fn reader_at(path: &Path) -> anyhow::Result<Option<Connection>> {
    let Some(conn) = opened(path)? else {
        return Ok(None);
    };
    let any = "SELECT EXISTS (SELECT 1 FROM sqlite_master)";
    if !conn.query_row(any, [], |row| row.get::<_, bool>(0))? {
        return Ok(None);
    }
    check_version(&conn)?;
    Ok(Some(conn))
}

fn reader() -> anyhow::Result<Option<Connection>> {
    reader_at(&paths::backtest_sets_db_path_no_create()).context("the backtest's sets")
}

/// Every set, in the order they were saved.
pub fn heads() -> anyhow::Result<Vec<SetHead>> {
    reader()?.map_or_else(|| Ok(Vec::new()), |conn| heads_on(&conn))
}

fn heads_on(conn: &Connection) -> anyhow::Result<Vec<SetHead>> {
    let mut rows = conn.prepare("SELECT id, name, rule FROM sets WHERE NOT deleted ORDER BY id")?;
    let rows = rows.query_map([], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get::<_, Option<String>>(2)?))
    })?;
    rows.map(|row| {
        let (id, name, rule) = row?;
        let rule = rule.map(|text| serde_json::from_str(&text)).transpose();
        let rule = rule.with_context(|| format!("the rule of the set {id}"))?;
        Ok(SetHead { id, name, rule })
    })
    .collect()
}

/// Save a condition as a set.
///
/// Returns:
///     Its id.
pub fn add_rule(name: &str, rule: &SetRule) -> anyhow::Result<i64> {
    let conn = writer()?;
    let text = serde_json::to_string(rule)?;
    conn.execute(
        "INSERT INTO sets (name, rule) VALUES (?1, ?2)",
        params![name, text],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Put another condition into a rule.
pub fn change_rule(id: i64, rule: &SetRule) -> anyhow::Result<()> {
    let text = serde_json::to_string(rule)?;
    writer()?.execute(
        "UPDATE sets SET rule = ?2 WHERE id = ?1 AND rule IS NOT NULL",
        params![id, text],
    )?;
    Ok(())
}

pub fn rename(id: i64, name: &str) -> anyhow::Result<()> {
    writer()?.execute("UPDATE sets SET name = ?2 WHERE id = ?1", params![id, name])?;
    Ok(())
}

/// Delete a set, or take the last deleting of it back: until the next start it is only hidden. A
/// hidden collection protects nothing.
pub fn set_deleted(id: i64, deleted: bool) -> anyhow::Result<()> {
    writer()?.execute(
        "UPDATE sets SET deleted = ?2 WHERE id = ?1",
        params![id, deleted],
    )?;
    Ok(())
}

/// Save stretches as a new collection.
///
/// Returns:
///     Its id, and what it holds: overlapping stretches are one.
pub fn add_collection(name: &str, of: &[Stretch]) -> anyhow::Result<(i64, Added)> {
    let mut conn = writer()?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute("INSERT INTO sets (name) VALUES (?1)", [name])?;
    let id = tx.last_insert_rowid();
    let added = unite(&tx, id, of)?;
    tx.commit()?;
    Ok((id, added))
}

/// Add stretches to a collection: what it holds already is not added again, and what overlaps or
/// touches becomes one stretch. The same trade would else be played, and summed, twice.
///
/// Returns:
///     What it did not have; `None` where there is no such collection any more.
pub fn add(id: i64, of: &[Stretch]) -> anyhow::Result<Option<Added>> {
    add_on(&mut writer()?, id, of)
}

fn add_on(conn: &mut Connection, id: i64, of: &[Stretch]) -> anyhow::Result<Option<Added>> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let there = tx
        .query_row(
            "SELECT 1 FROM sets WHERE id = ?1 AND rule IS NULL AND NOT deleted",
            [id],
            |_| Ok(()),
        )
        .optional()?;
    if there.is_none() {
        return Ok(None);
    }
    let added = unite(&tx, id, of)?;
    tx.commit()?;
    Ok(Some(added))
}

/// Unite stretches with what a collection holds of their markets.
fn unite(tx: &Transaction<'_>, id: i64, of: &[Stretch]) -> anyhow::Result<Added> {
    let mut by_market: BTreeMap<&SetMarket, Vec<(i64, i64)>> = BTreeMap::new();
    for Stretch { at, from_ms, to_ms } in of.iter().filter(|of| of.from_ms <= of.to_ms) {
        by_market.entry(at).or_default().push((*from_ms, *to_ms));
    }
    let mut held = tx.prepare(
        "SELECT from_ms, to_ms FROM stretches WHERE set_id = ?1 AND exchange = ?2 AND market = ?3",
    )?;
    let mut drop =
        tx.prepare("DELETE FROM stretches WHERE set_id = ?1 AND exchange = ?2 AND market = ?3")?;
    let mut put = tx.prepare("INSERT INTO stretches VALUES (?1, ?2, ?3, ?4, ?5)")?;
    let mut added = Added::default();
    for (SetMarket { exchange, market }, spans) in by_market {
        let rows = held.query_map(params![id, exchange, market], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
        let mut union = Coverage::from_spans(rows.collect::<Result<Vec<_>, _>>()?);
        let new_coin = union.is_empty();
        let mut new = 0;
        for span in spans {
            new += usize::from(!union.contains(span));
            union.add(span);
        }
        if new == 0 {
            continue;
        }
        added.coins += usize::from(new_coin);
        added.stretches += new;
        drop.execute(params![id, exchange, market])?;
        for &(from_ms, to_ms) in union.spans() {
            put.execute(params![id, exchange, market, from_ms, to_ms])?;
        }
    }
    Ok(added)
}

/// The stretches of a collection that reach into a period.
///
/// Args:
///     period: Its first moment and the first after it, Unix ms.
pub fn stretches_of(id: i64, period: (i64, i64)) -> anyhow::Result<Vec<Stretch>> {
    reader()?.map_or_else(|| Ok(Vec::new()), |conn| stretches_on(&conn, id, period))
}

fn stretches_on(
    conn: &Connection,
    id: i64,
    (from_ms, to_ms): (i64, i64),
) -> anyhow::Result<Vec<Stretch>> {
    let mut rows = conn.prepare(
        "SELECT exchange, market, from_ms, to_ms FROM stretches
         WHERE set_id = ?1 AND to_ms >= ?2 AND from_ms < ?3",
    )?;
    let rows = rows.query_map(params![id, from_ms, to_ms], |row| {
        Ok(Stretch {
            at: SetMarket {
                exchange: row.get(0)?,
                market: row.get(1)?,
            },
            from_ms: row.get(2)?,
            to_ms: row.get(3)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// How much every collection holds of a period, by its id. One that holds nothing of it is absent.
///
/// Args:
///     period: Its first moment and the first after it, Unix ms.
pub fn held_in(period: (i64, i64)) -> anyhow::Result<HashMap<i64, Held>> {
    reader()?.map_or_else(|| Ok(HashMap::new()), |conn| held_on(&conn, period))
}

fn held_on(conn: &Connection, (from_ms, to_ms): (i64, i64)) -> anyhow::Result<HashMap<i64, Held>> {
    let mut rows = conn.prepare(
        "SELECT set_id, COUNT(*), SUM(n), MIN(first), MAX(last) FROM (
             SELECT set_id, COUNT(*) AS n, MIN(from_ms) AS first, MAX(to_ms) AS last
             FROM stretches WHERE to_ms >= ?1 AND from_ms < ?2
             GROUP BY set_id, exchange, market
         ) GROUP BY set_id",
    )?;
    let rows = rows.query_map(params![from_ms, to_ms], |row| {
        let held = Held {
            coins: row.get::<_, i64>(1)? as usize,
            stretches: row.get::<_, i64>(2)? as usize,
            reach: (row.get(3)?, row.get(4)?),
        };
        Ok((row.get(0)?, held))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Everything the saved collections hold, by exchange and market: each stretch from its run-up to
/// its end. What cleans the tapes and the candles leaves it alone.
///
/// Returns:
///     The stretches; an error when the sets cannot be read, which is not "there are none": a
///     cleaning told so would take what they hold.
pub fn stretches() -> anyhow::Result<KeepMap> {
    protected_at(&paths::backtest_sets_db_path_no_create())
        .context("what the backtest's sets protect")
}

fn protected_at(path: &Path) -> anyhow::Result<KeepMap> {
    let mut held = KeepMap::new();
    let Some(conn) = opened(path)? else {
        return Ok(held);
    };
    // A file without its tables may be one that lost them, and a backup still names the tapes: here
    // that is no answer.
    check_version(&conn)?;
    let mut rows = conn.prepare(
        "SELECT exchange, market, from_ms, to_ms FROM stretches
         WHERE set_id IN (SELECT id FROM sets WHERE NOT deleted)
         ORDER BY exchange, market, from_ms",
    )?;
    let mut rows = rows.query([])?;
    let mut spans: BTreeMap<(String, String), Vec<(i64, i64)>> = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let (from_ms, to_ms): (i64, i64) = (row.get(2)?, row.get(3)?);
        let market = (row.get(0)?, row.get(1)?);
        spans
            .entry(market)
            .or_default()
            .push((from_ms.saturating_sub(RUN_UP_MS), to_ms));
    }
    held.extend((spans.into_iter()).map(|(market, spans)| (market, Coverage::from_spans(spans))));
    Ok(held)
}

#[cfg(test)]
mod tests;
