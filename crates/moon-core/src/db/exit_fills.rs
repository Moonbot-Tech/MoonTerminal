//! Terminal-observed exit executions, keyed by order incarnation until a report identifies it.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
    params_from_iter,
};

use super::{ReadFail, ReadResult, read_fail};
use crate::config::paths;

const SCHEMA_VERSION: i64 = 1;
const BUSY_TIMEOUT: Duration = Duration::from_secs(3);
const QUEUE_CAP: usize = 1024;

/// Order UIDs may repeat after a core restart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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

/// Stable facts shared by resume, live matching and recovery after a Storage purge.
#[derive(Clone, Debug)]
pub(crate) struct Identity {
    pub coin: String,
    pub is_short: bool,
    pub entry_price: f64,
    pub entry_qty: f64,
}

impl Identity {
    /// Use the same relative tolerance for tiny token prices and large quantities.
    pub(crate) fn near(a: f64, b: f64) -> bool {
        a.is_finite()
            && b.is_finite()
            && a > 0.0
            && b > 0.0
            && (a - b).abs() <= 1e-6 * a.abs().max(b.abs())
    }

    /// Compare all entry facts before resuming or linking an order.
    pub(crate) fn matches(&self, coin: &str, short: bool, price: f64, qty: f64) -> bool {
        self.coin == coin
            && self.is_short == short
            && Self::near(self.entry_price, price)
            && Self::near(self.entry_qty, qty)
    }
}

/// Cost already accounted for on the last observed exit leg, including fallback prices.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LegState {
    pub id: i64,
    pub remaining: f64,
    pub value: f64,
}

/// A restarted feed continues a single durable sequence, including its committed link.
#[derive(Debug, PartialEq)]
pub(crate) struct Resume {
    pub key: OrderKey,
    pub next_seq: u32,
    pub leg: Option<LegState>,
    pub report_uid: Option<i64>,
}

/// Ordered inputs to the sole database writer.
#[derive(Debug)]
pub(crate) enum FillEvent {
    OrderOpened {
        key: OrderKey,
        identity: Identity,
    },
    EntryChanged {
        key: OrderKey,
        price: f64,
        qty: f64,
    },
    Fill {
        key: OrderKey,
        identity: Identity,
        report_uid: Option<i64>,
        leg: LegState,
        fill: StoredFill,
    },
    End {
        key: OrderKey,
        last_seq: u32,
    },
    Link {
        key: OrderKey,
        report_uid: i64,
        committed: Arc<AtomicBool>,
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
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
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
         CREATE INDEX IF NOT EXISTS exit_fill_orphans ON exit_fill_orders(opened_ms) WHERE report_uid IS NULL;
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
    // Additive metadata keeps existing v1 archives readable in both directions.
    if !has_sequence_metadata(&tx)? {
        tx.execute_batch(
            "ALTER TABLE exit_fill_orders ADD COLUMN gapped INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE exit_fill_orders ADD COLUMN first_seq INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE exit_fills ADD COLUMN leg_id INTEGER;
            ALTER TABLE exit_fills ADD COLUMN remaining REAL;
            ALTER TABLE exit_fills ADD COLUMN leg_value REAL;",
        )?;
    }
    if !has_settlement(&tx)? {
        tx.execute_batch("ALTER TABLE exit_fills ADD COLUMN settled INTEGER NOT NULL DEFAULT 1;")?;
    }
    tx.commit()
}

/// Earlier v1 observations do not carry explicit confirmation of the last piece.
fn has_settlement(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('exit_fills') WHERE name='settled')",
        [],
        |row| row.get(0),
    )
}

/// Read-only clients can open a v1 file before this build's first writer starts.
fn has_sequence_metadata(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('exit_fill_orders') WHERE name='gapped')",
        [],
        |row| row.get(0),
    )
}

/// Recreate a missing parent from the feed after an explicit purge. An existing order
/// keeps its committed report, even when this message was queued before acknowledgement.
fn save_order(
    conn: &Connection,
    key: OrderKey,
    identity: &Identity,
    report_uid: Option<i64>,
    first_seq: u32,
) -> rusqlite::Result<()> {
    let mut statement = conn.prepare_cached(
        "INSERT INTO exit_fill_orders
         (core_uid, order_uid, opened_ms, coin, is_short, entry_price, entry_qty, report_uid, first_seq)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(core_uid,order_uid,opened_ms) DO UPDATE SET
         entry_price=excluded.entry_price, entry_qty=excluded.entry_qty
         WHERE entry_price<>excluded.entry_price OR entry_qty<>excluded.entry_qty"
    )?;
    statement.execute(params![
        key.core_uid as i64,
        key.order_uid as i64,
        key.opened_ms,
        identity.coin,
        identity.is_short,
        identity.entry_price,
        identity.entry_qty,
        report_uid,
        first_seq
    ])?;
    Ok(())
}

