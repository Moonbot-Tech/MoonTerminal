//! Typed replica of the Orders report database (`moonproto::Event::Report`) in
//! the `orders_rep` table.
//!
//! The core supplies an append-only schema through `ReportEvent::Schema`.
//! Column names are stored lowercase to match the legacy names consumed by the
//! Report panel; SQLite itself is case-insensitive. The replication key is
//! `(core_uid, newrecid)`. The legacy `closed_sell_reports` table uses a different
//! `db_id`, is read-only, and is purged per core after the first complete typed sync.
//!
//! A core resumes from a durable checkpoint — `{epoch, next_from_rec_id}` — held in `app_meta`
//! under `rep_epoch_{core_uid}` / `rep_next_{core_uid}`. The checkpoint is written ONLY by the
//! transaction that applies an alive map, never by `SyncComplete`: catch-up advances by
//! `newRecID` and therefore cannot observe a soft-delete, restore, or retention removal of an
//! older row that happened while the terminal was offline. The alive map is what repairs that,
//! so a checkpoint stored before it would record the repair as done. Open rows below the
//! checkpoint are reconciled separately through `check_open_rows`.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};

use moonproto::{
    MoonReports, ReportAliveMapComplete, ReportRow as RepRow, ReportRowsDeleted, ReportSchema,
    ReportSyncCheckpoint, ReportSyncComplete, ReportSyncPage, ReportValue,
};
use rusqlite::Connection;
use rusqlite::types::Value;

pub(crate) mod core_offset;

#[cfg(test)]
mod tests;

pub(super) const TABLE: &str = "orders_rep";

/// The ONE ranged visibility update. Both visibility paths use this exact text so they share one
/// `prepare_cached` entry on the writer connection.
fn set_deleted_range_sql() -> String {
    format!("UPDATE {TABLE} SET deleted=?1 WHERE core_uid=?2 AND newrecid BETWEEN ?3 AND ?4")
}

/// Report field whose non-zero value hides a row from the default Report and Analytics filters.
const DELETED_COL: &str = "deleted";

/// Where an upserted row came from, which decides how an ABSENT `deleted` field is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RowSource {
    /// A live `RowUpsert`: partial by nature, and a missing `deleted` means the row is alive.
    Live,
    /// A catch-up page row: carries the core's whole column set.
    CatchUpPage,
}

/// Where a core's report replication starts when a feed connects.
///
/// The states stay separate because a replica with rows but no checkpoint must resume without a
/// full-history download, while `sync_from` requires an epoch-bearing checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReportStart {
    /// No local rows: request the core's full retained history.
    Fresh,
    /// Local rows but no stored epoch: resume after the catch-up frontier until an alive map
    /// commits the first epoch-bearing checkpoint.
    Resume(i64),
    /// A checkpoint committed together with an applied alive map.
    Checkpoint(ReportSyncCheckpoint),
}

/// Message for the SQLite writer, the sole owner of the write connection.
pub enum DbMsg {
    /// Confirm writes accepted before a core move rebuilds its final report.
    Flush(SyncSender<()>),
    /// Append-only core replica schema used to create or extend columns.
    Schema {
        core_uid: u64,
        schema: Arc<ReportSchema>,
    },
    /// Idempotently upsert a live typed row by `(core_uid, newrecid)`.
    Upsert {
        core_uid: u64,
        core_name: String,
        row: RepRow,
    },
    Delete {
        core_uid: u64,
        rec_id: i64,
    },
    /// One core's clock offset was measured and must become durable.
    ///
    /// Everything this adoption implies happens in ONE writer transaction, because the three
    /// facts are one fact: the segment lands in `core_time_offset`, the `axis_gen` counter moves
    /// so every cache keyed on the axis knows it is stale, and this core's already-valued rows are
    /// staged for re-reconciliation. Committing the segment without the invalidation would leave
    /// the report reading a NEW axis while the money beside it was still converted on the old one.
    CoreTimeOffset {
        core_uid: u64,
        /// Seconds east of UTC on the core's own clock.
        offset_secs: i32,
        /// True-UTC instant of the observation that adopted it, in milliseconds.
        observed_at_utc: i64,
        /// Which measurement produced it, stored verbatim for diagnosis.
        source: String,
    },
    /// Bulk soft-delete or restore broadcast by the core: set the `deleted` flag on every
    /// replica row of this core whose `newrecid` is in one of the ranges or the singles.
    ///
    /// Distinct from [`DbMsg::Delete`], which hard-removes one row — this only flips the flag
    /// the Report and Analytics filters read, so `deleted = false` restores the rows rather
    /// than dropping them.
    SetDeleted {
        core_uid: u64,
        change: ReportRowsDeleted,
    },
    /// Catch-up page under the report-replication flow-control contract.
    ///
    /// The writer applies rows and sends `page_applied` AFTER committing the
    /// transaction. Until then, the library requests no next page, keeping one
    /// page in flight and providing backpressure by design.
    Page {
        core_uid: u64,
        core_name: String,
        page: Arc<ReportSyncPage>,
        ack: MoonReports,
    },
    /// Complete catch-up after the final-page acknowledgement and purge legacy rows.
    ///
    /// This does NOT advance the replication start state: the alive map that follows does,
    /// together with the visibility it repairs.
    SyncComplete {
        core_uid: u64,
        done: ReportSyncComplete,
    },
    /// Authoritative row visibility for `newrecid = 1..=covered_up_to`, committed in the same
    /// transaction as the durable checkpoint of the catch-up it answers.
    ///
    /// A clear bit means the row is soft-deleted OR physically absent on the core (retention).
    /// Both hide the local row rather than dropping it, so a later restore or upsert revives it.
    /// The library overlays live `RowUpsert`/`RowDelete`/`RowsDeleted` onto the bitmap before
    /// emitting completion, and anything arriving afterwards sits behind this message in the same
    /// FIFO — so the sole writer needs no race-recovery layer of its own.
    AliveMap {
        core_uid: u64,
        map: ReportAliveMapComplete,
        /// Taken from the `ReportSyncComplete` this map answers, never from the map itself.
        checkpoint: ReportSyncCheckpoint,
    },
    /// The core serves another report database: wipe this core's replica and sync it from zero.
    ///
    /// Carries the reports handle for the same reason [`DbMsg::Page`] carries `ack`: only the
    /// writer knows the wipe committed, so it re-issues the fresh sync itself once it has.
    ReplicaRecreated {
        core_uid: u64,
        reports: MoonReports,
    },
    /// Register this core's open rows with the core for re-checking, read from the replica NOW.
    ///
    /// A trade closes by an update to its existing `newrecid`, which catch-up never revisits: it
    /// resumes above the cursor. A close lost while the link was down is therefore repaired only
    /// by `check_open_rows`, and only for the ids that set holds — so the set must be the
    /// replica's current open rows. A snapshot taken when the database opened cannot hold a trade
    /// opened later in the session, and that is exactly the trade a reconnect loses. Routed
    /// through the writer so the set reflects every event queued before it; the reports handle
    /// rides along for the same reason [`DbMsg::ReplicaRecreated`] carries one — the request goes
    /// out only after this batch commits.
    RecheckOpenRows {
        core_uid: u64,
        /// The completed page this request continues below; `None` starts a new walk at the
        /// newest open row. A continuation is honoured only while that page is still the one the
        /// writer last registered for the core — see [`OpenRowsWalk`].
        after: Option<Arc<[i64]>>,
        reports: MoonReports,
    },
    /// The user deleted this core's report data (Settings → Storage).
    ///
    /// Wipes the core's replica rows, legacy rows and start state in one transaction. `resync`
    /// carries the live reports handle when the core is connected: the writer then re-declares the
    /// full-history download itself after commit, like [`DbMsg::ReplicaRecreated`], so the wipe
    /// and the new download cannot interleave. `None` leaves the core fresh for its next
    /// connection. `forget` also drops what describes the core rather than its report — the clock
    /// offset segments and the completed-sync marker — for a core that is gone for good.
    ForgetCore {
        core_uid: u64,
        resync: Option<MoonReports>,
        forget: bool,
        /// Answered `true` once the wipe committed; dropped unanswered when the batch failed.
        done: SyncSender<bool>,
    },
    /// Acknowledge valuation outbox rows after their derived values committed.
    ///
    /// This internal message returns through the sole report writer so the valuation worker never
    /// opens a second write connection to `reports.sqlite`.
    ValuationAck {
        /// Highest contiguous outbox sequence safely reflected in `valuation.sqlite`.
        through_seq: i64,
    },
}

