//! What is being downloaded into the Backtest page's collections, in `backtest_sets.sqlite` beside
//! the sets ([`super::backtest_sets`]).
//!
//! A job is of one collection and goes with it: deleting the collection for good deletes its jobs,
//! hiding it pauses them. What is downloaded is told per market, by the time that has been read and
//! filed, so that a job taken up again asks only for what is missing.
//!
//! Nothing goes on by itself after a restart. A job that was running when its terminal ended has
//! nobody to say so for it, so a running one carries the mark of the process that runs it, and to
//! any other process it reads as paused.
//!
//! Everything here blocks: off the UI thread only.

use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Context as _;
use moon_market_record::cut::Conditions;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use super::backtest_sets::{
    Added, Made, SetMarket, Stretch, has, insert_collection, is_collection, reader, unite, writer,
};
use crate::market::trade_replay::Coverage;

/// Made with the tables of the sets.
pub(super) const TABLES: &str = "CREATE TABLE IF NOT EXISTS downloads (
         id INTEGER PRIMARY KEY AUTOINCREMENT,
         set_id INTEGER NOT NULL REFERENCES sets ON DELETE CASCADE,
         exchange TEXT NOT NULL,
         from_ms INTEGER NOT NULL,
         to_ms INTEGER NOT NULL,
         conditions TEXT NOT NULL,
         state TEXT NOT NULL,
         runner INTEGER NOT NULL,
         place INTEGER NOT NULL
     );
     CREATE TABLE IF NOT EXISTS download_markets (
         download_id INTEGER NOT NULL REFERENCES downloads ON DELETE CASCADE,
         market TEXT NOT NULL,
         read TEXT NOT NULL DEFAULT '[]',
         failed TEXT,
         PRIMARY KEY (download_id, market)
     ) WITHOUT ROWID;";

/// What tells this process from every other one that ran a job.
static RUNNER: LazyLock<i64> = LazyLock::new(|| {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |now| now.as_micros() as i64)
});

/// What to download.
#[derive(Clone, Debug, PartialEq)]
pub struct Order {
    /// The exchange, as the tape store keys it.
    pub exchange: String,
    /// Both ends included, Unix ms.
    pub from_ms: i64,
    pub to_ms: i64,
    /// What to keep; the default keeps everything.
    pub conditions: Conditions,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Set going. One job is downloaded at a time: the first of these by [`jobs`], the others wait
    /// for their turn.
    Running,
    Paused,
    Stopped,
    Done,
}

impl State {
    fn text(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Stopped => "stopped",
            Self::Done => "done",
        }
    }

    /// A state as this process sees it.
    fn read(text: &str, is_ours: bool) -> anyhow::Result<Self> {
        Ok(match text {
            "running" if is_ours => Self::Running,
            "running" | "paused" => Self::Paused,
            "stopped" => Self::Stopped,
            "done" => Self::Done,
            other => anyhow::bail!("a download's state {other:?}"),
        })
    }
}

/// How far a market of a job has got.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    pub market: String,
    /// The time read from the exchange and filed: with conditions, more than the store has of it.
    pub read: Coverage,
    /// Why the rest could not be had the last time, as the downloader put it.
    pub failed: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub id: i64,
    /// The collection it fills.
    pub set: i64,
    pub order: Order,
    pub state: State,
    /// By their names.
    pub markets: Vec<Progress>,
}

impl Job {
    /// Whether all of the period has been read for a market.
    pub fn is_read(&self, of: &Progress) -> bool {
        of.read.contains((self.order.from_ms, self.order.to_ms))
    }
}

/// Make a collection, and set a job going that fills it.
///
/// Returns:
///     The collection's id and the job's.
pub fn create(name: &str, order: &Order, markets: &[String]) -> anyhow::Result<(i64, i64)> {
    create_on(&mut writer()?, *RUNNER, name, order, markets)
}

fn create_on(
    conn: &mut Connection,
    runner: i64,
    name: &str,
    order: &Order,
    markets: &[String],
) -> anyhow::Result<(i64, i64)> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let made = Made {
        by: order.conditions,
        from: None,
    };
    let set = insert_collection(&tx, name, Some(&made))?;
    let id = insert(&tx, runner, set, order, markets)?;
    tx.commit()?;
    Ok((set, id))
}

