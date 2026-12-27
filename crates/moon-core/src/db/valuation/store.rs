use moon_report_model::valuation::source::HYPERLIQUID_GENUINE_TICKERS;

use super::*;
use crate::config::paths::{VALUATION_DB_FILE_NAMES, is_plain_directory};

/// Return whether one SQLite error proves database-page corruption.
///
/// Args:
///     error: SQLite operation failure.
///
/// Returns:
///     Whether SQLite classified the file as corrupt or not a database.
pub(crate) fn is_corruption(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(code, _)
            if matches!(
                code.code,
                rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase
            )
    )
}

/// Mark the canonical derived cache unavailable and wake its recovery worker.
///
/// Args:
///     reason: Diagnostic reason retained in the application log.
pub(crate) fn mark_unhealthy(reason: &dyn std::fmt::Display) {
    if CACHE_HEALTH.swap(UNHEALTHY, Ordering::AcqRel) != UNHEALTHY {
        log::warn!("valuation: derived cache disabled: {reason}");
    }
    CACHE_HEALTH_EPOCH.fetch_add(1, Ordering::AcqRel);
    worker::wake_for_recovery();
}

/// Publish a successfully opened canonical cache to new readers.
pub(in crate::db::valuation) fn mark_healthy() {
    CACHE_HEALTH.store(HEALTHY, Ordering::Release);
    CACHE_HEALTH_EPOCH.fetch_add(1, Ordering::AcqRel);
}

/// Disable attachment while startup validation runs without emitting a false damage warning.
pub(in crate::db::valuation) fn begin_store_validation() {
    CACHE_HEALTH.store(UNHEALTHY, Ordering::Release);
    CACHE_HEALTH_EPOCH.fetch_add(1, Ordering::AcqRel);
}

/// Return whether new readers may attach the canonical derived cache.
///
/// Returns:
///     `true` only after startup validation or recovery succeeded.
pub(crate) fn cache_is_healthy() -> bool {
    CACHE_HEALTH.load(Ordering::Acquire) == HEALTHY
}

/// Whether report readers attach the derived cache now, as a revision a caller can compare later.
///
/// A healthy answer is stamped with the health epoch, which every change of health advances: two
/// equal answers mean every reader opened between them attached the cache, not only the readers
/// that happened to open while it looked healthy.
///
/// Returns:
///     The epoch while the cache is attachable; `None` while it is not.
pub fn attach_epoch() -> Option<u64> {
    let before = CACHE_HEALTH_EPOCH.load(Ordering::Acquire);
    let healthy = cache_is_healthy();
    let after = CACHE_HEALTH_EPOCH.load(Ordering::Acquire);
    (healthy && before == after).then_some(before)
}

/// Check one existing cache without creating or mutating it.
///
/// Args:
///     path: Existing valuation database path.
///
/// Returns:
///     `true` for a complete healthy schema, `false` for proven corruption or an invalid schema,
///     and an error description when the check itself could not run conclusively.
fn existing_store_is_healthy(path: &Path) -> Result<bool, String> {
    let uri = sqlite_read_only_uri(path);
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI;
    let mut conn = Connection::open_with_flags(uri, flags)
        .map_err(|error| format!("read-only open failed: {error}"))?;
    crate::db::trace::install_on(&mut conn);
    let check = conn.query_row("PRAGMA main.quick_check(1)", [], |row| {
        row.get::<_, String>(0)
    });
    match check {
        Ok(result) if result == "ok" => {}
        Ok(result) => {
            log::warn!("valuation: quick_check reported: {result}");
            return Ok(false);
        }
        Err(error) if is_corruption(&error) => return Ok(false),
        Err(error) => return Err(format!("quick_check failed: {error}")),
    }
    match validate_store_schema(&conn) {
        Ok(()) => Ok(true),
        Err(error) if is_corruption(&error) => Ok(false),
        Err(rusqlite::Error::SqliteFailure(code, _))
            if code.code != rusqlite::ErrorCode::Unknown =>
        {
            Err(format!("inspect valuation schema failed: {code}"))
        }
        Err(error) => {
            log::warn!("valuation: existing schema is unusable: {error}");
            Ok(false)
        }
    }
}