/// Value exposed to the feed thread as `ReportTx`: a writer channel and per-core start states.
///
/// The writer computes the start states when opening the database, and each feed takes
/// its own when starting sync. A single shared sender lets all feeds close admission at the
/// first missed event. The writer can finish the accepted prefix but never commit past the gap.
#[derive(Clone)]
pub struct ReportSink {
    pub(super) tx: Arc<Mutex<Option<SyncSender<DbMsg>>>>,
    pub(super) starts: Arc<Mutex<HashMap<u64, ReportStart>>>,
    /// Initialization latch that tells feeds whether their checkpoints exist yet.
    pub(in crate::db) init: Arc<super::report_writer::WriterInit>,
}

impl ReportSink {
    /// Never wait for disk or queue space in the loop that handles trading commands.
    pub fn send(&self, msg: DbMsg) {
        let mut channel = self.tx.lock().unwrap_or_else(|p| p.into_inner());
        let Some(tx) = channel.as_ref() else { return };
        if let Err(error) = tx.try_send(msg) {
            *channel = None;
            drop(channel);
            log::error!("reports: recording stopped at the first unqueued event: {error}");
            super::report_recovery::writer_stopped();
        }
    }

    /// Wait on a worker thread only. A full queue or a lost writer cannot
    /// certify the copy, and a successful fence says nothing about packets
    /// the feed never received.
    pub fn flush(&self, timeout: std::time::Duration) -> bool {
        let (done, answer) = std::sync::mpsc::sync_channel(1);
        let queued = self
            .tx
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .is_some_and(|tx| tx.try_send(DbMsg::Flush(done)).is_ok());
        queued
            && answer.recv_timeout(timeout).is_ok()
            && self.tx.lock().unwrap_or_else(|p| p.into_inner()).is_some()
    }

    /// Where this core's replication starts, or `None` while the writer has not got that far.
    ///
    /// Never blocks. The writer computes the start states when it opens the replica, which waits
    /// for the startup integrity check — minutes on a large file. A feed that has no answer yet
    /// keeps running its core and asks again when [`Self::wake_when_started`] wakes it; before
    /// #1190 it waited here, and the whole core stood still for as long as the check ran.
    ///
    /// Once the writer is through, a core absent from the map has no local rows, and a poisoned
    /// lock has no trustworthy answer; both resolve to [`ReportStart::Fresh`], a full re-sync,
    /// rather than to a guessed position. A writer that failed to start answers the same way.
    pub(crate) fn try_start(&self, core_uid: u64) -> Option<ReportStart> {
        if !self.is_started() {
            return None;
        }
        Some(
            self.starts
                .lock()
                .ok()
                .and_then(|m| m.get(&core_uid).copied())
                .unwrap_or(ReportStart::Fresh),
        )
    }

    /// Whether the writer is through its initialization — with the replica open, or having
    /// failed to open it. Never blocks.
    pub(crate) fn is_started(&self) -> bool {
        self.init.is_done()
    }

    /// Have `wake` called once [`Self::try_start`] can answer — at once when it already can.
    pub(crate) fn wake_when_started(&self, wake: impl FnOnce() + Send + 'static) {
        self.init.wake_when_done(wake);
    }
}

/// Typed-replica state owned by the writer thread.
#[derive(Clone)]
pub(super) struct RepState {
    /// Per-core schema mapping field indexes to names for row conversion.
    schemas: HashMap<u64, Arc<ReportSchema>>,
    /// Cache of lowercase table-column names to avoid PRAGMA calls for every row.
    cols: HashSet<String>,
    starts: Arc<Mutex<HashMap<u64, ReportStart>>>,
    /// Whether the read-only legacy table still exists; completed typed syncs
    /// progressively purge it by core.
    pub(super) legacy_exists: bool,
    /// Cores with a persisted completed-sync marker (`rep_synced_*=1`).
    /// Initialization uses this set to purge legacy rows left by terminal versions
    /// that still wrote close-SQL reports; protocol v4 has no such write path.
    pub(super) synced: HashSet<u64>,
    /// The legacy table was dropped, so the writer must VACUUM after committing
    /// the batch; VACUUM is forbidden inside the transaction, and without it the
    /// database retains the dropped table's allocated space.
    pub(super) vacuum_pending: bool,
    /// Whether every replica index is guaranteed to exist, avoiding CREATE calls
    /// for every core schema.
    indexes_done: bool,
    /// Cores whose data the user deleted while connected, waiting for the re-download this writer
    /// declared: `None` until the declaration returned its `sync_id`.
    ///
    /// Until that download's first page arrives, every other page of the core is acknowledged but
    /// not applied, and every alive map is skipped. The catch-up the delete replaced may still
    /// have a page — or, right after its completion, an alive map — in flight, and applying either
    /// after the wipe would put back rows the user removed, a frontier from the dead download, or
    /// its high checkpoint (see [`apply_forget_core`]).
    awaiting_resync: HashMap<u64, Option<u64>>,
}

/// Every index the replica's read paths need, as [`RepIndex`] entries.
///
/// ONE list, so "which indexes exist" has a single answer: [`ensure_indexes`] creates each
/// entry whose columns the replica already has, its guard is derived from those same columns,
/// and the index test iterates this table instead of repeating the names.
///
/// - `idx_rep_closedate` — the Report window's default period filter, like the legacy
///   `idx_csr_closedate`.
/// - `idx_rep_core_close` — period AND core filter TOGETHER. Analytics and the Report window
///   both narrow by `core_uid IN (...)` plus a `closedate` range, and neither other index can
///   serve that pair: without this one the planner falls back to a `core_uid`-leading index
///   (`idx_rep_strat` on the real replica, the primary key on a small one) and then reads the
///   whole history of every selected core out of the table just to test `closedate` row by
///   row. Measured on a 458 MB replica (529 862 rows, 19 cores) with 13 cores selected and the
///   period "today": every Analytics statement cost 0.7-1.0 s REGARDLESS of the period — one
///   day cost exactly as much as all history — and one Summary load ran ~10 s; with this index
///   the same load is ~50 ms. The trailing `closedate` is the whole point: it keeps the period
///   range inside the index, so a core's off-period rows are never touched.
///
///   The 2026-07-17 index audit deferred exactly this index as "not hurting yet", over the
///   writer paying for it on every catch-up row. Re-measured on disk under WAL in the shape
///   `apply_upsert` writes (52 columns, batches of 512): 100 000 upserts cost 1.44 s without
///   it and 1.79 s with it when close dates grow with time, as a catch-up stream's do (+63% in
///   the worst case of dates arriving unsorted). That is a one-off second per 100k caught-up
///   rows, against ten seconds on every filter change.
/// - `idx_rep_strat` — strategy-version analytics (`strat_db`): select one strategy's trades
///   and range-join `buydate` against the version's `valid_from` and `valid_to`.
/// - `idx_rep_strategy_close` — strategy-scoped Analytics reads: select one strategy on one core
///   and apply the visible `closedate` period inside the same index search.
/// - `idx_rep_open` — open trades: a partial index holding only rows that are not closed, so
///   Report and chart reads of open positions seek O(open) rows instead of scanning the table.
///   The writer pays only for open rows, which stay a tiny fraction of the history.
/// - `idx_rep_coin_close` — one coin's trades: chart history, exact-coin lists and the
///   exact/prefix ticker filter seek by coin and keep the period inside the index. The one
///   full-width addition the writer pays for on every row.
pub(super) const REP_INDEXES: &[RepIndex] = &[
    RepIndex::plain("idx_rep_closedate", &["closedate"], "closedate"),
    RepIndex::plain(
        "idx_rep_core_close",
        &["core_uid", "closedate"],
        "core_uid, closedate",
    ),
    RepIndex::plain(
        "idx_rep_strat",
        &["core_uid", "strategyid", "buydate"],
        "core_uid, strategyid, buydate",
    ),
    RepIndex::plain(
        "idx_rep_strategy_close",
        &["core_uid", "strategyid", "closedate"],
        "core_uid, strategyid, closedate",
    ),
    RepIndex {
        name: "idx_rep_open",
        needs: &["core_uid", "buydate", "closedate"],
        key_sql: "core_uid, buydate",
        where_sql: Some(OPEN_ROW_WHERE),
    },
    RepIndex::plain(
        "idx_rep_coin_close",
        &["coin", "closedate"],
        "coin COLLATE NOCASE, closedate",
    ),
    // The explicit positive-entry predicate confines this index to the handoff read, keeping
    // other report queries' existing equal-date traversal order unchanged.
    RepIndex {
        name: "idx_rep_coin_entry",
        needs: &["core_uid", "coin", "buydate"],
        key_sql: "core_uid, coin COLLATE NOCASE, buydate",
        where_sql: Some("buydate > 0"),
    },
    RepIndex::plain(
        "idx_rep_coin_close_record",
        &["coin", "closedate", "newrecid"],
        "coin COLLATE NOCASE, closedate, COALESCE(NULLIF(newrecid, 0), 0, 0)",
    ),
    RepIndex::plain(
        "idx_rep_coin_close_record_id",
        &["coin", "closedate", "newrecid", "id"],
        "coin COLLATE NOCASE, closedate, COALESCE(NULLIF(newrecid, 0), id, 0)",
    ),
];