/// Set another job going, into a collection there is. What that one was made with stays as it is.
///
/// Returns:
///     Its id; `None` where there is no such collection any more.
pub fn add(set: i64, order: &Order, markets: &[String]) -> anyhow::Result<Option<i64>> {
    let mut conn = writer()?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if !is_collection(&tx, set)? {
        return Ok(None);
    }
    let id = insert(&tx, *RUNNER, set, order, markets)?;
    tx.commit()?;
    Ok(Some(id))
}

fn insert(
    tx: &Transaction<'_>,
    runner: i64,
    set: i64,
    order: &Order,
    markets: &[String],
) -> anyhow::Result<i64> {
    let Order {
        exchange,
        from_ms,
        to_ms,
        conditions,
    } = order;
    anyhow::ensure!(from_ms <= to_ms, "a download of {from_ms}..{to_ms}");
    tx.execute(
        "INSERT INTO downloads (set_id, exchange, from_ms, to_ms, conditions, state, runner, place)
         VALUES (?1, ?2, ?3, ?4, ?5, 'running', ?6,
                 (SELECT IFNULL(MAX(place), 0) + 1 FROM downloads))",
        params![
            set,
            exchange,
            from_ms,
            to_ms,
            serde_json::to_string(conditions)?,
            runner
        ],
    )?;
    let id = tx.last_insert_rowid();
    let mut put =
        tx.prepare("INSERT OR IGNORE INTO download_markets (download_id, market) VALUES (?1, ?2)")?;
    for market in markets {
        put.execute(params![id, market])?;
    }
    Ok(id)
}

/// Every job of a collection that is not deleted, in the order they were set going.
pub fn jobs() -> anyhow::Result<Vec<Job>> {
    reader()?.map_or_else(|| Ok(Vec::new()), |conn| jobs_on(&conn, *RUNNER))
}

fn jobs_on(conn: &Connection, runner: i64) -> anyhow::Result<Vec<Job>> {
    if !has(conn, "downloads")? {
        return Ok(Vec::new());
    }
    // Both readings are of one moment.
    let tx = conn.unchecked_transaction()?;
    let mut markets = tx.prepare(
        "SELECT market, read, failed FROM download_markets WHERE download_id = ?1 ORDER BY market",
    )?;
    let mut rows = tx.prepare(
        "SELECT downloads.id, set_id, exchange, from_ms, to_ms, conditions, state, runner = ?1
         FROM downloads JOIN sets ON sets.id = set_id WHERE NOT deleted ORDER BY place",
    )?;
    let mut rows = rows.query([runner])?;
    let mut jobs = Vec::new();
    while let Some(row) = rows.next()? {
        let id = row.get(0)?;
        let conditions = serde_json::from_str(&row.get::<_, String>(5)?);
        let progress = markets.query_map([id], |row| {
            Ok((row.get(0)?, row.get::<_, String>(1)?, row.get(2)?))
        })?;
        let progress = progress.map(|row| {
            let (market, read, failed) = row?;
            Ok(Progress {
                market,
                read: spans(&read)?,
                failed,
            })
        });
        jobs.push(Job {
            id,
            set: row.get(1)?,
            order: Order {
                exchange: row.get(2)?,
                from_ms: row.get(3)?,
                to_ms: row.get(4)?,
                conditions: conditions.with_context(|| format!("what the download {id} keeps"))?,
            },
            state: State::read(&row.get::<_, String>(6)?, row.get(7)?)?,
            markets: progress.collect::<anyhow::Result<_>>()?,
        });
    }
    Ok(jobs)
}

fn spans(text: &str) -> anyhow::Result<Coverage> {
    let spans: Vec<(i64, i64)> = serde_json::from_str(text).context("what a download has read")?;
    Ok(Coverage::from_spans(spans))
}

/// Put a job into another state. Set going, it takes the last place and tries again what failed;
/// one that is going already stays as it is.
///
/// Returns:
///     `false` where there is no such job any more, its collection being deleted.
pub fn set_state(id: i64, state: State) -> anyhow::Result<bool> {
    set_state_on(&mut writer()?, *RUNNER, id, state)
}

