//! Local database of strategies and their versions: `data/strategies.sqlite`.
//!
//! Kept separate from `reports.sqlite` by design: the reports replica is a recoverable
//! cache (reset by `database_recreated`/resynchronization), while version history is the
//! authoritative copy. Its per-strategy retention is bounded by the built-in
//! `MAX_VERSIONS_PER_STRATEGY` (4096); each strategy is pruned only when its next version
//! is inserted. Cross-database analytics
//! ("trades x version parameters") uses `ATTACH` from the reports reader, with single-database performance.
//!
//! The model is ported from mb_ai/moonbridge (its `storage/strategies.rs`):
//! - the `strategies` head table has one row per strategy; every server snapshot is evaluated,
//!   and the row is upserted only when its head or content changes (keyed by
//!   `(core_uid, strategy_id)`; the id is a signed i64 because
//!   the core writes an order's `strategyid` using Delphi's signed representation, or the join fails);
//! - `strategy_versions` inserts a new version only when non-ignored content differs from the
//!   latest version after excluding configured `ignore_fields` and `__` metadata. The configured
//!   fields include cosmetic, status, and presentation fields plus the `OrderSize` policy; their
//!   changes update the head when represented there and otherwise create no version. Inserting a
//!   revision closes the previous range by updating `valid_to`; restoring unchanged content can
//!   instead reopen the latest range. Echoed snapshots deduplicate naturally.
//!
//! Writes happen when a server snapshot is received (in the feed loop, not on a local edit):
//! the server is the source of truth, so this also captures edits from other clients/MoonBot.exe.
//! The one other way in is the sync with a station ([`merge`]), on the same writer.
//! Dumps arrive normalized: the server omits fields whose values equal schema defaults, so the
//! feed materializes defaults before sending them, preventing phantom versions from "vanished" fields.

pub mod backup;
pub mod merge;
pub mod stats;
pub mod sync;
mod write;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError};
use std::sync::{Arc, OnceLock};

use rusqlite::Connection;

use crate::config::paths;

/// Names explicitly sent by the core in a normalized dump. Other non-null fields in a
/// marked dump are schema candidates. The archive excludes `__` keys from version identity.
pub(crate) const SAVED_FIELDS_KEY: &str = "__station_saved_fields_v1";

/// Normalized dump of one strategy (server snapshot plus schema defaults).
pub struct StratDump {
    /// Signed representation of the server's u64 id (joined to `orders_rep.strategyid`).
    pub strategy_id: i64,
    pub name: String,
    pub kind: String,
    pub kind_ordinal: u8,
    pub folder_path: String,
    pub is_short: bool,
    pub checked: bool,
    /// Server-side edit counter from the strategy header.
    pub server_ver: i32,
    /// Server time of the latest edit (Unix milliseconds from `last_date`).
    pub server_ms: i64,
    /// Complete normalized field dump. Its key order is not canonical: `serde_json::Map` keeps the
    /// feed's insertion order in builds where a dependency turns on `preserve_order`, and sorts
    /// otherwise. The content hash is stable for one build's feed; to compare dumps from elsewhere,
    /// see `merge::Contents`.
    pub fields: serde_json::Map<String, serde_json::Value>,
    /// Heuristic classification that the edit likely responds to our command, based on the feed's
    /// recent-send ring.
    pub local_edit: bool,
}

/// How much one [`StratMsg::Forget`] actually destroyed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ForgetOutcome {
    /// Head rows removed. Lower than the ids asked for when one was unknown or still live.
    pub heads: usize,
    /// Version rows removed with them.
    pub versions: usize,
}