/// The open-rows index's `WHERE`: `NOT` of [`super::report_read::closed_test_sql`] over the
/// bare column, spelled as a literal so it can live in a const table.
pub(super) const OPEN_ROW_WHERE: &str =
    "NOT (typeof(closedate) IN ('integer','real') AND closedate > 0)";

/// One replica index: its name, the columns it waits for, its key and an optional partial filter.
pub(super) struct RepIndex {
    /// Index name.
    pub(super) name: &'static str,
    /// Columns that must exist before the index can be created.
    pub(super) needs: &'static [&'static str],
    /// The indexed key list, as written inside `ON table(...)`.
    pub(super) key_sql: &'static str,
    /// The partial-index filter, if any.
    pub(super) where_sql: Option<&'static str>,
}

impl RepIndex {
    /// A full (non-partial) index.
    const fn plain(
        name: &'static str,
        needs: &'static [&'static str],
        key_sql: &'static str,
    ) -> Self {
        Self {
            name,
            needs,
            key_sql,
            where_sql: None,
        }
    }
}

/// Create every [`REP_INDEXES`] entry whose columns the replica already has.
///
/// Columns arrive from the core schema at unpredictable times, so check both at
/// startup, when an old database may already have them, and after every schema.
/// Creating an index only after a successful ALTER lost it PERMANENTLY when its
/// column predated the index code or CREATE failed once. Returns `true` once all
/// indexes definitely exist and no further calls are needed; a failing CREATE
/// propagates, because a replica that cannot be indexed is a reason to refuse the
/// writer rather than to run without indexes.
///
/// On an existing replica the first pass is a one-off full-table read per missing index, and it
/// happens on the writer thread while the first window is already available. Measured at 0.4 s
/// over 529 862 rows (458 MB) with `idx_rep_core_close` the only one missing; a cold or bigger
/// replica costs more. Nothing else reports that pause, so time the pass and log it when it
/// actually cost something: a one-off delay with no line in the log is indistinguishable from a
/// hang.
///
/// The first start on an existing large replica builds `idx_rep_coin_close` / `idx_rep_open` once
/// (`IF NOT EXISTS` makes later starts no-ops) and holds the write lock meanwhile, so each slow
/// build is also logged by name.
fn ensure_indexes(conn: &Connection, cols: &HashSet<String>) -> rusqlite::Result<bool> {
    let started = std::time::Instant::now();
    let mut done = true;
    for index in REP_INDEXES {
        // A column the core schema has not sent yet: the index waits for a later schema rather
        // than being created without it, and `done` stays false so the caller keeps retrying.
        if !index.needs.iter().all(|c| cols.contains(*c)) {
            done = false;
            continue;
        }
        // Every piece is a literal above, never data, so the interpolation is safe.
        let mut sql = format!(
            "CREATE INDEX IF NOT EXISTS {} ON {TABLE}({})",
            index.name, index.key_sql
        );
        if let Some(w) = index.where_sql {
            sql.push_str(" WHERE ");
            sql.push_str(w);
        }
        let index_started = std::time::Instant::now();
        conn.execute(&sql, [])?;
        let index_took = index_started.elapsed();
        if index_took >= std::time::Duration::from_millis(200) {
            log::info!(
                "reports(rep): replica index {} built in {index_took:?} (one-off)",
                index.name
            );
        }
    }
    let took = started.elapsed();
    if took >= std::time::Duration::from_millis(200) {
        log::info!("reports(rep): replica indexes built in {took:?} (one-off)");
    }
    Ok(done)
}

/// Initialize the replica table and per-core start states.
///
/// Table-creation, required-schema, and core-scan setup errors return `Err`.
/// In particular, an unreadable column schema makes the caller disable the
/// writer for this session rather than acknowledge incompletely written pages.
pub(super) fn init(
    conn: &Connection,
    starts: Arc<Mutex<HashMap<u64, ReportStart>>>,
) -> rusqlite::Result<RepState> {
    conn.execute(
        &format!(
            "CREATE TABLE IF NOT EXISTS {TABLE} (core_uid INTEGER NOT NULL, \
             core_name TEXT NOT NULL, newrecid INTEGER NOT NULL, \
             PRIMARY KEY (core_uid, newrecid))"
        ),
        [],
    )?;
    // Fatal on purpose: this cache decides which fields every incoming page may
    // write. Continuing with an empty cache would omit fields while still ACKing
    // the page, and ACKed pages are not sent again.
    //
    // `spawn_writer` therefore disables report recording for this session and
    // logs the failure. The server-side cursor remains unchanged, so restarting
    // with a readable replica can resync the page instead of losing its fields.
    let cols = table_cols_for_init(conn)?;
    {
        let mut map = starts.lock().unwrap_or_else(|e| e.into_inner());
        map.clear();
        let mut stmt = conn.prepare(&format!("SELECT DISTINCT core_uid FROM {TABLE}"))?;
        let uids: Vec<i64> = stmt.query_map([], |r| r.get(0))?.flatten().collect();
        for uid in uids {
            let start = startup_start(conn, uid);
            // A replica written before the frontier existed resumes at its local maximum, as it
            // always did. Pin that as its frontier NOW: live rows from this session would
            // otherwise raise the maximum, and an interruption before the first page would resume
            // above them. Best effort: failing it costs only that protection, never the writer.
            if let ReportStart::Resume(from) = start {
                if load_frontier(conn, uid as u64).is_none() {
                    if let Err(error) = record_frontier(conn, uid as u64, from - 1) {
                        log::warn!(
                            "отчёты(rep): ядро {uid} — рубеж догрузки не закреплён: {error}"
                        );
                    }
                }
            }
            map.insert(uid as u64, start);
        }
    }
    let legacy_exists = table_exists(conn, "closed_sell_reports")?;
    // Load already synchronized cores from metadata persisted across restarts.
    let mut synced: HashSet<u64> = HashSet::new();
    if let Ok(mut stmt) =
        conn.prepare("SELECT key FROM app_meta WHERE key LIKE 'rep_synced_%' AND value='1'")
    {
        if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
            synced.extend(rows.flatten().filter_map(|k| {
                k.strip_prefix("rep_synced_")
                    .and_then(|s| s.parse::<u64>().ok())
            }));
        }
    }
    let indexes_done = ensure_indexes(conn, &cols)?;
    let mut st = RepState {
        schemas: HashMap::new(),
        cols,
        starts,
        legacy_exists,
        synced,
        vacuum_pending: false,
        indexes_done,
        awaiting_resync: HashMap::new(),
    };
    // Purge rows left after SyncComplete by older terminal versions that still
    // consumed the legacy close-SQL stream; otherwise the merged reader sees duplicates.
    purge_legacy_at_init(conn, &mut st)?;
    Ok(st)
}