/// Keep parent recovery and the execution in the same commit.
fn insert_fill(
    conn: &Connection,
    key: OrderKey,
    identity: &Identity,
    report_uid: Option<i64>,
    leg: LegState,
    fill: StoredFill,
) -> rusqlite::Result<()> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    save_order(&tx, key, identity, report_uid, fill.seq)?;
    let mut statement = tx.prepare_cached(
        "INSERT INTO exit_fills (core_uid, order_uid, opened_ms, seq, t_ms, qty, price, leg_id, remaining, leg_value, settled)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"
    )?;
    statement.execute(params![
        key.core_uid as i64,
        key.order_uid as i64,
        key.opened_ms,
        fill.seq,
        fill.t_ms,
        fill.qty,
        fill.price,
        leg.id,
        leg.remaining,
        leg.value,
        leg.remaining == 0.0
    ])?;
    drop(statement);
    tx.commit()
}

/// An insert failure can lose even the *last* piece, invisible to a sequence-hole check.
fn mark_gap(conn: &Connection, key: OrderKey) -> rusqlite::Result<()> {
    let changed = conn.execute(
        "UPDATE exit_fill_orders SET gapped=1 WHERE core_uid=?1 AND order_uid=?2 AND opened_ms=?3",
        params![key.core_uid as i64, key.order_uid as i64, key.opened_ms],
    )?;
    if changed == 0 {
        return Err(rusqlite::Error::QueryReturnedNoRows);
    }
    Ok(())
}

/// A restarted core can assign another order id to the same open position.
/// Only an empty old link is replaceable. The first new fill already includes earlier sales.
fn link_order(conn: &Connection, key: OrderKey, report_uid: i64) -> rusqlite::Result<()> {
    let link = || {
        let changed = conn
            .prepare_cached(
                "UPDATE exit_fill_orders SET report_uid=?4
                 WHERE core_uid=?1 AND order_uid=?2 AND opened_ms=?3
                 AND (report_uid IS NULL OR report_uid=?4)",
            )?
            .execute(params![
                key.core_uid as i64,
                key.order_uid as i64,
                key.opened_ms,
                report_uid
            ])?;
        if changed == 1 {
            Ok(())
        } else {
            Err(rusqlite::Error::QueryReturnedNoRows)
        }
    };
    // No extra query or explicit transaction on the ordinary path.
    match link() {
        Err(rusqlite::Error::SqliteFailure(code, _))
            if code.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE => {}
        result => return result,
    }
    let tx = conn.unchecked_transaction()?;
    let released = tx.execute(
        "DELETE FROM exit_fill_orders AS o
         WHERE o.core_uid=?1 AND o.report_uid=?2 AND o.gapped=0
         AND NOT EXISTS (SELECT 1 FROM exit_fills f WHERE f.core_uid=o.core_uid
             AND f.order_uid=o.order_uid AND f.opened_ms=o.opened_ms)",
        params![key.core_uid as i64, report_uid],
    )?;
    if released == 1 {
        link()?;
    } else {
        log::warn!(
            "exit fills: retaining earlier sales for core {} report {report_uid}",
            key.core_uid
        );
    }
    tx.commit()
}