fn set_state_on(conn: &mut Connection, runner: i64, id: i64, state: State) -> anyhow::Result<bool> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let now = tx.query_row(
        "SELECT state, runner = ?2 FROM downloads JOIN sets ON sets.id = set_id
         WHERE downloads.id = ?1 AND NOT deleted",
        [id, runner],
        |row| Ok((row.get::<_, String>(0)?, row.get(1)?)),
    );
    let Some((now, is_ours)) = now.optional()? else {
        return Ok(false);
    };
    if State::read(&now, is_ours)? == state {
        return Ok(true);
    }
    tx.execute(
        "UPDATE downloads SET state = ?2, runner = ?3 WHERE id = ?1",
        params![id, state.text(), runner],
    )?;
    if state == State::Running {
        tx.execute(
            "UPDATE downloads SET place = (SELECT MAX(place) + 1 FROM downloads) WHERE id = ?1",
            [id],
        )?;
        tx.execute(
            "UPDATE download_markets SET failed = NULL WHERE download_id = ?1",
            [id],
        )?;
    }
    tx.commit()?;
    Ok(true)
}

/// Pause what is being downloaded into a collection.
pub(super) fn pause_into(tx: &Transaction<'_>, set: i64) -> anyhow::Result<()> {
    tx.execute(
        "UPDATE downloads SET state = 'paused' WHERE set_id = ?1 AND state = 'running'",
        [set],
    )?;
    Ok(())
}

/// Take a time as read for a market of a job, and put what was kept of it into the collection: both
/// or neither, so that nothing is taken for read that the collection does not protect. The prints
/// are filed before.
///
/// With conditions a time is read once the cutter's run over it has ended (`Cutter::end_run`), not
/// with every chunk: until then the cutter holds prints it has not decided on, and a run begun anew
/// in the middle does not see the shot that lies over the seam.
///
/// Args:
///     read: Both ends included, Unix ms: as far as the exchange's answer goes, silences included.
///     kept: The stretches kept of it.
///
/// Returns:
///     What the collection did not have; `None` where there is no such job any more, its collection
///     being deleted, or no such market in it.
pub fn filed(
    id: i64,
    market: &str,
    read: (i64, i64),
    kept: &[(i64, i64)],
) -> anyhow::Result<Option<Added>> {
    filed_on(&mut writer()?, id, market, read, kept)
}

fn filed_on(
    conn: &mut Connection,
    id: i64,
    market: &str,
    read: (i64, i64),
    kept: &[(i64, i64)],
) -> anyhow::Result<Option<Added>> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let of = tx.query_row(
        "SELECT set_id, exchange, read FROM downloads
         JOIN sets ON sets.id = set_id JOIN download_markets ON download_id = downloads.id
         WHERE downloads.id = ?1 AND market = ?2 AND NOT deleted",
        params![id, market],
        |row| Ok((row.get(0)?, row.get(1)?, row.get::<_, String>(2)?)),
    );
    let Some((set, exchange, before)) = of.optional()? else {
        return Ok(None);
    };
    let mut all = spans(&before)?;
    all.add(read);
    tx.execute(
        "UPDATE download_markets SET read = ?3, failed = NULL WHERE download_id = ?1 AND market = ?2",
        params![id, market, serde_json::to_string(all.spans())?],
    )?;
    let at = SetMarket {
        exchange,
        market: market.to_owned(),
    };
    let kept = kept.iter().map(|&(from_ms, to_ms)| Stretch {
        at: at.clone(),
        from_ms,
        to_ms,
    });
    let added = unite(&tx, set, &kept.collect::<Vec<_>>())?;
    tx.commit()?;
    Ok(Some(added))
}

/// Note why the rest of a market could not be had. The job goes on with the others.
pub fn failed(id: i64, market: &str, why: &str) -> anyhow::Result<()> {
    writer()?.execute(
        "UPDATE download_markets SET failed = ?3 WHERE download_id = ?1 AND market = ?2",
        params![id, market, why],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests;