/// Remove every synced core's legacy rows and recount the table once after the whole batch.
fn purge_legacy_at_init(conn: &Connection, st: &mut RepState) -> rusqlite::Result<()> {
    if !st.legacy_exists {
        return Ok(());
    }
    for uid in st.synced.clone() {
        delete_legacy_core(conn, uid)?;
    }
    drop_legacy_if_empty(conn, st)
}

/// Purge one core's legacy rows and permanently drop the empty legacy table.
///
/// The `legacy_dropped` marker prevents `init_db` from recreating it. Live completion checks
/// after each core; initialization uses [`purge_legacy_at_init`] to avoid repeated full counts.
fn purge_legacy(conn: &Connection, st: &mut RepState, core_uid: u64) -> rusqlite::Result<()> {
    if !st.legacy_exists {
        return Ok(());
    }
    delete_legacy_core(conn, core_uid)?;
    drop_legacy_if_empty(conn, st)
}

/// Delete one core's rows without inspecting the rest of the legacy table.
fn delete_legacy_core(conn: &Connection, core_uid: u64) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM closed_sell_reports WHERE core_uid=?1",
        [core_uid as i64],
    )?;
    Ok(())
}

/// Drop the legacy table and record its migration only when no rows remain.
fn drop_legacy_if_empty(conn: &Connection, st: &mut RepState) -> rusqlite::Result<()> {
    let left: i64 = conn.query_row("SELECT COUNT(*) FROM closed_sell_reports", [], |r| r.get(0))?;
    if left == 0 {
        conn.execute("DROP TABLE closed_sell_reports", [])?;
        st.legacy_exists = false;
        st.vacuum_pending = true;
        meta_set_i64(conn, "legacy_dropped", 1)?;
        log::info!(
            "отчёты(rep): легаси-таблица closed_sell_reports снесена — все ядра на typed-реплике"
        );
    }
    Ok(())
}