/// Publish only after SQLite has committed. A second queued attempt for the same report
/// is harmless, while a missing or differently linked parent cannot acknowledge the match.
fn apply(conn: &Connection, event: &FillEvent) -> rusqlite::Result<()> {
    match event {
        FillEvent::OrderOpened { key, identity } => save_order(conn, *key, identity, None, 0)?,
        FillEvent::EntryChanged { key, price, qty } => {
            // A change alone must not resurrect a purged parent without its sequence or link.
            conn.prepare_cached(
                "UPDATE exit_fill_orders SET entry_price=?4,entry_qty=?5
                WHERE core_uid=?1 AND order_uid=?2 AND opened_ms=?3",
            )?
            .execute(params![
                key.core_uid as i64,
                key.order_uid as i64,
                key.opened_ms,
                price,
                qty
            ])?;
        }
        FillEvent::Fill {
            key,
            identity,
            report_uid,
            leg,
            fill,
        } => {
            insert_fill(conn, *key, identity, *report_uid, *leg, *fill)?;
        }
        // Only a clean removal can authorize reconstructing a missing residual.
        // If a final insert and its gap marker both failed, its sequence is absent
        // and this conditional update cannot certify the preceding partial.
        FillEvent::End { key, last_seq } => {
            conn.prepare_cached("UPDATE exit_fills SET settled=1 WHERE core_uid=?1 AND order_uid=?2 AND opened_ms=?3 AND seq=?4")?
                .execute(params![key.core_uid as i64,key.order_uid as i64,key.opened_ms,last_seq])?;
        }
        FillEvent::Link {
            key,
            report_uid,
            committed,
        } => {
            if committed.load(Ordering::Acquire) {
                return Ok(());
            }
            link_order(conn, *key, *report_uid)?;
            committed.store(true, Ordering::Release);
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

/// Closing the shared sender stops admission even when feed threads retain sink handles.
#[derive(Clone)]
pub(crate) struct FillSink(Arc<Mutex<Option<SyncSender<FillEvent>>>>);

impl FillSink {
    /// Wait for queue space outside the lock so shutdown can close a full queue.
    pub(crate) fn send(&self, event: FillEvent) {
        let tx = self.0.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(tx) = tx {
            if tx.send(event).is_err() {
                log::error!("[x] exit fills: writer disconnected");
            }
        }
    }
}

/// Keep ownership until the last accepted write and database close have completed.
struct Writer {
    sink: FillSink,
    gaps: Arc<Mutex<HashSet<OrderKey>>>,
    join: Mutex<Option<(Receiver<()>, std::thread::JoinHandle<()>)>>,
}

impl Writer {
    /// Disconnect producers, then join only after the worker has released SQLite.
    fn shutdown(&self, timeout: Duration) -> bool {
        self.sink.0.lock().unwrap_or_else(|e| e.into_inner()).take();
        let mut join = self.join.lock().unwrap_or_else(|e| e.into_inner());
        let Some((done, _)) = join.as_ref() else {
            return true;
        };
        if done.recv_timeout(timeout).is_err() {
            return false;
        }
        join.take().is_some_and(|(_, handle)| handle.join().is_ok())
    }
}

static WRITER: OnceLock<Option<Writer>> = OnceLock::new();
static DIRTY: AtomicBool = AtomicBool::new(false);

/// Consume the chart refresh edge once per UI coordination tick.
pub fn take_dirty() -> bool {
    DIRTY.swap(false, Ordering::AcqRel)
}

/// Normal app quit must not create an unused archive.
pub fn shutdown(timeout: Duration) -> bool {
    WRITER
        .get()
        .and_then(Option::as_ref)
        .is_none_or(|writer| writer.shutdown(timeout))
}

/// Open and initialize the archive once for the lifetime of the process.
pub(crate) fn sink() -> Option<FillSink> {
    WRITER
        .get_or_init(|| {
            let path = paths::exit_fills_db_path();
            start_writer(&path, &DIRTY)
                .map_err(|error| {
                    log::error!(
                        "[x] exit fills: cannot start writer for {}: {error}",
                        path.display()
                    );
                })
                .ok()
        })
        .as_ref()
        .map(|writer| writer.sink.clone())
}

/// SQLite may refuse both a fill and its gap marker. Keep those keys out of chart reads
/// until the marker commits, retrying on later writes and once more before shutdown.
fn persist_gaps(conn: &Connection, gaps: &Mutex<HashSet<OrderKey>>) {
    let pending = gaps.lock().unwrap_or_else(|e| e.into_inner()).clone();
    for key in pending {
        if mark_gap(conn, key).is_ok() {
            gaps.lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
        }
    }
}

/// Apply a message and fence any failed series before publishing the refresh edge.
fn write_event(
    conn: &Connection,
    event: &FillEvent,
    gaps: &Mutex<HashSet<OrderKey>>,
) -> rusqlite::Result<()> {
    let result = apply(conn, event);
    match (event, &result) {
        (FillEvent::Fill { key, .. }, Err(_)) => {
            gaps.lock().unwrap_or_else(|e| e.into_inner()).insert(*key);
        }
        (FillEvent::ForgetCore { core_uid, .. }, Ok(())) => {
            gaps.lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|key| key.core_uid != *core_uid);
        }
        _ => {}
    }
    persist_gaps(conn, gaps);
    result
}

/// Expire only unlinked observations on startup, preserving linked history indefinitely.
fn start_writer(path: &Path, dirty: &'static AtomicBool) -> anyhow::Result<Writer> {
    let conn = Connection::open(path)?;
    init(&conn)?;
    let cutoff = crate::util::now_unix_ms_i64().saturating_sub(30 * crate::backups::DAY_MS);
    conn.execute(
        "DELETE FROM exit_fill_orders WHERE report_uid IS NULL AND opened_ms < ?1",
        [cutoff],
    )?;
    let (tx, rx) = sync_channel(QUEUE_CAP);
    let (finished, done) = sync_channel(1);
    let gaps = Arc::new(Mutex::new(HashSet::new()));
    let pending = gaps.clone();
    let handle = std::thread::Builder::new()
        .name("exit-fills-db".into())
        .spawn(move || {
            for event in rx {
                let result = write_event(&conn, &event, &pending);
                if let Err(error) = &result {
                    log::error!("[x] exit fills: write failed: {error}");
                }
                if matches!(event, FillEvent::Fill { .. })
                    || (result.is_ok()
                        && matches!(
                            event,
                            FillEvent::Link { .. }
                                | FillEvent::End { .. }
                                | FillEvent::ForgetCore { .. }
                        ))
                {
                    dirty.store(true, Ordering::Release);
                }
                if let FillEvent::ForgetCore { done, .. } = event {
                    let _ = done.try_send(result.is_ok());
                }
            }
            persist_gaps(&conn, &pending);
            drop(conn);
            let _ = finished.send(());
        })?;
    Ok(Writer {
        gaps,
        sink: FillSink(Arc::new(Mutex::new(Some(tx)))),
        join: Mutex::new(Some((done, handle))),
    })
}

/// Storage owns this barrier independently of the trace writer.
pub fn forget_core(core_uid: u64) -> bool {
    forget_at(&paths::exit_fills_db_path(), core_uid, sink)
}

/// A missing database is already clear. An unavailable writer cannot certify an existing file.
fn forget_at(path: &Path, core_uid: u64, writer: impl FnOnce() -> Option<FillSink>) -> bool {
    if matches!(path.try_exists(), Ok(false)) {
        return true;
    }
    let Some(sink) = writer() else {
        return false;
    };
    let (done, rx) = sync_channel(1);
    sink.send(FillEvent::ForgetCore { core_uid, done });
    rx.recv_timeout(Duration::from_secs(10)) == Ok(true)
}

/// A core still present only in this archive must not have its UID reassigned.
pub fn max_core_uid() -> ReadResult<Option<u64>> {
    read_archive(&paths::exit_fills_db_path(), max_core_uid_on)
}

/// Include unlinked orders, whose core namespace also survives removal.
fn max_core_uid_on(conn: &Connection) -> rusqlite::Result<Option<u64>> {
    conn.query_row("SELECT MAX(core_uid) FROM exit_fill_orders", [], |row| {
        Ok(row
            .get::<_, Option<i64>>(0)?
            .and_then(|uid| u64::try_from(uid).ok()))
    })
}

/// Count each order once, including orphans that Storage can delete.
pub fn orders_by_core() -> ReadResult<HashMap<u64, u64>> {
    read_archive(&paths::exit_fills_db_path(), |conn| {
        let mut stmt = conn.prepare(
            "SELECT core_uid, COUNT(*) FROM exit_fill_orders WHERE core_uid>=0 GROUP BY core_uid",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, i64>(0)? as u64, row.get::<_, i64>(1)? as u64))
        })?;
        rows.collect()
    })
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