/// Message sent to the writer.
pub enum StratMsg {
    /// Complete set of strategies from the core (the entire moonproto registry), allowing
    /// missing head rows to be marked as deleted. `initial` marks the first set after a
    /// (re)connection, when the origin is unknown because edits may have happened offline.
    FullSet {
        core_uid: u64,
        core_name: String,
        initial: bool,
        strategies: Vec<StratDump>,
        /// One-shot durable-commit result consumed by the originating feed.
        ack: SyncSender<bool>,
    },
    /// Purge deleted strategies and their version history for good.
    ///
    /// Handled on the writer thread rather than through a second connection because only the
    /// writer can evict its own head cache; see [`write::forget`] for what a purge behind that
    /// cache's back does to the next full set.
    Forget {
        core_uid: u64,
        strategy_ids: Vec<i64>,
        /// One-shot result, `None` when the purge failed. The receiver may be dropped before this
        /// is sent: the queue is serial, so a caller that stopped waiting does NOT cancel the work.
        done: SyncSender<Option<ForgetOutcome>>,
    },
    /// Purge every strategy row and all history of one core, live strategies included.
    ///
    /// The Storage tab's "delete this core's data"; see [`write::forget_core`].
    ForgetCore {
        core_uid: u64,
        /// One-shot result, `None` when the purge failed; see [`StratMsg::Forget`].
        done: SyncSender<Option<ForgetOutcome>>,
    },
    /// Merge another observer's chain of one strategy; see [`merge::merge_chain`].
    ///
    /// Handled here because only the writer may change the rows its head mirror describes. One
    /// strategy per message, so the core's sets are not held up behind a whole archive.
    MergeChain {
        chain: Box<merge::IncomingChain>,
        /// One-shot result. The receiver may be gone: a merge is safe to have happened unasked.
        done: SyncSender<Result<merge::MergeOutcome, String>>,
    },
}

/// Channel capacity: sets arrive from the core at no more than 1 Hz and are small. If the
/// writer is busy and the channel fills, the set is dropped; the next snapshot catches up via deduplication.
const QUEUE_CAP: usize = 64;

#[derive(Clone)]
pub struct StratSink {
    tx: SyncSender<StratMsg>,
    generation: Arc<AtomicU64>,
}

impl StratSink {
    /// Queue one complete set, returning whether the writer accepted it.
    pub fn send(&self, msg: StratMsg) -> bool {
        match self.tx.try_send(msg) {
            Ok(()) => true,
            Err(TrySendError::Full(msg)) => {
                // A dropped FullSet is harmless — the next snapshot carries the same state. A
                // dropped Forget is not: nothing retries a purge, so it must not be logged as
                // something that will catch up.
                match msg {
                    StratMsg::FullSet { .. } => log::warn!(
                        "стратегии(db): очередь writer'а полна — набор пропущен (догонит следующий)"
                    ),
                    StratMsg::Forget { .. } | StratMsg::ForgetCore { .. } => log::warn!(
                        "стратегии(db): очередь writer'а полна — забывание НЕ выполнено и не будет повторено"
                    ),
                    // Never sent through here: `merge_chain` waits for room instead.
                    StratMsg::MergeChain { .. } => {}
                }
                false
            }
            Err(TrySendError::Disconnected(_)) => false,
        }
    }

    /// Queue an irreversible purge of deleted strategies and their history.
    ///
    /// Args:
    ///     core_uid: Core that owns them.
    ///     strategy_ids: Ids to forget; a live or unknown one is skipped by the writer.
    ///
    /// Returns:
    ///     A receiver for the one-shot result, or `None` when the writer's queue refused the
    ///     message outright. A receiver that TIMES OUT means the answer is not known yet — the
    ///     queue is serial and the purge may still be pending, so a timeout must never be reported
    ///     as failure. [`Self::generation`] is what tells a reader the store actually moved.
    pub fn forget(
        &self,
        core_uid: u64,
        strategy_ids: Vec<i64>,
    ) -> Option<Receiver<Option<ForgetOutcome>>> {
        let (done, rx) = std::sync::mpsc::sync_channel(1);
        self.send(StratMsg::Forget {
            core_uid,
            strategy_ids,
            done,
        })
        .then_some(rx)
    }

    /// Queue an irreversible purge of every strategy row of one core.
    ///
    /// Returns:
    ///     A receiver for the one-shot result, or `None` when the queue refused the message. A
    ///     timeout means "not known yet", exactly as for [`Self::forget`].
    pub fn forget_core(&self, core_uid: u64) -> Option<Receiver<Option<ForgetOutcome>>> {
        let (done, rx) = std::sync::mpsc::sync_channel(1);
        self.send(StratMsg::ForgetCore { core_uid, done })
            .then_some(rx)
    }