/// Validate the two reader-facing tables on a direct valuation connection.
///
/// Args:
///     conn: Direct read-only or read-write valuation connection.
///
/// Returns:
///     SQLite success after both schemas and their first reachable rows are readable.
pub(in crate::db::valuation) fn validate_store_schema(conn: &Connection) -> rusqlite::Result<()> {
    validate_schema_with_prefix(conn, "")
}

/// Prove that the report connection's main schema passes SQLite's bounded consistency check.
///
/// Args:
///     conn: Report reader whose integrity must remain fail-closed.
///
/// Returns:
///     Whether `PRAGMA main.quick_check(1)` returned exactly `ok`.
pub(in crate::db::valuation) fn main_is_healthy(conn: &Connection) -> bool {
    matches!(
        conn.query_row("PRAGMA main.quick_check(1)", [], |row| row.get::<_, String>(0)),
        Ok(result) if result == "ok"
    )
}

/// Prove corruption of a derived file that failed before SQLite could attach its schema.
///
/// Args:
///     conn: Healthy report-main candidate.
///     path: Explicit valuation file passed to `ATTACH`.
///     error: Corruption-class attachment failure.
///
/// Returns:
///     `true` only when report main is healthy and read-only derived validation proves damage.
pub(in crate::db::valuation) fn prove_detached_store_corruption(
    conn: &Connection,
    path: &Path,
    error: &rusqlite::Error,
) -> bool {
    is_corruption(error)
        && main_is_healthy(conn)
        && matches!(existing_store_is_healthy(path), Ok(false))
}

/// Missing paths are normal, but inspection errors and substituted links are not.
fn cache_path_exists(path: &Path, valid: fn(&std::fs::Metadata) -> bool) -> Result<bool, String> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if valid(&metadata) => Ok(true),
        Ok(_) => Err(format!("unexpected cache path: {}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("inspect {} failed: {error}", path.display())),
    }
}

/// Remove the main file first. Interruption can leave only orphaned sidecars,
/// which the next open discards before creating a replacement.
pub(super) fn discard_cache(files: &[PathBuf; 3]) -> Result<(), String> {
    for path in files {
        if cache_path_exists(path, std::fs::Metadata::is_file)? {
            std::fs::remove_file(path)
                .map_err(|error| format!("remove {} failed: {error}", path.display()))?;
        }
    }
    Ok(())
}

/// Legacy retirement moved the WAL before the main file. An inaccessible
/// pending directory cannot certify that the live database is still complete.
fn finish_legacy_reset(files: &[PathBuf; 3], pending: &Path) -> Result<(), String> {
    if !cache_path_exists(pending, is_plain_directory)? {
        return Ok(());
    }
    let old = VALUATION_DB_FILE_NAMES.map(|name| pending.join(name));
    let mut interrupted = false;
    for path in &old {
        interrupted |= cache_path_exists(path, std::fs::Metadata::is_file)?;
    }
    if interrupted {
        discard_cache(files)?;
        discard_cache(&old)?;
    }
    let _ = std::fs::remove_dir(pending);
    Ok(())
}

/// Completed archives are independent of the live database. Leave links and
/// unexpected entries alone even when they keep an old directory on disk.
fn discard_legacy_archives(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry
            .file_name()
            .to_str()
            .and_then(|name| name.strip_prefix("valuation-"))
            .and_then(|name| name.rsplit_once('-'))
            .is_some_and(|(stamp, pid)| stamp.parse::<i64>().is_ok() && pid.parse::<u32>().is_ok())
        {
            continue;
        }
        let dir = entry.path();
        if cache_path_exists(&dir, is_plain_directory) == Ok(true) {
            let _ = discard_cache(&VALUATION_DB_FILE_NAMES.map(|name| dir.join(name)));
            let _ = std::fs::remove_dir(dir);
        }
    }
    let _ = std::fs::remove_dir(root);
}