/// Look up only the newest incarnation. A closed newer trade rules out all older keys.
pub(crate) fn resume(
    core_uid: u64,
    order_uid: u64,
    identity: &Identity,
) -> ReadResult<Option<Resume>> {
    let candidate = read_archive(&paths::exit_fills_db_path(), |conn| {
        candidate_on(conn, core_uid, order_uid, identity)
    })?;
    confirm_open(candidate, |core, uid| {
        let conn = super::open_reader_with(super::AttachSet::STRATEGIES_ONLY)?;
        report_open(&conn, core, uid)
    })
}

/// A linked incarnation belongs to a live order only while its report row remains open.
fn confirm_open(
    candidate: Option<Resume>,
    check: impl FnOnce(u64, i64) -> ReadResult<bool>,
) -> ReadResult<Option<Resume>> {
    if let Some(saved) = &candidate {
        if let Some(uid) = saved.report_uid {
            if !check(saved.key.core_uid, uid)? {
                return Ok(None);
            }
        }
    }
    Ok(candidate)
}

/// Use the replica's open-row partial index, excluding deleted reports on newer schemas.
fn report_open(conn: &Connection, core_uid: u64, report_uid: i64) -> ReadResult<bool> {
    let cols = super::rep::table_cols_res(conn)?;
    let open = super::report_read::open_row_predicate(&cols).ok_or(ReadFail::NotReady)?;
    if !cols.contains("reportuid") {
        return Err(ReadFail::NotReady);
    }
    let sql = open_sql(&cols, &open);
    conn.query_row(&sql, params![core_uid as i64, report_uid], |r| r.get(0))
        .map_err(|e| read_fail::read_fail("exit fills: open report", e))
}

