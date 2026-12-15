//! Terminal-observed exit executions, keyed by order incarnation until a report identifies it.

use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension, params, params_from_iter};

use super::{FailCode, ReadFail, ReadResult, read_fail};
use crate::config::paths;

const SCHEMA_VERSION: i64 = 1;
const BUSY_TIMEOUT: Duration = Duration::from_secs(3);
const QUEUE_CAP: usize = 1024;

/// Order UIDs may repeat after a core restart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OrderKey {
    pub core_uid: u64,
    pub order_uid: u64,
    pub opened_ms: i64,
}

/// One observed execution in capture order, with terminal UTC time in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StoredFill {
    pub seq: u32,
    pub t_ms: i64,
    pub qty: f64,
    pub price: f64,
}

/// Ordered inputs to the sole database writer.
#[derive(Debug)]
pub(crate) enum FillEvent {
    OrderOpened {
        key: OrderKey,
        coin: String,
        is_short: bool,
        entry_price: f64,
        entry_qty: f64,
    },
    Fill {
        key: OrderKey,
        fill: StoredFill,
    },
    Link {
        key: OrderKey,
        report_uid: i64,
    },
    ForgetCore {
        core_uid: u64,
        done: SyncSender<bool>,
    },
}

/// Reject unknown or malformed revisions on both the read and write paths.
fn check_version(conn: &Connection) -> rusqlite::Result<()> {
    let stored: Option<String> = conn
        .query_row(
            "SELECT value FROM app_meta WHERE key='schema_version'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if stored.as_deref().and_then(|v| v.parse().ok()) != Some(SCHEMA_VERSION) {
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_MISMATCH),
            Some(format!(
                "exit fills schema_version {stored:?}, this build knows {SCHEMA_VERSION}"
            )),
        ));
    }
    Ok(())
}

/// Create a separate WAL archive without migrating the trace or report databases.
fn init(conn: &Connection) -> rusqlite::Result<()> {
    conn.busy_timeout(BUSY_TIMEOUT)?;
    super::wal::enable(conn)?;
    conn.pragma_update(None, "synchronous", "FULL")?;
    conn.pragma_update(None, "foreign_keys", true)?;
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS app_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO app_meta (key, value) VALUES ('schema_version', ?1)",
        [SCHEMA_VERSION.to_string()],
    )?;
    check_version(&tx)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS exit_fill_orders (
             core_uid INTEGER NOT NULL,
             order_uid INTEGER NOT NULL,
             opened_ms INTEGER NOT NULL,
             coin TEXT NOT NULL,
             is_short INTEGER NOT NULL,
             entry_price REAL NOT NULL,
             entry_qty REAL NOT NULL,
             report_uid INTEGER,
             PRIMARY KEY (core_uid, order_uid, opened_ms)
         );
         CREATE UNIQUE INDEX IF NOT EXISTS exit_fill_report
             ON exit_fill_orders(core_uid, report_uid);
         CREATE TABLE IF NOT EXISTS exit_fills (
             core_uid INTEGER NOT NULL,
             order_uid INTEGER NOT NULL,
             opened_ms INTEGER NOT NULL,
             seq INTEGER NOT NULL,
             t_ms INTEGER NOT NULL,
             qty REAL NOT NULL,
             price REAL NOT NULL,
             PRIMARY KEY (core_uid, order_uid, opened_ms, seq),
             FOREIGN KEY (core_uid, order_uid, opened_ms)
                 REFERENCES exit_fill_orders ON DELETE CASCADE
         ) WITHOUT ROWID;",
    )?;
    tx.commit()
}