/// Only rebuildable valuation files belong to this recovery path.
pub(in crate::db::valuation) fn open_recoverable_store(
    files: [PathBuf; 3],
    damage_root: &Path,
    pending: &Path,
) -> Result<Connection, String> {
    if cache_path_exists(damage_root, is_plain_directory)? {
        finish_legacy_reset(&files, pending)?;
        discard_legacy_archives(damage_root);
    }
    let path = &files[0];
    let main_exists = cache_path_exists(path, std::fs::Metadata::is_file)?;
    for sidecar in &files[1..] {
        cache_path_exists(sidecar, std::fs::Metadata::is_file)?;
    }
    if !main_exists || !existing_store_is_healthy(path)? {
        discard_cache(&files)?;
    }
    let conn = open_store(path).map_err(|error| format!("initialize fresh store: {error}"))?;
    validate_store_schema(&conn).map_err(|error| format!("validate fresh store: {error}"))?;
    Ok(conn)
}

/// Open the canonical store after validating or retiring every prior live member.
///
/// Existing storage is checked read-only before any journal-mode or schema mutation. A pending
/// retirement always finishes before a replacement may be created.
///
/// Returns:
///     Healthy read-write cache connection, or a diagnostic failure with cache attachment disabled.
pub(crate) fn open_canonical_store() -> Result<Connection, String> {
    let _lifecycle = CACHE_LIFECYCLE
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    begin_store_validation();
    let files = crate::config::paths::valuation_db_files();
    let damage_root = crate::config::paths::damaged_valuation_dir();
    let pending = crate::config::paths::valuation_recovery_pending_dir();
    let conn = open_recoverable_store(files, &damage_root, &pending)?;
    mark_healthy();
    Ok(conn)
}

/// Classify a direct cache operation failure and disable attachment on proven corruption.
///
/// Proven corruption is reported as [`FailureKind::CacheUnhealthy`] rather than a write failure
/// because the two need different responses: an ordinary write error is worth retrying against the
/// same file, while a damaged cache is only cleared by the recovery stage rebuilding it.
///
/// Args:
///     error: SQLite failure from the canonical valuation writer.
///
/// Returns:
///     Stage-less classified cause carrying the diagnostic text.
pub(crate) fn store_fault(error: rusqlite::Error) -> FaultCause {
    let kind = if is_corruption(&error) {
        mark_unhealthy(&error);
        FailureKind::CacheUnhealthy
    } else {
        FailureKind::CacheWrite
    };
    FaultCause::new(kind, error.to_string())
}