/// Keep the canonical open predicate intact for the replica's partial index.
fn open_sql(cols: &std::collections::HashSet<String>, open: &str) -> String {
    let live = if cols.contains("deleted") {
        "AND COALESCE(r.deleted,0)=0"
    } else {
        ""
    };
    format!(
        "SELECT EXISTS(SELECT 1 FROM orders_rep r WHERE r.core_uid=?1 AND r.reportuid=?2 AND {open} {live})"
    )
}

/// Fetch one parent and its last committed piece using the two composite primary keys.
const RESUME_SQL: &str =
    "SELECT o.opened_ms, o.coin, o.is_short, o.entry_price, o.entry_qty, o.report_uid,
          COALESCE(f.seq+1, 0), f.leg_id, f.remaining, f.leg_value
         FROM exit_fill_orders o LEFT JOIN exit_fills f USING(core_uid,order_uid,opened_ms)
         WHERE o.core_uid=?1 AND o.order_uid=?2 ORDER BY o.opened_ms DESC, f.seq DESC LIMIT 1";

/// Reject UID reuse before reading or appending any execution history.
fn candidate_on(
    conn: &Connection,
    core_uid: u64,
    order_uid: u64,
    identity: &Identity,
) -> rusqlite::Result<Option<Resume>> {
    conn.query_row(
        RESUME_SQL,
        params![core_uid as i64, order_uid as i64],
        |row| {
            if !identity.matches(
                &row.get::<_, String>(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ) {
                return Ok(None);
            }
            Ok(Some(Resume {
                key: OrderKey {
                    core_uid,
                    order_uid,
                    opened_ms: row.get(0)?,
                },
                report_uid: row.get(5)?,
                next_seq: row.get(6)?,
                leg: match (row.get(7)?, row.get(8)?, row.get(9)?) {
                    (Some(id), Some(remaining), Some(value)) => Some(LegState {
                        id,
                        remaining,
                        value,
                    }),
                    _ => None,
                },
            }))
        },
    )
    .optional()
    .map(Option::flatten)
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
    read().map_err(|error| read_fail::read_fail_at(CTX, path, error))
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
    let settled = if has_settlement(conn)? {
        "f.settled"
    } else {
        "1"
    };
    let (first, complete) = if has_sequence_metadata(conn)? {
        ("o.first_seq", "AND o.gapped=0")
    } else {
        ("0", "")
    };
    let pending = WRITER
        .get()
        .and_then(Option::as_ref)
        .map(|writer| {
            writer
                .gaps
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        })
        .unwrap_or_default();
    let mut broken = HashSet::new();
    let mut unfinished = HashSet::new();
    for chunk in ids.chunks(256) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT o.report_uid, f.seq, f.t_ms, f.qty, f.price, {first}, o.order_uid, o.opened_ms, {settled}
             FROM exit_fill_orders o JOIN exit_fills f USING (core_uid, order_uid, opened_ms)
             WHERE o.core_uid=? AND o.report_uid<>0 AND o.report_uid IN ({placeholders}) {complete}
             ORDER BY o.report_uid, f.seq"
        );
        let mut stmt = conn.prepare_cached(&sql)?;
        let mut rows = stmt.query(params_from_iter(
            std::iter::once(core_uid as i64).chain(chunk.iter().copied()),
        ))?;
        while let Some(row) = rows.next()? {
            let uid = row.get(0)?;
            let seq: u32 = row.get(1)?;
            // The final sequence decides. Persisting a partial as unsettled first
            // also protects a restart after a disk failure lasting through shutdown.
            if row.get::<_, bool>(8)? {
                unfinished.remove(&uid);
            } else {
                unfinished.insert(uid);
            }
            let series = out.entry(uid).or_default();
            if row.get::<_, u32>(5)?.checked_add(series.len() as u32) != Some(seq)
                || (!pending.is_empty()
                    && pending.contains(&OrderKey {
                        core_uid,
                        order_uid: row.get::<_, i64>(6)? as u64,
                        opened_ms: row.get(7)?,
                    }))
            {
                broken.insert(uid);
            }
            series.push(StoredFill {
                seq,
                t_ms: row.get(2)?,
                qty: row.get(3)?,
                price: row.get(4)?,
            });
        }
    }
    for uid in broken.into_iter().chain(unfinished) {
        out.remove(&uid);
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