    /// Queue one chain to merge, waiting for room in the queue: unlike a full set, nothing carries
    /// a dropped chain's content again until the next pass.
    ///
    /// Args:
    ///     chain: What came in.
    ///
    /// Returns:
    ///     A receiver for the one-shot result. A timeout means "not known yet", as for
    ///     [`Self::forget`]; merging again is harmless.
    ///
    /// Errors:
    ///     The writer is gone.
    pub fn merge_chain(
        &self,
        chain: merge::IncomingChain,
    ) -> anyhow::Result<Receiver<Result<merge::MergeOutcome, String>>> {
        let (done, rx) = std::sync::mpsc::sync_channel(1);
        self.tx
            .send(StratMsg::MergeChain {
                chain: Box::new(chain),
                done,
            })
            .map_err(|_| anyhow::anyhow!("the strategy archive's writer is gone"))?;
        Ok(rx)
    }

    /// Increases after each write that changes rows, allowing version-history readers to
    /// reload on generation changes without polling the database.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }
}

/// Global lazy writer: the first strategy snapshot starts the thread.
/// It is global rather than passed through SessionManager -> lifecycle -> feed, so the writer,
/// like the database file itself, lives independently of session lifecycles.
static SINK: OnceLock<Option<StratSink>> = OnceLock::new();
/// Built-in history bound applied independently on each strategy version insertion.
pub const MAX_VERSIONS_PER_STRATEGY: i64 = 4096;
/// `strategy_forgotten.strategy_id` of a mark that covers a whole core. A manual trade's id, which
/// no strategy has.
const WHOLE_CORE: i64 = 0;

/// Channel to the writer; `None` means the database is unavailable.
pub fn sink() -> Option<StratSink> {
    SINK.get_or_init(spawn_writer).clone()
}

/// Write generation (0 until the writer records its first change).
pub fn generation() -> u64 {
    SINK.get()
        .and_then(|s| s.as_ref())
        .map(|s| s.generation())
        .unwrap_or(0)
}