/// Whether a lowercase key is a safe SQLite identifier (guards against injection
/// where the name is interpolated into `ALTER TABLE` without quoting):
/// `[a-z_][a-z0-9_]*`.
fn valid_ident(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty()
        && (b[0] == b'_' || b[0].is_ascii_lowercase())
        && b.iter()
            .all(|&c| c == b'_' || c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// Extend the table with columns missing from the append-only core schema.
///
/// Names are lowercase. `sql_spec` comes from the authenticated core with the same
/// trust as moonproto's own `sqlite_add_column_sql`; the name is additionally
/// validated as an identifier.
pub(super) fn apply_schema(
    conn: &Connection,
    st: &mut RepState,
    core_uid: u64,
    schema: Arc<ReportSchema>,
) -> rusqlite::Result<()> {
    let columns = schema
        .fields()
        .iter()
        .map(|f| (f.name.as_str(), f.sql_spec.as_str()));
    add_columns(conn, st, core_uid, columns)?;
    st.schemas.insert(core_uid, schema);
    Ok(())
}

/// Add the announced columns the replica lacks, then the indexes they complete.
///
/// Apart from [`apply_schema`] because moonproto builds a `ReportSchema` only from the wire: a
/// test replica takes its columns through here instead of a hand-written table, so it cannot hold
/// a column no core announces.
///
/// Args:
///     columns: `(name, sql_spec)` of every announced field, in the core's spelling.
pub(super) fn add_columns<'a>(
    conn: &Connection,
    st: &mut RepState,
    core_uid: u64,
    columns: impl Iterator<Item = (&'a str, &'a str)>,
) -> rusqlite::Result<()> {
    for (announced, sql_spec) in columns {
        let name = announced.to_ascii_lowercase();
        if name == "newrecid" || st.cols.contains(&name) {
            continue;
        }
        if !valid_ident(&name) {
            log::warn!("reports(rep): rejecting invalid schema identifier '{announced}'");
            return Err(rusqlite::Error::InvalidParameterName(name));
        }
        conn.execute(
            &format!("ALTER TABLE {TABLE} ADD COLUMN \"{name}\" {sql_spec}"),
            [],
        )?;
        log::info!("reports(rep): added column '{name}' {sql_spec} for core schema {core_uid}");
        st.cols.insert(name);
    }
    // Index columns arrive automatically from the core schema, so finish creating
    // indexes here once columns definitely exist. IF NOT EXISTS makes repeats cheap.
    if !st.indexes_done {
        st.indexes_done = ensure_indexes(conn, &st.cols)?;
    }
    Ok(())
}

/// Build the idempotent upsert for one row, naming ONLY the columns that row actually carries.
///
/// Pure and separated from [`apply_upsert`] so the replica's write shape can be asserted
/// directly: naming every KNOWN column instead would make a partial live update NULL out
/// values an earlier catch-up page had already filled.
///
/// Args:
///     names: Column names present in this row, already lowercased and validated.
///
/// Returns:
///     The `INSERT ... ON CONFLICT(core_uid, newrecid) DO UPDATE SET ...` statement.
pub(super) fn upsert_sql(names: &[String]) -> String {
    let mut cols_sql = String::from("core_uid, core_name, newrecid");
    let mut ph = String::from("?, ?, ?");
    let mut set_sql = String::from("core_name=excluded.core_name");
    for n in names {
        cols_sql.push_str(&format!(", \"{n}\""));
        ph.push_str(", ?");
        set_sql.push_str(&format!(", \"{n}\"=excluded.\"{n}\""));
    }
    format!(
        "INSERT INTO {TABLE} ({cols_sql}) VALUES ({ph}) \
         ON CONFLICT(core_uid, newrecid) DO UPDATE SET {set_sql}"
    )
}

/// Idempotently upsert a row by `(core_uid, newrecid)`.
///
/// Write only fields present in the row because live updates may be partial;
/// preserve all other values.
///
/// [`RowSource::Live`] additionally treats an ABSENT `deleted` field as "alive": that is how
/// moonproto itself reads a live row when it overlays one onto an in-flight alive map
/// (`state/report.rs`, `unwrap_or(0) == 0`). Preserving the stored flag instead would leave a row
/// the alive map hid hidden forever, since the core has no reason to resend a field that did not
/// change — and the map's own contract is that a hidden row can be revived. Page rows carry the
/// whole column set, so [`RowSource::CatchUpPage`] keeps the plain preserve-what-is-absent rule.
pub(super) fn apply_upsert(
    conn: &Connection,
    st: &RepState,
    core_uid: u64,
    core_name: &str,
    row: &RepRow,
    source: RowSource,
) -> rusqlite::Result<()> {
    let Some(schema) = st.schemas.get(&core_uid) else {
        log::warn!(
            "reports(rep): rejecting rec_id={} for core {core_uid} before its schema",
            row.rec_id
        );
        return Err(rusqlite::Error::InvalidQuery);
    };
    let mut names: Vec<String> = Vec::with_capacity(row.fields.len());
    let mut vals: Vec<Value> = Vec::with_capacity(row.fields.len());
    let mut carries_deleted = false;
    for fv in &row.fields {
        let Some(f) = schema.field(fv.field_index) else {
            continue;
        };
        let name = f.name.to_ascii_lowercase();
        if name == "newrecid" || !st.cols.contains(&name) {
            continue;
        }
        vals.push(match &fv.value {
            ReportValue::Integer(i) => Value::Integer(*i),
            ReportValue::Float(x) => Value::Real(*x),
            ReportValue::Text(s) => Value::Text(s.clone()),
        });
        carries_deleted |= name == DELETED_COL;
        names.push(name);
    }
    if source == RowSource::Live && !carries_deleted && st.cols.contains(DELETED_COL) {
        vals.push(Value::Integer(0));
        names.push(DELETED_COL.to_owned());
    }
    let sql = upsert_sql(&names);
    let uid = core_uid as i64;
    let mut params: Vec<&dyn rusqlite::types::ToSql> = Vec::with_capacity(vals.len() + 3);
    params.push(&uid);
    params.push(&core_name);
    params.push(&row.rec_id);
    for v in &vals {
        params.push(v);
    }
    // Catch-up batches have a stable field set, so `prepare_cached` can reuse the
    // same SQL. Compiling it per row would bottleneck the writer and let the queue grow to OOM.
    let mut stmt = conn.prepare_cached(&sql)?;
    stmt.execute(params.as_slice())?;
    Ok(())
}

pub(super) fn apply_delete(conn: &Connection, core_uid: u64, rec_id: i64) -> rusqlite::Result<()> {
    conn.execute(
        &format!("DELETE FROM {TABLE} WHERE core_uid=?1 AND newrecid=?2"),
        rusqlite::params![core_uid as i64, rec_id],
    )?;
    Ok(())
}

/// Apply a core-broadcast bulk soft-delete/restore ([`moonproto::ReportEvent::RowsDeleted`]):
/// set the `deleted` flag to the operation's value on every replica row of this core whose
/// `newrecid` is in one of the inclusive ranges or the singles list.
///
/// Guarded on the `deleted` column existing in the schema cache, mirroring the read side's
/// `has("deleted")`: moonproto broadcasts `RowsDeleted` without a schema gate and treats the
/// field as possibly-absent, so a core whose report schema omits `deleted` is a clean no-op
/// here instead of a "no such column" error per event. Ranges and singles run as separate
/// statements, but the caller invokes this inside the writer's batch transaction (see the
/// writer loop in `db::mod`), so the whole operation commits atomically with the rest of the
/// batch. Each `UPDATE` shape is `prepare_cached` and reused across its loop, as in
/// [`apply_upsert`].
pub(super) fn apply_set_deleted(
    conn: &Connection,
    st: &RepState,
    core_uid: u64,
    change: &ReportRowsDeleted,
) -> rusqlite::Result<()> {
    if change.is_empty() || !st.cols.contains(DELETED_COL) {
        return Ok(());
    }
    // A tagged broadcast (MoonBot 7.74 F6+) belongs to one report database: applied to a replica
    // of another, its ids would flip unrelated rows. Untagged (`0`) and pre-checkpoint replicas
    // keep the old behaviour.
    if change.epoch != 0
        && load_checkpoint(conn, core_uid).is_some_and(|cp| cp.epoch != change.epoch)
    {
        log::warn!(
            "отчёты(rep): ядро {core_uid}: эхо скрытия/восстановления epoch={} не для этой базы — пропущено",
            change.epoch
        );
        return Ok(());
    }
    // `deleted` is stored as 0/1, matching the `COALESCE(deleted, 0)` the read filters use.
    let flag = i64::from(change.deleted);
    let uid = core_uid as i64;
    {
        let mut stmt = conn.prepare_cached(&set_deleted_range_sql())?;
        for range in change.ranges.iter() {
            stmt.execute(rusqlite::params![
                flag,
                uid,
                range.from_rec_id,
                range.to_rec_id
            ])?;
        }
    }
    {
        let mut stmt = conn.prepare_cached(&format!(
            "UPDATE {TABLE} SET deleted=?1 WHERE core_uid=?2 AND newrecid=?3"
        ))?;
        for &rec_id in change.singles.iter() {
            stmt.execute(rusqlite::params![flag, uid, rec_id])?;
        }
    }
    Ok(())
}

/// Drop one core's replica rows and its durable checkpoint, and record frontier 0.
///
/// Frontier 0, not no frontier: rows can land again before the next catch-up's first page — a
/// live row in the same writer batch, before the in-memory start turned fresh — and without a
/// frontier the next start would read them as an old replica and resume above them.
///
/// The ONE reset used by both recreation signals — the `database_recreated` page and the alive
/// map's [`moonproto::ReportAliveMapOutcome::DatabaseRecreated`]. Splitting them would leave the
/// page path clearing rows while the checkpoint survived, and the next start would then resume
/// with a stale epoch, wipe the partly rebuilt replica again, and re-download everything on a
/// loop. `rep_synced_{uid}` is deliberately kept: it only gates the legacy purge, which is a
/// property of this terminal's migration, not of the core's database identity.
fn reset_replica(conn: &Connection, core_uid: u64) -> rusqlite::Result<()> {
    conn.execute(
        &format!("DELETE FROM {TABLE} WHERE core_uid=?1"),
        [core_uid as i64],
    )?;
    clear_checkpoint(conn, core_uid)?;
    meta_set_i64(conn, &frontier_key(core_uid), 0)
}

/// Publish the in-memory half of a committed [`reset_replica`].
///
/// Both recreation signals — the page and the alive map — publish through here, so neither can
/// leave the other's in-memory state behind. The open-row set needs no reset of its own: it is
/// read from the table on every [`DbMsg::RecheckOpenRows`], and the wipe emptied the table.
pub(super) fn commit_replica_reset(st: &RepState, core_uid: u64) {
    if let Ok(mut m) = st.starts.lock() {
        m.insert(core_uid, ReportStart::Fresh);
    }
}

/// Apply a catch-up page, resetting the core replica when `database_recreated` is set.
///
/// When reset, the library restarts from zero after the acknowledgement; this page's
/// rows are upserted idempotently in the meantime. Any row failure aborts the
/// writer transaction so the page cannot be acknowledged with a hole.
pub(super) fn apply_page(
    conn: &Connection,
    st: &mut RepState,
    core_uid: u64,
    core_name: &str,
    page: &ReportSyncPage,
) -> rusqlite::Result<bool> {
    let sync_id = page.ticket.sync_id;
    match st.awaiting_resync.get(&core_uid).copied() {
        Some(Some(expected)) if expected == sync_id => {
            st.awaiting_resync.remove(&core_uid);
        }
        Some(_) => {
            log::info!(
                "отчёты(rep): ядро {core_uid} — страница отменённой догрузки пропущена (sync {sync_id})"
            );
            return Ok(false);
        }
        None => {}
    }
    if page.database_recreated {
        reset_replica(conn, core_uid)?;
        log::warn!(
            "отчёты(rep): ядро {core_uid} пересоздало БД — реплика сброшена, lib рестартует sync"
        );
    }
    for row in page.rows.iter() {
        apply_upsert(conn, st, core_uid, core_name, row, RowSource::CatchUpPage)?;
    }
    // A recreated page's rows belong to the restart from zero, not to a contiguous walk.
    if !page.database_recreated {
        record_frontier(conn, core_uid, page.last_rec_id)?;
    }
    Ok(true)
}

/// Delete a core's report data at the user's request.
///
/// The replica rows and start state go through [`reset_replica`], the same reset the recreation
/// signals use, so the next download starts from zero. Legacy rows go too: the Report and
/// Analytics readers merge both tables, and a core left with legacy rows would stay listed.
/// `forget` additionally removes the clock-offset segments and the completed-sync marker, which
/// a core that keeps connecting still needs.
pub(super) fn apply_forget_core(
    conn: &Connection,
    st: &mut RepState,
    core_uid: u64,
    resync: bool,
    forget: bool,
) -> rusqlite::Result<()> {
    // The download the writer re-declares after commit is the only one whose pages may land now;
    // see `RepState::awaiting_resync`.
    if resync {
        st.awaiting_resync.insert(core_uid, None);
    }
    reset_replica(conn, core_uid)?;
    if st.legacy_exists {
        conn.execute(
            "DELETE FROM closed_sell_reports WHERE core_uid=?1",
            [core_uid as i64],
        )?;
    }
    if forget {
        if table_exists(conn, core_offset::TABLE)? {
            conn.execute(
                &format!("DELETE FROM {} WHERE core_uid=?1", core_offset::TABLE),
                [core_uid as i64],
            )?;
        }
        super::meta_delete(conn, &format!("rep_synced_{core_uid}"))?;
        // The reset's frontier 0 guards rows that land before the next download; a forgotten core
        // has no next download.
        super::meta_delete(conn, &frontier_key(core_uid))?;
        st.synced.remove(&core_uid);
    }
    log::info!("отчёты(rep): данные ядра {core_uid} удалены по запросу (forget={forget})");
    Ok(())
}

/// Record the `sync_id` of the re-download the writer declared after a delete, or give up
/// waiting when the declaration failed, so the core's pages are not skipped for good.
pub(super) fn resync_declared(st: &mut RepState, core_uid: u64, sync_id: Option<u64>) {
    if let Some(slot) = st.awaiting_resync.get_mut(&core_uid) {
        match sync_id {
            Some(id) => *slot = Some(id),
            None => {
                st.awaiting_resync.remove(&core_uid);
            }
        }
    }
}

/// Whether a core's alive maps are skipped: it waits for the download that replaced a deleted
/// replica, and any map arriving now answers the catch-up the delete superseded.
pub(super) fn alive_map_blocked(st: &RepState, core_uid: u64) -> bool {
    st.awaiting_resync.contains_key(&core_uid)
}

/// A new feed client for this core declares its own download with a ticket this writer never
/// saw: stop waiting for the one the writer declared on the old client.
pub(super) fn feed_restarted(st: &mut RepState, core_uid: u64) {
    st.awaiting_resync.remove(&core_uid);
}

/// Wipe a core's replica because the core serves another report database.
pub(super) fn apply_replica_recreated(conn: &Connection, core_uid: u64) -> rusqlite::Result<()> {
    reset_replica(conn, core_uid)?;
    log::warn!(
        "отчёты(rep): карта живых строк ядра {core_uid} сообщила о другой БД — реплика сброшена"
    );
    Ok(())
}

/// Stage `SyncComplete` database effects.
///
/// The legacy migration completes in the transaction. `done` is taken but its checkpoint is
/// deliberately NOT stored: catch-up advances by `newRecID` and so cannot see an offline
/// soft-delete, restore or retention removal of an older row. Storing it here would record that
/// repair as done before the alive map ran it, and no later session would retry — the whole point
/// of [`apply_alive_map`] owning the write.
pub(super) fn apply_sync_complete(
    conn: &Connection,
    st: &mut RepState,
    core_uid: u64,
    done: &ReportSyncComplete,
) -> rusqlite::Result<()> {
    meta_set_i64(conn, &format!("rep_synced_{core_uid}"), 1)?;
    st.synced.insert(core_uid);
    log::debug!(
        "отчёты(rep): sync ядра {core_uid} закрыт на epoch={} (чекпойнт ждёт карту живых строк)",
        done.epoch,
    );
    purge_legacy(conn, st, core_uid)
}

/// Log a committed `SyncComplete`. Visibility and the checkpoint follow with the alive map.
pub(super) fn commit_sync_complete(core_uid: u64, done: &ReportSyncComplete) {
    log::info!(
        "отчёты(rep): sync ядра {core_uid} завершён: страниц={} строк={} epoch={} max_rec_id={} \
         курсор={}",
        done.page_count,
        done.total_rows,
        done.epoch,
        done.max_rec_id,
        done.next_from_rec_id,
    );
}

/// How many rows one alive map inspected and how many changed visibility.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct AliveMapApplied {
    /// Local rows of this core at or below the map's coverage.
    pub inspected: i64,
    /// Rows the map hid.
    pub hidden: i64,
    /// Rows the map revealed.
    pub revealed: i64,
}