/// Open and initialize the historical valuation store.
///
/// Args:
///     path: Canonical or fixture SQLite path.
///
/// Returns:
///     WAL-mode connection with the current schema and indexes.
///
/// Errors:
///     Returns the underlying SQLite error when the file or schema cannot be initialized.
pub(crate) fn open_store(path: &Path) -> rusqlite::Result<Connection> {
    let mut conn = Connection::open(path)?;
    crate::db::wal::enable(&conn)?;
    // The worker writes one transaction per batch. A less frequent checkpoint reduces checkpoint
    // pressure while the fixed SQLite WAL implementation coordinates attached readers.
    conn.pragma_update(None, "wal_autocheckpoint", 8_192)?;
    // A rebuildable cache: NORMAL keeps WAL atomicity and only risks the last commits on power
    // loss, which the worker re-derives from the report rows.
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    // Room for every statement the worker repeats per trade, so none is re-prepared per event.
    conn.set_prepared_statement_cache_capacity(32);
    conn.busy_timeout(Duration::from_secs(3))?;
    // The pending backlog is reconstructible from report rows at startup. Keep it in SQLite's
    // disk-backed temporary store with a bounded page cache instead of retaining every input in
    // a Rust tree throughout an outage. Only a 64-row retry batch enters worker memory.
    conn.execute_batch(
        "PRAGMA temp_store=FILE;
         PRAGMA temp.cache_size=-256;
         CREATE TEMP TABLE deferred_trades (
             source_kind INTEGER NOT NULL, core_uid INTEGER NOT NULL, row_id INTEGER NOT NULL,
             closedate INTEGER NOT NULL, quote_ordinal INTEGER NOT NULL,
             profit_quote REAL NOT NULL, spent_quote REAL, minute_utc INTEGER NOT NULL,
             closed_at_ms INTEGER NOT NULL, ready_at_ms INTEGER NOT NULL,
             PRIMARY KEY(source_kind,core_uid,row_id)
         ) WITHOUT ROWID;
         CREATE INDEX temp.deferred_due ON deferred_trades(ready_at_ms,source_kind,core_uid,row_id);
         CREATE INDEX temp.deferred_rate ON deferred_trades(quote_ordinal,minute_utc);",
    )?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS rates (
             algorithm_version INTEGER NOT NULL,
             quote_ordinal INTEGER NOT NULL,
             minute_utc INTEGER NOT NULL,
             resolved_minute_utc INTEGER NOT NULL,
             rate_usdt REAL NOT NULL,
             price_basis INTEGER NOT NULL,
             provider TEXT NOT NULL,
             symbol TEXT NOT NULL,
             orientation INTEGER NOT NULL,
             candle_open_ms INTEGER NOT NULL,
             candle_close_ms INTEGER NOT NULL,
             leg1_rate REAL NOT NULL,
             leg2_provider TEXT,
             leg2_symbol TEXT,
             leg2_orientation INTEGER,
             leg2_rate REAL,
             fetched_at_ms INTEGER NOT NULL,
             PRIMARY KEY (algorithm_version, quote_ordinal, minute_utc)
         );
         CREATE TABLE IF NOT EXISTS rate_searches (
             algorithm_version INTEGER NOT NULL,
             quote_ordinal INTEGER NOT NULL,
             minute_utc INTEGER NOT NULL,
             searched_through_minute INTEGER NOT NULL,
             next_retry_at_ms INTEGER NOT NULL,
             attempts INTEGER NOT NULL,
             updated_at_ms INTEGER NOT NULL,
             PRIMARY KEY (algorithm_version, quote_ordinal, minute_utc)
         );
         CREATE INDEX IF NOT EXISTS idx_rate_searches_retry
             ON rate_searches (algorithm_version, next_retry_at_ms);
         CREATE TABLE IF NOT EXISTS trade_values (
             source_kind INTEGER NOT NULL,
             core_uid INTEGER NOT NULL,
             row_id INTEGER NOT NULL,
             algorithm_version INTEGER NOT NULL,
             closedate INTEGER NOT NULL,
             quote_ordinal INTEGER NOT NULL,
             profit_quote REAL NOT NULL,
             spent_quote REAL,
             rate_minute_utc INTEGER NOT NULL,
             rate_usdt REAL NOT NULL,
             profit_usdt REAL NOT NULL,
             spent_usdt REAL,
             valued_at_ms INTEGER NOT NULL,
             PRIMARY KEY (source_kind, core_uid, row_id)
         );
         CREATE INDEX IF NOT EXISTS idx_trade_values_inputs
             ON trade_values (algorithm_version, quote_ordinal, rate_minute_utc);",
    )?;
    // Temporary triggers belong to this worker connection, not to the persisted schema. They
    // make a retry update/deletion and its queue deadline one SQLite transaction, including when
    // a successful rate retires the search or a fixture advances a retry without sleeping.
    conn.execute_batch(&format!(
        "CREATE TEMP TRIGGER deferred_search_insert AFTER INSERT ON main.rate_searches
         WHEN NEW.algorithm_version={ALGORITHM_VERSION} BEGIN
           UPDATE deferred_trades SET ready_at_ms=MAX(closed_at_ms,NEW.next_retry_at_ms)
           WHERE quote_ordinal=NEW.quote_ordinal AND minute_utc=NEW.minute_utc;
         END;
         CREATE TEMP TRIGGER deferred_search_update AFTER UPDATE OF next_retry_at_ms ON main.rate_searches
         WHEN NEW.algorithm_version={ALGORITHM_VERSION} BEGIN
           UPDATE deferred_trades SET ready_at_ms=MAX(closed_at_ms,NEW.next_retry_at_ms)
           WHERE quote_ordinal=NEW.quote_ordinal AND minute_utc=NEW.minute_utc;
         END;
         CREATE TEMP TRIGGER deferred_search_delete AFTER DELETE ON main.rate_searches
         WHEN OLD.algorithm_version={ALGORITHM_VERSION} BEGIN
           UPDATE deferred_trades SET ready_at_ms=closed_at_ms
           WHERE quote_ordinal=OLD.quote_ordinal AND minute_utc=OLD.minute_utc;
         END;"
    ))?;
    let user_version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if user_version < STORE_SCHEMA_VERSION {
        match purge_hyperliquid_collisions(&conn) {
            Ok((values, rates)) if values > 0 || rates > 0 => log::warn!(
                "valuation: purged {values} trade values and {rates} rates priced through a \
                 Hyperliquid ticker collision"
            ),
            Ok(_) => {}
            // user_version stays unset, so the purge retries on the next open.
            Err(err) => {
                log::warn!("valuation: Hyperliquid collision purge failed, retry next open: {err}")
            }
        }
    }
    crate::db::trace::install_on(&mut conn);
    Ok(conn)
}