/// Initialize lazy strategy storage and start its writer.
fn spawn_writer() -> Option<StratSink> {
    let path = paths::strategies_db_path();
    let conn = match Connection::open(&path) {
        Ok(c) => c,
        Err(e) => {
            log::error!("стратегии(db): не удалось открыть {}: {e}", path.display());
            return None;
        }
    };
    let cfg = crate::config::storage::load().strategies;
    let mut state = match write::init(&conn, &cfg) {
        Ok(st) => st,
        Err(e) => {
            log::error!("стратегии(db): init схемы не удался: {e}");
            return None;
        }
    };
    let (tx, rx): (SyncSender<StratMsg>, Receiver<StratMsg>) =
        std::sync::mpsc::sync_channel(QUEUE_CAP);
    let generation = Arc::new(AtomicU64::new(0));
    let gen_writer = generation.clone();
    if let Err(e) = std::thread::Builder::new()
        .name("strategies-db".into())
        .spawn(move || {
            log::info!("стратегии(db): writer запущен ({})", path.display());
            while let Ok(msg) = rx.recv() {
                match msg {
                    StratMsg::FullSet {
                        core_uid,
                        core_name,
                        initial,
                        strategies,
                        ack,
                    } => {
                        let committed = match write::apply_full_set(
                            &conn,
                            &mut state,
                            core_uid,
                            &core_name,
                            initial,
                            &strategies,
                        ) {
                            Ok(n) if n > 0 => {
                                gen_writer.fetch_add(1, Ordering::Relaxed);
                                crate::backups::notify_strategy_commit(core_uid);
                                true
                            }
                            Ok(_) => {
                                crate::backups::notify_strategy_commit(core_uid);
                                true
                            }
                            Err(e) => {
                                log::error!(
                                    "стратегии(db): набор ядра {core_uid} не записался: {e:#}"
                                );
                                false
                            }
                        };
                        let _ = ack.try_send(committed);
                    }
                    StratMsg::Forget {
                        core_uid,
                        strategy_ids,
                        done,
                    } => {
                        let outcome =
                            match write::forget(&conn, &mut state, core_uid, &strategy_ids) {
                                Ok(outcome) => {
                                    if outcome.heads > 0 {
                                        gen_writer.fetch_add(1, Ordering::Relaxed);
                                        log::info!(
                                            "стратегии(db): ядро {core_uid} — забыто голов {}, версий {}",
                                            outcome.heads,
                                            outcome.versions
                                        );
                                    }
                                    Some(outcome)
                                }
                                Err(e) => {
                                    log::error!(
                                        "стратегии(db): забывание ядра {core_uid} не удалось: {e:#}"
                                    );
                                    None
                                }
                            };
                        let _ = done.try_send(outcome);
                    }
                    StratMsg::ForgetCore { core_uid, done } => {
                        let outcome = match write::forget_core(&conn, &mut state, core_uid) {
                            Ok(outcome) => {
                                gen_writer.fetch_add(1, Ordering::Relaxed);
                                log::info!(
                                    "стратегии(db): данные ядра {core_uid} удалены — голов {}, \
                                     версий {}",
                                    outcome.heads,
                                    outcome.versions
                                );
                                Some(outcome)
                            }
                            Err(e) => {
                                log::error!(
                                    "стратегии(db): удаление данных ядра {core_uid} не удалось: {e:#}"
                                );
                                None
                            }
                        };
                        let _ = done.try_send(outcome);
                    }
                    StratMsg::MergeChain { chain, done } => {
                        let (core_uid, strategy_id) = (chain.core_uid, chain.strategy_id);
                        let outcome = merge::merge_chain(&conn, &mut state, *chain);
                        if let Ok(merge::MergeOutcome { changed: true, .. }) = outcome {
                            gen_writer.fetch_add(1, Ordering::Relaxed);
                        }
                        let _ = done.try_send(outcome.map_err(|error| {
                            log::error!(
                                "стратегии(db): цепочка {strategy_id} ядра {core_uid} не слита: {error:#}"
                            );
                            format!("{error:#}")
                        }));
                    }
                }
            }
            log::info!("стратегии(db): writer завершён");
        })
    {
        log::error!("стратегии(db): не удалось запустить writer thread: {e}");
        return None;
    }
    Some(StratSink { tx, generation })
}

/// Tables in this store keyed by `core_uid`. `version_stats` is created lazily on the first
/// stats read, so its absence is an ordinary state rather than a damaged schema.
const CORE_UID_TABLES: [&str; 4] = [
    "strategies",
    "strategy_versions",
    "version_stats",
    // After a whole core's purge this mark is all that is left of its uid; a new core given that
    // uid would have its older history refused by the sync.
    "strategy_forgotten",
];

/// Highest `core_uid` this store has ever recorded, across all its keyed tables.
///
/// Version history is the single copy and is never purged when a server is deleted, so a uid
/// surviving here must not be reissued — a new core would otherwise inherit the deleted one's
/// version history and cached per-version profit. Once the path passes its existence check, open
/// and query failures stay errors; `Ok(None)` means no accessible file or no rows in its keyed
/// tables.
///
/// Reports a failed open rather than reusing [`open_reader`], which collapses an absent file and
/// a failed open into the same `None`.
pub fn max_core_uid() -> crate::db::ReadResult<Option<u64>> {
    const CTX: &str = "стратегии: max_core_uid";
    let path = paths::strategies_db_path();
    if !path.exists() {
        // The writer is lazy — no strategy snapshot has arrived yet on a fresh install.
        return Ok(None);
    }
    let conn = open_ro(&path).map_err(|e| crate::db::read_fail::read_fail_at(CTX, &path, e))?;
    let mut max: Option<u64> = None;
    for table in CORE_UID_TABLES {
        max = max.max(crate::db::max_core_uid_in(&conn, table, CTX)?);
    }
    Ok(max)
}