impl AliveMapApplied {
    /// Whether any row's visibility changed, i.e. whether open surfaces must requery.
    pub(super) fn changed(self) -> bool {
        self.hidden > 0 || self.revealed > 0
    }
}

/// Accumulates the `newrecid` ranges an alive map must update, fed one scanned row at a time.
///
/// A range may span physical gaps — those hold no local rows of this core, so widening across
/// them updates nothing extra — but an AGREEING row must break it, or the update would flip a row
/// the core did not ask about. Feeding row by row is what keeps the scan streaming: only the
/// coalesced ranges are retained, never the rows.
#[derive(Debug, Default)]
struct DisagreementRanges {
    hide: Vec<(i64, i64)>,
    reveal: Vec<(i64, i64)>,
    /// Which list the immediately preceding row extended, so an agreeing row breaks both.
    running: Option<bool>,
}

impl DisagreementRanges {
    /// Record one scanned row: its id, whether the replica currently hides it, and what the map
    /// says. `alive == None` covers ids outside the map, which the map says nothing about.
    fn push(&mut self, rec_id: i64, deleted: bool, alive: Option<bool>) {
        // A row disagrees exactly when the map's verdict equals its current `deleted` flag:
        // alive-but-hidden must be revealed, dead-but-visible must be hidden. `None` — an id
        // outside the map — says nothing, so it breaks any running range.
        let Some(want_alive) = alive.filter(|&alive| alive == deleted) else {
            self.running = None;
            return;
        };
        let list = if want_alive {
            &mut self.reveal
        } else {
            &mut self.hide
        };
        match list.last_mut() {
            Some(last) if self.running == Some(want_alive) => last.1 = rec_id,
            _ => list.push((rec_id, rec_id)),
        }
        self.running = Some(want_alive);
    }

    /// The collected `(hide, reveal)` ranges, inclusive on both ends.
    fn finish(self) -> (Vec<(i64, i64)>, Vec<(i64, i64)>) {
        (self.hide, self.reveal)
    }
}

/// Owned result of an alive-map read, independent of the map and its source rows.
#[derive(Clone)]
pub(super) struct AliveMapScan {
    /// Local covered rows inspected by the scan.
    inspected: i64,
    /// Inclusive ranges to hide.
    hide: Vec<(i64, i64)>,
    /// Inclusive ranges to reveal.
    reveal: Vec<(i64, i64)>,
}

/// Read an alive map's local disagreements outside the writer transaction when ordering permits.
///
/// The scan selects only `newrecid` and `deleted` from this core's covered local rows, using the
/// primary key for filter and order. Only coalesced disagreement ranges are retained.
///
/// Args:
///     conn: Sole writer connection outside the subsequent write transaction.
///     st: Last committed replica state.
///     core_uid: Core whose map is applied.
///     covered_up_to: Highest core-side record id covered by the map.
///     is_alive: Map bit lookup, abstracted because the wire type has no public constructor.
///
/// Returns:
///     Owned scan ranges, or `None` when no `deleted` column can hold visibility.
///
/// Errors:
///     Any SQLite prepare, query, or row-decode failure.
pub(super) fn scan_alive_map(
    conn: &Connection,
    st: &RepState,
    core_uid: u64,
    covered_up_to: i64,
    is_alive: impl Fn(i64) -> Option<bool>,
) -> rusqlite::Result<Option<AliveMapScan>> {
    if !st.cols.contains(DELETED_COL) {
        log::warn!(
            "отчёты(rep): у ядра {core_uid} нет колонки `deleted` — карта живых строк не \
             применена, чекпойнт не сохранён"
        );
        return Ok(None);
    }
    let mut scan = AliveMapScan {
        inspected: 0,
        hide: Vec::new(),
        reveal: Vec::new(),
    };
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT newrecid, COALESCE(deleted,0) FROM {TABLE} \
         WHERE core_uid=?1 AND newrecid>0 AND newrecid<=?2 ORDER BY newrecid"
    ))?;
    let mut rows = stmt.query(rusqlite::params![core_uid as i64, covered_up_to])?;
    let mut ranges = DisagreementRanges::default();
    while let Some(row) = rows.next()? {
        let rec_id: i64 = row.get(0)?;
        let deleted: i64 = row.get(1)?;
        scan.inspected += 1;
        ranges.push(rec_id, deleted != 0, is_alive(rec_id));
    }
    (scan.hide, scan.reveal) = ranges.finish();
    Ok(Some(scan))
}

/// Apply an owned alive-map scan and its checkpoint in the caller's write transaction.
///
/// Args:
///     conn: Active writer transaction.
///     core_uid: Core whose visibility is updated.
///     checkpoint: Checkpoint made durable by the same transaction.
///     scan: Previously read disagreement ranges.
///
/// Returns:
///     Inspection and visibility-change counts for post-commit publication.
///
/// Errors:
///     Any visibility update or checkpoint write failure; the surrounding batch rolls back.
pub(super) fn apply_alive_map_scan(
    conn: &Connection,
    core_uid: u64,
    checkpoint: ReportSyncCheckpoint,
    scan: AliveMapScan,
) -> rusqlite::Result<AliveMapApplied> {
    let mut applied = AliveMapApplied {
        inspected: scan.inspected,
        ..AliveMapApplied::default()
    };
    let uid = core_uid as i64;
    let mut stmt = conn.prepare_cached(&set_deleted_range_sql())?;
    for (flag, ranges, counter) in [
        (1i64, &scan.hide, &mut applied.hidden),
        (0i64, &scan.reveal, &mut applied.revealed),
    ] {
        for &(from, to) in ranges {
            *counter += stmt.execute(rusqlite::params![flag, uid, from, to])? as i64;
        }
    }
    store_checkpoint(conn, core_uid, checkpoint)?;
    Ok(applied)
}