/// `PRAGMA user_version` of `valuation.sqlite`.
///
/// Version 1 means the Hyperliquid ticker-collision purge has run on this file.
const STORE_SCHEMA_VERSION: i64 = 1;

/// Build the SQL predicate matching a rate with a Hyperliquid leg outside the allow-list.
///
/// Hyperliquid symbols are persisted as `BASE/QUOTE`; any such leg whose pair is not made of two
/// distinct `HYPERLIQUID_GENUINE_TICKERS` was produced by a ticker collision.
///
/// Returns:
///     SQL boolean expression over the `rates` columns.
fn hyperliquid_poison_predicate() -> String {
    let tickers = HYPERLIQUID_GENUINE_TICKERS;
    let list = tickers
        .iter()
        .flat_map(|base| {
            tickers
                .iter()
                .filter(move |quote| *quote != base)
                .map(move |quote| format!("'{base}/{quote}'"))
        })
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "(provider='hyperliquid_spot' AND symbol NOT IN ({list})) \
         OR (leg2_provider='hyperliquid_spot' AND leg2_symbol NOT IN ({list}))"
    )
}

/// Drop cached rates priced through a Hyperliquid ticker collision and their trade values.
///
/// Trade values go first so startup reconciliation revalues exactly those rows through the fixed
/// router. Runs in one transaction and stamps `STORE_SCHEMA_VERSION` on success.
///
/// Args:
///     conn: Open valuation store.
///
/// Returns:
///     Deleted trade-value and rate row counts.
///
/// Errors:
///     Returns the underlying SQLite error; the transaction then rolls back.
fn purge_hyperliquid_collisions(conn: &Connection) -> rusqlite::Result<(usize, usize)> {
    let tx = conn.unchecked_transaction()?;
    let values = tx.execute(
        &format!(
            "DELETE FROM trade_values
             WHERE (algorithm_version, quote_ordinal, rate_minute_utc) IN (
                 SELECT algorithm_version, quote_ordinal, minute_utc FROM rates WHERE {}
             )",
            hyperliquid_poison_predicate()
        ),
        [],
    )?;
    let rates = tx.execute(
        &format!("DELETE FROM rates WHERE {}", hyperliquid_poison_predicate()),
        [],
    )?;
    tx.execute_batch(&format!("PRAGMA user_version = {STORE_SCHEMA_VERSION}"))?;
    tx.commit()?;
    Ok((values, rates))
}