/// Each message commits in one statement. Cascading deletes remove the child rows atomically.
fn apply(conn: &Connection, event: &FillEvent) -> rusqlite::Result<()> {
    match event {
        FillEvent::OrderOpened {
            key,
            coin,
            is_short,
            entry_price,
            entry_qty,
        } => {
            conn.execute(
                "INSERT INTO exit_fill_orders
                 (core_uid, order_uid, opened_ms, coin, is_short, entry_price, entry_qty)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    key.core_uid as i64,
                    key.order_uid as i64,
                    key.opened_ms,
                    coin,
                    is_short,
                    entry_price,
                    entry_qty
                ],
            )?;
        }
        FillEvent::Fill { key, fill } => {
            conn.execute(
                "INSERT INTO exit_fills (core_uid, order_uid, opened_ms, seq, t_ms, qty, price)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    key.core_uid as i64,
                    key.order_uid as i64,
                    key.opened_ms,
                    fill.seq,
                    fill.t_ms,
                    fill.qty,
                    fill.price
                ],
            )?;
        }
        FillEvent::Link { key, report_uid } => {
            conn.execute(
                "UPDATE exit_fill_orders SET report_uid=?4
                 WHERE core_uid=?1 AND order_uid=?2 AND opened_ms=?3 AND report_uid IS NULL",
                params![
                    key.core_uid as i64,
                    key.order_uid as i64,
                    key.opened_ms,
                    report_uid
                ],
            )?;
        }
        FillEvent::ForgetCore { core_uid, .. } => {
            conn.execute(
                "DELETE FROM exit_fill_orders WHERE core_uid=?1",
                [*core_uid as i64],
            )?;
        }
    }
    Ok(())
}

/// Bounded writer channel shared by the terminal's core connections.
#[derive(Clone)]
pub(crate) struct FillSink(SyncSender<FillEvent>);

impl FillSink {
    /// Wait for queue space because a later snapshot cannot reconstruct an execution.
    pub(crate) fn send(&self, event: FillEvent) {
        if self.0.send(event).is_err() {
            log::error!("[x] exit fills: writer disconnected");
        }
    }
}

/// Open and initialize the archive once for the lifetime of the process.
pub(crate) fn sink() -> Option<FillSink> {
    static SINK: OnceLock<Option<FillSink>> = OnceLock::new();
    SINK.get_or_init(|| {
        let path = paths::exit_fills_db_path();
        match start_writer(&path) {
            Ok((sink, _)) => Some(sink),
            Err(error) => {
                log::error!(
                    "[x] exit fills: cannot start writer for {}: {error}",
                    path.display()
                );
                None
            }
        }
    })
    .clone()
}

/// Start the single owner and acknowledge storage cleanup only after its delete commits.
fn start_writer(path: &Path) -> anyhow::Result<(FillSink, std::thread::JoinHandle<()>)> {
    let conn = Connection::open(path)?;
    init(&conn)?;
    let (tx, rx) = sync_channel(QUEUE_CAP);
    let handle = std::thread::Builder::new()
        .name("exit-fills-db".into())
        .spawn(move || {
            for event in rx {
                let result = apply(&conn, &event);
                if let Err(error) = &result {
                    log::error!("[x] exit fills: write failed: {error}");
                }
                if let FillEvent::ForgetCore { done, .. } = event {
                    let _ = done.try_send(result.is_ok());
                }
            }
        })?;
    Ok((FillSink(tx), handle))
}

/// Join the trace deletion barrier only when a fills writer is available to acknowledge it.
pub(super) fn forget_core(core_uid: u64) -> bool {
    if matches!(paths::exit_fills_db_path().try_exists(), Ok(false)) {
        return true;
    }
    let Some(sink) = sink() else {
        return true;
    };
    let (done, rx) = sync_channel(1);
    sink.send(FillEvent::ForgetCore { core_uid, done });
    rx.recv() == Ok(true)
}

/// Read linked fills in sequence order off the UI thread. Absent files, unlinked orders and
/// placeholder report UIDs contribute no rows. Open, schema and query failures propagate.
pub fn read_many(core_uid: u64, report_uids: &[i64]) -> ReadResult<HashMap<i64, Vec<StoredFill>>> {
    read_at(&paths::exit_fills_db_path(), core_uid, report_uids)
}