/// Scan and apply an alive map when no earlier same-core batch work requires a pre-scan.
///
/// The caller's surrounding transaction commits visibility and checkpoint atomically. Without the
/// `deleted` column no checkpoint is stored, and visibility changes stage no valuation outbox.
pub(super) fn apply_alive_map(
    conn: &Connection,
    st: &RepState,
    core_uid: u64,
    covered_up_to: i64,
    is_alive: impl Fn(i64) -> Option<bool>,
    checkpoint: ReportSyncCheckpoint,
) -> rusqlite::Result<Option<AliveMapApplied>> {
    let Some(scan) = scan_alive_map(conn, st, core_uid, covered_up_to, is_alive)? else {
        return Ok(None);
    };
    apply_alive_map_scan(conn, core_uid, checkpoint, scan).map(Some)
}

/// Publish the in-memory half of a committed alive map.
///
/// Outside [`apply_alive_map`] for the same reason [`commit_sync_complete`] is outside
/// [`apply_sync_complete`]: a rolled-back batch must not move the next connection's start state.
pub(super) fn commit_alive_map(
    st: &RepState,
    core_uid: u64,
    checkpoint: ReportSyncCheckpoint,
    applied: AliveMapApplied,
) {
    if let Ok(mut m) = st.starts.lock() {
        m.insert(core_uid, ReportStart::Checkpoint(checkpoint));
    }
    log::info!(
        "отчёты(rep): карта живых строк ядра {core_uid} применена: просмотрено={} скрыто={} \
         возвращено={} чекпойнт={{epoch={}, next={}}}",
        applied.inspected,
        applied.hidden,
        applied.revealed,
        checkpoint.epoch,
        checkpoint.next_from_rec_id,
    );
}

/// `app_meta` key holding a core's checkpoint epoch.
fn epoch_key(core_uid: u64) -> String {
    format!("rep_epoch_{core_uid}")
}

/// `app_meta` key holding a core's checkpoint cursor.
fn next_key(core_uid: u64) -> String {
    format!("rep_next_{core_uid}")
}

/// Read a core's durable checkpoint, or `None` when it is absent or unusable.
///
/// The validity rule mirrors moonproto's `ReportSyncCheckpoint::is_valid`, which is crate-private
/// there: a zero epoch identifies no database, and a negative cursor addresses no row. Either one
/// would be rejected by `sync_from`, so an unusable pair is treated as no checkpoint at all.
pub(crate) fn load_checkpoint(conn: &Connection, core_uid: u64) -> Option<ReportSyncCheckpoint> {
    let epoch = super::meta_get_i64(conn, &epoch_key(core_uid))?;
    let next_from_rec_id = super::meta_get_i64(conn, &next_key(core_uid))?;
    let epoch = i32::try_from(epoch).ok()?;
    (epoch != 0 && next_from_rec_id >= 0).then_some(ReportSyncCheckpoint {
        epoch,
        next_from_rec_id,
    })
}

/// Write a core's durable checkpoint. Only [`apply_alive_map`] calls this.
///
/// The catch-up frontier goes with it: a checkpoint is the better start state (it carries the
/// epoch), and [`startup_start`] never reads a frontier beside one.
fn store_checkpoint(
    conn: &Connection,
    core_uid: u64,
    checkpoint: ReportSyncCheckpoint,
) -> rusqlite::Result<()> {
    meta_set_i64(conn, &epoch_key(core_uid), i64::from(checkpoint.epoch))?;
    meta_set_i64(conn, &next_key(core_uid), checkpoint.next_from_rec_id)?;
    super::meta_delete(conn, &frontier_key(core_uid))
}

/// Drop a core's durable checkpoint and catch-up frontier, so its next sync starts from zero.
fn clear_checkpoint(conn: &Connection, core_uid: u64) -> rusqlite::Result<()> {
    super::meta_delete(conn, &epoch_key(core_uid))?;
    super::meta_delete(conn, &next_key(core_uid))?;
    super::meta_delete(conn, &frontier_key(core_uid))
}

/// `app_meta` key holding the highest `newRecID` a catch-up page has delivered for a core that has
/// no checkpoint yet.
///
/// Live rows are written from the first second of a connection while catch-up walks up from below,
/// so the local maximum says nothing about how far catch-up got. Without this key a start
/// interrupted before the alive map resumed ABOVE the live rows and never asked for the span under
/// them again (#665).
fn frontier_key(core_uid: u64) -> String {
    format!("rep_frontier_{core_uid}")
}

/// Read a core's catch-up frontier.
fn load_frontier(conn: &Connection, core_uid: u64) -> Option<i64> {
    super::meta_get_i64(conn, &frontier_key(core_uid)).filter(|&v| v >= 0)
}

/// Raise a core's catch-up frontier to `last_rec_id`, never lower it.
///
/// Called in the transaction that applies the page, so the frontier and the rows it vouches for
/// commit together. An empty page reports `last_rec_id = 0` and moves nothing.
fn record_frontier(conn: &Connection, core_uid: u64, last_rec_id: i64) -> rusqlite::Result<()> {
    if last_rec_id <= 0 || load_frontier(conn, core_uid).is_some_and(|f| f >= last_rec_id) {
        return Ok(());
    }
    meta_set_i64(conn, &frontier_key(core_uid), last_rec_id)
}

/// Record "no page delivered yet" for a core replicating from zero, once it gets its first rows.
///
/// A fresh core's first rows are usually LIVE rows, landing before the first catch-up page
/// commits. Without a frontier the next start would read the local maximum and resume above them;
/// frontier 0 makes it resume from the beginning. Only while the core's start state is fresh —
/// after the first committed page it is [`ReportStart::Resume`] and the page owns the frontier.
pub(super) fn note_live_row(
    conn: &Connection,
    st: &RepState,
    core_uid: u64,
) -> rusqlite::Result<()> {
    let fresh = st
        .starts
        .lock()
        .map(|m| matches!(m.get(&core_uid), None | Some(ReportStart::Fresh)))
        .unwrap_or(false);
    if !fresh {
        return Ok(());
    }
    conn.execute(
        "INSERT OR IGNORE INTO app_meta (key, value) VALUES (?1, '0')",
        [frontier_key(core_uid)],
    )?;
    Ok(())
}

/// Publish the in-memory half of a committed catch-up page: the core's next connection in this
/// session resumes after it, as the next process would from the stored frontier.
///
/// A checkpoint is left alone — it carries the epoch, and the frontier never replaces it.
pub(super) fn commit_page(st: &RepState, core_uid: u64, last_rec_id: i64) {
    if last_rec_id <= 0 {
        return;
    }
    if let Ok(mut m) = st.starts.lock() {
        let next = last_rec_id + 1;
        match m.get(&core_uid).copied() {
            Some(ReportStart::Checkpoint(_)) => {}
            Some(ReportStart::Resume(from)) if from >= next => {}
            _ => {
                m.insert(core_uid, ReportStart::Resume(next));
            }
        }
    }
}