/// What this store holds for one core, for the Storage tab.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CoreStratCounts {
    /// The name the core last wrote its strategies under, empty when unknown.
    pub name: String,
    /// Head rows, live and deleted.
    pub heads: u64,
    /// Version rows.
    pub versions: u64,
}

/// Heads and versions per core; a store that does not exist yet is an empty map.
pub fn counts_by_core() -> crate::db::ReadResult<std::collections::HashMap<u64, CoreStratCounts>> {
    const CTX: &str = "стратегии: counts_by_core";
    let path = paths::strategies_db_path();
    if !path.exists() {
        return Ok(std::collections::HashMap::new());
    }
    let conn = open_ro(&path).map_err(|e| crate::db::read_fail::read_fail_at(CTX, &path, e))?;
    let heads = crate::db::count_by_core(&conn, "strategies", CTX)?;
    let versions = crate::db::count_by_core(&conn, "strategy_versions", CTX)?;
    let mut out: std::collections::HashMap<u64, CoreStratCounts> = std::collections::HashMap::new();
    for (uid, n) in heads {
        out.entry(uid).or_default().heads = n;
    }
    for (uid, n) in versions {
        out.entry(uid).or_default().versions = n;
    }
    // `MAX(rowid)` picks the name of the head written last, which is the core's latest name.
    let mut stmt = conn
        .prepare(
            "SELECT core_uid, core_name FROM strategies s WHERE rowid = \
             (SELECT MAX(rowid) FROM strategies WHERE core_uid = s.core_uid)",
        )
        .map_err(|e| crate::db::read_fail::read_fail_at(CTX, &path, e))?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| crate::db::read_fail::read_fail_at(CTX, &path, e))?;
    for (uid, name) in rows.flatten() {
        if let (Ok(uid), false) = (u64::try_from(uid), name.is_empty()) {
            out.entry(uid).or_default().name = name;
        }
    }
    Ok(out)
}

/// Read-only connection to the strategies file, with the store's shared busy timeout.
///
/// The one place the open flags live: [`open_reader`] swallows the error, [`max_core_uid`]
/// reports it, and both need the connection opened the same way.
fn open_ro(path: &std::path::Path) -> rusqlite::Result<Connection> {
    let mut conn = Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(3));
    crate::db::trace::install_on(&mut conn);
    Ok(conn)
}

/// Read-only connection for version history, the Storage tab, and analytics.
/// For cross-database report queries, the reports reader attaches this file with `ATTACH`.
pub fn open_reader() -> Option<Connection> {
    let path = paths::strategies_db_path();
    if !path.exists() {
        return None;
    }
    match open_ro(&path) {
        Ok(c) => Some(c),
        Err(e) => {
            log::warn!("стратегии(db): reader не открылся: {e}");
            None
        }
    }
}

/// Read the archived IDs of one core for fresh strategy allocation.
pub(crate) fn known_strategy_ids(core_uid: u64) -> std::collections::HashSet<u64> {
    let Some(conn) = open_reader() else {
        return Default::default();
    };
    match strategy_ids(&conn, core_uid) {
        Ok(ids) => ids,
        Err(error) => {
            log::warn!("could not read archived strategy IDs for core UID {core_uid}: {error}");
            Default::default()
        }
    }
}

/// Include deleted heads, history-only rows, and forgotten IDs, preserving the signed storage bits.
fn strategy_ids(
    conn: &Connection,
    core_uid: u64,
) -> rusqlite::Result<std::collections::HashSet<u64>> {
    let mut statement = conn.prepare(
        "SELECT strategy_id FROM strategies WHERE core_uid = ?1
         UNION
         SELECT strategy_id FROM strategy_versions WHERE core_uid = ?1
         UNION
         SELECT strategy_id FROM strategy_forgotten WHERE core_uid = ?1 AND strategy_id != 0",
    )?;
    let rows = statement.query_map([core_uid as i64], |row| {
        row.get::<_, i64>(0).map(|id| id as u64)
    })?;
    rows.collect()
}