/// Skip the archive entirely when there are no reports to resolve.
fn read_at(
    path: &Path,
    core_uid: u64,
    report_uids: &[i64],
) -> ReadResult<HashMap<i64, Vec<StoredFill>>> {
    if report_uids.is_empty() {
        return Ok(HashMap::new());
    }
    read_archive(path, |conn| read_many_on(conn, core_uid, report_uids))
}

/// Recover the latest unlinked incarnation once when the feed first sees an order.
pub(crate) fn unlinked_key(core_uid: u64, order_uid: u64) -> ReadResult<Option<(OrderKey, u32)>> {
    read_archive(&paths::exit_fills_db_path(), |conn| {
        unlinked_key_on(conn, core_uid, order_uid)
    })
}

/// Resume after the highest committed sequence, including an opening with no fills yet.
fn unlinked_key_on(
    conn: &Connection,
    core_uid: u64,
    order_uid: u64,
) -> rusqlite::Result<Option<(OrderKey, u32)>> {
    conn.query_row(
        "SELECT o.opened_ms, COALESCE((
             SELECT MAX(f.seq) + 1 FROM exit_fills f
             WHERE f.core_uid=o.core_uid AND f.order_uid=o.order_uid AND f.opened_ms=o.opened_ms
         ), 0)
         FROM exit_fill_orders o
         WHERE o.core_uid=?1 AND o.order_uid=?2 AND o.report_uid IS NULL
         ORDER BY o.opened_ms DESC LIMIT 1",
        params![core_uid as i64, order_uid as i64],
        |row| {
            let key = OrderKey {
                core_uid,
                order_uid,
                opened_ms: row.get(0)?,
            };
            Ok((key, row.get(1)?))
        },
    )
    .optional()
}

/// Open an independent read snapshot. Damage here must not trip the report replica write barrier.
fn read_archive<T: Default>(
    path: &Path,
    query: impl FnOnce(&Connection) -> rusqlite::Result<T>,
) -> ReadResult<T> {
    const CTX: &str = "exit fills: read";
    if !path
        .try_exists()
        .map_err(|e| read_fail::io_fail(CTX, path, &e))?
    {
        return Ok(T::default());
    }
    let read = || {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let mut conn = Connection::open_with_flags(path, flags)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        super::trace::install_on(&mut conn);
        let tx = conn.transaction()?;
        check_version(&tx)?;
        query(&tx)
    };
    read().map_err(|error| {
        let code = match &error {
            rusqlite::Error::SqliteFailure(e, _) => FailCode::Sqlite {
                primary: e.extended_code & 0xff,
                extended: e.extended_code,
            },
            _ => FailCode::None,
        };
        ReadFail::failed(
            read_fail::classify(&error),
            error.to_string(),
            path,
            CTX,
            code,
        )
    })
}

/// Resolve only requested reports, keeping each query below SQLite's variable limit.
fn read_many_on(
    conn: &Connection,
    core_uid: u64,
    report_uids: &[i64],
) -> rusqlite::Result<HashMap<i64, Vec<StoredFill>>> {
    let mut ids = report_uids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    let mut out: HashMap<i64, Vec<StoredFill>> = HashMap::new();
    for chunk in ids.chunks(256) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT o.report_uid, f.seq, f.t_ms, f.qty, f.price
             FROM exit_fill_orders o JOIN exit_fills f USING (core_uid, order_uid, opened_ms)
             WHERE o.core_uid=? AND o.report_uid<>0 AND o.report_uid IN ({placeholders})
             ORDER BY o.report_uid, f.seq"
        );
        let mut stmt = conn.prepare_cached(&sql)?;
        let mut rows = stmt.query(params_from_iter(
            std::iter::once(core_uid as i64).chain(chunk.iter().copied()),
        ))?;
        while let Some(row) = rows.next()? {
            out.entry(row.get(0)?).or_default().push(StoredFill {
                seq: row.get(1)?,
                t_ms: row.get(2)?,
                qty: row.get(3)?,
                price: row.get(4)?,
            });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