/// Decide where a core's replication starts, from the durable checkpoint and the local rows.
///
/// Two rules that both look like defects until stated:
///
/// - the stored `next_from_rec_id` is NEVER raised to `max(newrecid) + 1`. Live upserts
///   legitimately land ABOVE the checkpoint between two catch-ups, so `max(newrecid) + 1` is
///   normally the larger of the two. Resuming at the checkpoint re-fetches those few rows, which
///   upsert idempotently by `(core_uid, newrecid)`; resuming at the maximum would skip the pages
///   between them, which is the hole the checkpoint exists to prevent.
/// - a checkpoint with no local rows is DISCARDED. Otherwise a core whose rows were all removed
///   would resume at a high cursor and never re-download the history it just lost.
///
/// The inverse — rows lost while `app_meta` survives — cannot arise from any path here:
/// `maint::compact_db` and `backup_db` delete no rows, and `report_recovery` moves whole database
/// files, so rows and metadata are always recovered as one unit. A future partial-restore path
/// must clear the checkpoint keys itself.
///
/// ACCEPTED RESIDUAL RISK whenever replication starts from [`ReportStart::Resume`]. Without a
/// stored epoch the library has no identity to compare, so it falls back to its
/// high-water heuristic; a core that recreated its report database while this terminal was offline
/// goes undetected once the replacement has already grown past the old maximum `newrecid`. Rows
/// whose ids exist in BOTH databases then keep the dead database's field values, and the alive map
/// that follows cannot repair them — it carries visibility, not content. Ids the replacement does
/// not have are still hidden by that map. Once an alive map commits a checkpoint, later
/// recreations are detected by epoch. A full-history download avoids the risk at the cost of
/// downloading the entire retained replica; a user who suspects stale content can clear the
/// replica to force that sync.
fn startup_start(conn: &Connection, uid: i64) -> ReportStart {
    let max_local: Option<i64> = conn
        .query_row(
            &format!("SELECT MAX(newrecid) FROM {TABLE} WHERE core_uid=?1"),
            [uid],
            |r| r.get::<_, Option<i64>>(0),
        )
        .ok()
        .flatten();
    match (max_local, load_checkpoint(conn, uid as u64)) {
        (None, _) => ReportStart::Fresh,
        (Some(_), Some(checkpoint)) => ReportStart::Checkpoint(checkpoint),
        // Not the local maximum when catch-up recorded how far it got: live rows above the
        // frontier do not mean the span below them arrived (#665).
        (Some(max), None) => match load_frontier(conn, uid as u64) {
            Some(frontier) => ReportStart::Resume(frontier + 1),
            None => ReportStart::Resume(max + 1),
        },
    }
}

/// How many ids one `check_open_rows` request carries.
///
/// MoonProto keeps only the newest 100 of a larger set (`MAX_CHECK_ROW_IDS`, crate-private
/// there), so a core with more open rows is walked in pages of this size: a completed check that
/// came back full asks for the next page below its lowest id.
pub(crate) const OPEN_ROWS_PAGE: usize = 100;

/// One page of this core's open rows, newest first: NULL or non-positive `closedate`.
///
/// Soft-deleted rows are left out. The core answers each of them as the same deleted open row,
/// so they never leave the set, and they took the slots of live rows on every connect: on one
/// measured replica 54 of the 55 ids sent for one core, and all 64 for another, were deleted
/// rows. A restore reaches the row through its echo or the alive map and puts it back here.
///
/// Args:
///     below: Return only ids below this `newrecid`; `None` starts at the newest.
fn open_row_ids(
    conn: &Connection,
    cols: &HashSet<String>,
    uid: u64,
    below: Option<i64>,
) -> rusqlite::Result<Vec<i64>> {
    if !cols.contains("closedate") {
        return Ok(Vec::new());
    }
    let visible = if cols.contains(DELETED_COL) {
        " AND COALESCE(deleted,0)=0"
    } else {
        ""
    };
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT newrecid FROM {TABLE} \
         WHERE core_uid=?1 AND newrecid>0 AND newrecid<?2 \
         AND (closedate IS NULL OR closedate<=0){visible} \
         ORDER BY newrecid DESC LIMIT {OPEN_ROWS_PAGE}"
    ))?;
    let rows = stmt.query_map(
        rusqlite::params![uid as i64, below.unwrap_or(i64::MAX)],
        |r| r.get::<_, i64>(0),
    )?;
    rows.collect()
}

/// Read the open-row page a [`DbMsg::RecheckOpenRows`] asks for, inside the writer's transaction.
///
/// Args:
///     after: The completed page to continue below; `None` reads the newest page.
pub(super) fn apply_recheck_open_rows(
    conn: &Connection,
    st: &RepState,
    core_uid: u64,
    after: Option<&[i64]>,
) -> rusqlite::Result<Vec<i64>> {
    let below = match after {
        None => None,
        Some(done) => match done.iter().min() {
            Some(&lowest) => Some(lowest),
            // Nothing to continue below; reading from the top here would restart the walk.
            None => return Ok(Vec::new()),
        },
    };
    open_row_ids(conn, &st.cols, core_uid, below)
}

/// Which open-row page the writer last registered with each core, so a continuation can be told
/// from a stale one.
///
/// `check_open_rows` REPLACES the set the library holds, and its `OpenRowsCheckComplete` names
/// only the ids it covered, not which request asked for them. A walk that was mid-way when a
/// reconnect restarted it at the newest page therefore still completes its old page, and the
/// continuation that completion asks for would replace the fresh newest page — right after a
/// reconnect the library even holds that page unsent until the schema is confirmed, so it would
/// never go out at all. Owned by the writer thread, which is the only sender.
#[derive(Default)]
pub(super) struct OpenRowsWalk {
    /// Last registered page per core, ascending — the order the library sorts it into.
    last: HashMap<u64, Vec<i64>>,
}

impl OpenRowsWalk {
    /// Decide whether a page read for [`DbMsg::RecheckOpenRows`] goes out, and record it if so.
    ///
    /// A new walk (`after = None`) always goes out, even empty: an empty set clears the one the
    /// library retained from an earlier call, which it would otherwise re-check after every hard
    /// reconnect. A continuation goes out only when `after` is the page last registered for the
    /// core, and not when it came back empty — that is the walk reaching the bottom.
    ///
    /// Returns:
    ///     `true` when `rec_ids` must be passed to `check_open_rows`.
    pub(super) fn admit(&mut self, core_uid: u64, after: Option<&[i64]>, rec_ids: &[i64]) -> bool {
        if let Some(done) = after {
            let mut done = done.to_vec();
            done.sort_unstable();
            if self.last.get(&core_uid) != Some(&done) {
                return false;
            }
            if rec_ids.is_empty() {
                self.forget(core_uid);
                return false;
            }
        }
        let mut ids = rec_ids.to_vec();
        ids.sort_unstable();
        self.last.insert(core_uid, ids);
        true
    }

    /// Forget the core's walk: it reached the bottom, or its replica was wiped and its pages name
    /// superseded ids.
    pub(super) fn forget(&mut self, core_uid: u64) {
        self.last.remove(&core_uid);
    }
}

/// Probe replica columns, surfacing SQLite's own error.
///
/// The writer needs the raw error to refuse startup; readers wrap it through
/// [`table_cols_res`].
fn table_cols_raw(conn: &Connection) -> rusqlite::Result<HashSet<String>> {
    let mut out = HashSet::new();
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({TABLE})"))?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
    for n in rows {
        out.insert(n?.to_ascii_lowercase());
    }
    Ok(out)
}

/// Probe replica columns for [`init`], retrying a transient lock first.
///
/// The caller turns a failure into "no writer for the entire session", which is
/// far too high a price for the 3 s `busy_timeout` expiring under a checkpoint
/// or a second process. Only a failure that is NOT mere contention is worth
/// failing closed on — which is exactly the distinction
/// [`super::read_fail::classify`] exists to make.
fn table_cols_for_init(conn: &Connection) -> rusqlite::Result<HashSet<String>> {
    const ATTEMPTS: u32 = 3;
    let mut last = None;
    for attempt in 1..=ATTEMPTS {
        match table_cols_raw(conn) {
            Ok(cols) => return Ok(cols),
            Err(e) if super::read_fail::classify(&e) == super::FailKind::Busy => {
                log::warn!(
                    "отчёты(rep): PRAGMA table_info занят ({e}) — попытка {attempt} из {ATTEMPTS}"
                );
                last = Some(e);
                std::thread::sleep(std::time::Duration::from_millis(250 * u64::from(attempt)));
            }
            Err(e) => return Err(e),
        }
    }
    Err(last.expect("цикл выходит сюда только после ошибки занятости"))
}

/// Probe replica columns while distinguishing an absent schema from PRAGMA failure.
pub(super) fn table_cols_res(conn: &Connection) -> super::ReadResult<HashSet<String>> {
    use super::read_fail::read_fail;
    // Const, not `format!`: this runs on the healthy path of every schema probe
    // (2-3 per analytics query plus the writer init).
    const CTX: &str = "отчёты(rep): PRAGMA table_info(orders_rep)";
    table_cols_raw(conn).map_err(|e| read_fail(CTX, e))
}

/// Distinguish a missing optional table from a catalog that SQLite could not read.
fn table_exists(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1 COLLATE NOCASE)",
        [name],
        |r| r.get(0),
    )
}

fn meta_set_i64(conn: &Connection, key: &str, val: i64) -> rusqlite::Result<()> {
    super::meta_set(conn, key, &val.to_string())
}
