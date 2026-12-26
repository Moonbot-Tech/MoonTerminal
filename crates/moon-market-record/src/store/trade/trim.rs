//! Cutting `trades.sqlite` down to what still claims it — the Storage tab's cleanup.
//!
//! A span knows its exchange, its market and its stretch of time, and nothing about the trade
//! it was fetched for: two trades on one market share the stretch between them, and a cluster
//! fetch or a neighbouring window may have filed a span no single trade asked for. So a cleanup
//! is not "delete this trade's prints" — it is a [`KeepMap`]: per `(exchange_key, market)`, the
//! union of the stretches the caller's set of trades still wants (their
//! [`super::super::ReplayWindow::focus_spans`] at the margin in force), built by the caller
//! from the report and from the live catalog. [`trim_progress`] clips every span to it: a span
//! outside the map's coverage goes whole, one that straddles an edge is cut to the pieces
//! inside, one inside stays as it is. Edges only — the stretch between two trades whose
//! stretches overlap is inside the union and is never touched.
//!
//! Both tables are clipped ([`super`]'s "Layout"), a row and its pieces always in one transaction;
//! cut pieces are written packed.
//! Compaction after the delete releases their unused disk pages separately: in small steps on a
//! file that gives pages back ([`super::evict::gives_pages_back`]), by one rewrite of the whole
//! file on one that does not yet, which turns it into the first kind.

use std::sync::atomic::{AtomicU64, Ordering};

use super::{Gone, Table, codec};
use moon_tape_model::coverage::Coverage;
use moon_tape_model::tape::Tick;

pub use crate::ids::KeepMap;

/// Compaction policy after a committed retention delete. A file that gives pages back is shortened
/// in steps under either; they differ in what becomes of one that does not.
#[derive(Clone, Copy, Debug)]
pub enum Compact {
    /// It keeps its length ([`CompactFail::NotShrinkable`]).
    Incremental,
    /// It is rewritten once, where the disk has room, and gives pages back from then on.
    Full,
}

/// A committed delete can succeed even when releasing its disk pages must wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompactFail {
    NoRoom,
    NotShrinkable,
    Deferred,
    Other,
}

/// Shared counters read without waiting for the cache worker.
#[derive(Debug, Default)]
pub struct TrimProgress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    /// Packed bytes gone so far, each part counted once it is committed.
    pub bytes: AtomicU64,
}

/// Durable deletion and its separately reported physical compaction outcome.
#[derive(Debug)]
pub struct TrimOutcome {
    pub report: TrimReport,
    pub compacted: Result<(), CompactFail>,
    pub bytes_before: u64,
    pub bytes_after: u64,
}

/// Read main and WAL lengths; zero means an in-memory or otherwise unknown file size.
pub(super) fn disk_bytes(conn: &rusqlite::Connection) -> u64 {
    let Some(path) = conn.path().filter(|path| !path.is_empty()) else {
        return 0;
    };
    [path.to_string(), format!("{path}-wal")]
        .iter()
        .filter_map(|p| std::fs::metadata(p).ok())
        .map(|m| m.len())
        .sum()
}

/// Release pages after commit; checkpoint contention is a retryable outcome.
pub(super) fn compact(conn: &rusqlite::Connection, policy: Compact) -> Result<(), CompactFail> {
    match policy {
        Compact::Full => {
            if !full_vacuum_has_room(conn) {
                return Err(CompactFail::NoRoom);
            }
            // Until the end of the checkpoint, which writes the whole file once more.
            let _told = super::evict::Rewriting::of(conn);
            conn.execute_batch("VACUUM").map_err(compact_failure)?;
            checkpoint(conn)
        }
        Compact::Incremental => {
            incremental_vacuum(conn, "PRAGMA incremental_vacuum")?;
            checkpoint(conn)
        }
    }
}

/// Release a bounded batch of pages; the cache queue may serve live work before the next step.
///
/// Returns:
///     The pages left; zero once the file is cut.
pub(super) fn compact_step(conn: &rusqlite::Connection) -> Result<i64, CompactFail> {
    incremental_vacuum(conn, "PRAGMA incremental_vacuum(128)")?;
    let remaining: i64 = conn
        .query_row("PRAGMA freelist_count", [], |r| r.get(0))
        .map_err(compact_failure)?;
    if remaining == 0 {
        checkpoint(conn)?;
    }
    Ok(remaining)
}

/// Drain incremental-vacuum rows so both bounded and complete passes actually release pages.
fn incremental_vacuum(conn: &rusqlite::Connection, pragma: &str) -> Result<(), CompactFail> {
    if !super::evict::gives_pages_back(conn).map_err(|_| CompactFail::Other)? {
        return Err(CompactFail::NotShrinkable);
    }
    let vacuum = || -> rusqlite::Result<()> {
        let mut stmt = conn.prepare(pragma)?;
        let mut rows = stmt.query([])?;
        while rows.next()?.is_some() {}
        Ok(())
    };
    vacuum().map_err(compact_failure)
}

/// Preserve the physical-compaction error categories shared by both vacuum paths.
fn compact_failure(error: rusqlite::Error) -> CompactFail {
    match error.sqlite_error_code() {
        Some(rusqlite::ErrorCode::DiskFull) => CompactFail::NoRoom,
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked) => {
            CompactFail::Deferred
        }
        _ => CompactFail::Other,
    }
}

/// A busy checkpoint means deletion committed but physical compaction still needs a retry.
fn checkpoint(conn: &rusqlite::Connection) -> Result<(), CompactFail> {
    let busy: i64 = conn
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))
        .map_err(|_| CompactFail::Other)?;
    if busy == 0 {
        Ok(())
    } else {
        Err(CompactFail::Deferred)
    }
}

/// Counts of the spans, prints and packed bytes a committed retention pass removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TrimReport {
    /// Spans the file held before the pass.
    pub spans_total: u64,
    /// Packed bytes the file held before the pass.
    pub bytes_total: i64,
    /// Spans removed whole.
    pub spans_dropped: u64,
    /// Spans cut down to the pieces inside the map.
    pub spans_cut: u64,
    /// Prints removed, whole spans and cut edges together.
    pub prints_dropped: u64,
    /// Packed bytes removed, whole spans and cut edges together.
    pub bytes_dropped: i64,
}

impl TrimReport {
    /// Whether the pass found nothing to remove.
    pub fn is_empty(&self) -> bool {
        self.spans_dropped == 0 && self.spans_cut == 0
    }
}

/// What the file holds, for the caller building a [`KeepMap`]: which markets, and how far in
/// time — so it reads only the report rows that can claim any of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inventory {
    /// Every distinct `(exchange_key, market)` with at least one span.
    pub keys: Vec<(String, String)>,
    /// Earliest `from_ms` and latest `to_ms` over every span, or `None` for an empty file.
    pub range_ms: Option<(i64, i64)>,
}

/// The file's markets and its time range, over both tables.
pub(super) fn inventory(conn: &rusqlite::Connection) -> rusqlite::Result<Inventory> {
    let mut stmt = conn.prepare(
        "SELECT exchange, market FROM spans UNION SELECT exchange, market FROM packs ORDER BY 1, 2",
    )?;
    let keys = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<Vec<(String, String)>>>()?;
    let range_ms: Option<(i64, i64)> = conn.query_row(
        "SELECT MIN(f), MAX(t) FROM (
             SELECT from_ms AS f, to_ms AS t FROM spans
             UNION ALL SELECT from_ms, to_ms FROM packs
         )",
        [],
        |r| {
            Ok(
                match (r.get::<_, Option<i64>>(0)?, r.get::<_, Option<i64>>(1)?) {
                    (Some(from), Some(to)) => Some((from, to)),
                    _ => None,
                },
            )
        },
    )?;
    Ok(Inventory { keys, range_ms })
}

/// The stretches of every market of the file, over both tables.
///
/// The bounds come off two covering indexes, one with the starts and one with the ends, so no page
/// of the table itself is read: a row with its blob beside it is a page each. The starts and the
/// ends are paired in their own order, and not by the row they came from: what a set of spans
/// covers is the same whichever end is paired with whichever start.
pub(super) fn coverage(conn: &rusqlite::Connection) -> rusqlite::Result<KeepMap> {
    let mut out = KeepMap::new();
    for table in Table::ALL {
        let mut starts = conn.prepare(&bounds_sql(table, "from_ms"))?;
        let mut ends = conn.prepare(&bounds_sql(table, "to_ms"))?;
        let (mut starts, mut ends) = (starts.query([])?, ends.query([])?);
        let mut key = (String::new(), String::new());
        let mut held = Coverage::none();
        while let (Some(start), Some(end)) = (starts.next()?, ends.next()?) {
            let (exchange, market) = (start.get_ref(0)?.as_str()?, start.get_ref(1)?.as_str()?);
            if exchange != key.0 || market != key.1 {
                let done = std::mem::replace(&mut key, (exchange.into(), market.into()));
                file_stretches(&mut out, done, std::mem::take(&mut held));
            }
            held.add((start.get(2)?, end.get(2)?));
        }
        file_stretches(&mut out, key, held);
    }
    Ok(out)
}

/// One bound of every span of a table, in the order [`coverage`] walks it.
fn bounds_sql(table: Table, bound: &str) -> String {
    let table = table.name();
    format!("SELECT exchange, market, {bound} FROM {table} ORDER BY 1, 2, 3")
}

/// Add every stretch of `more` to `out`.
pub fn join_stretches(out: &mut KeepMap, more: KeepMap) {
    for (key, held) in more {
        file_stretches(out, key, held);
    }
}

/// Join one market's stretches to those already known.
fn file_stretches(out: &mut KeepMap, key: (String, String), held: Coverage) {
    if held.is_empty() {
        return;
    }
    let known = out.entry(key).or_default();
    for &span in held.spans() {
        known.add(span);
    }
}

/// One row's bounds, read without its blob.
pub(super) struct RowMeta {
    table: Table,
    rowid: i64,
    exchange: String,
    market: String,
    from_ms: i64,
    to_ms: i64,
    bytes: i64,
    prints: i64,
}

impl RowMeta {
    fn whole(&self) -> Coverage {
        Coverage::one((self.from_ms, self.to_ms))
    }

    /// What of it a map keeps.
    fn kept(&self, keep: &KeepMap) -> Coverage {
        keep.get(&(self.exchange.clone(), self.market.clone()))
            .map(|wanted| part_inside(wanted, (self.from_ms, self.to_ms)))
            .unwrap_or_default()
    }

    /// A row of [`walk_sql`] or [`ahead_sql`].
    fn read(table: Table, r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            table,
            rowid: r.get(0)?,
            exchange: r.get(1)?,
            market: r.get(2)?,
            from_ms: r.get(3)?,
            to_ms: r.get(4)?,
            bytes: r.get(5)?,
            prints: r.get(6)?,
        })
    }
}

/// Rows of one table a retention walk holds in memory at a time.
///
/// The walk used to collect every row of the file before judging the first one: two owned
/// strings and the bounds per row, ~190 bytes each, so a file of tens of millions of rows put
/// gigabytes on the heap for the length of the pass (#1081). Ten thousand rows are ~2 MB.
const WALK_CHUNK: usize = 10_000;

/// Packed bytes one committed part of a cleaning takes out of a file that is shortened in steps.
///
/// SQLite looks for the place of every page it moves along the list of the free ones, so handing
/// back all that a large cleaning frees costs its square: 1.5 ms a page over 4 GB freed at once,
/// 0.04 ms over 1.3 GB (2026-12-25). In parts the list stays short, the file gets shorter as the
/// cleaning goes, and live work waits for a part and not for the whole.
pub(super) const PART_BYTES: i64 = 64 * 1024 * 1024;

/// What a byte of a row that is cut counts for against [`PART_BYTES`]: its prints are unpacked and
/// packed again, where a row that goes whole is only unlinked.
const CUT_COST: i64 = 128;

/// Clip every row in one transaction, publishing progress for a non-blocking caller.
///
/// Args:
///     filed_until_ms: Judge only the rows filed by then, Unix ms; `i64::MAX` for every row.
pub(super) fn trim_progress(
    conn: &rusqlite::Connection,
    keep: &KeepMap,
    filed_until_ms: i64,
    progress: Option<&TrimProgress>,
) -> rusqlite::Result<TrimReport> {
    trim_in_chunks(conn, keep, filed_until_ms, progress, WALK_CHUNK)
}

/// [`trim_progress`] reading `chunk` rows of a table at a time.
fn trim_in_chunks(
    conn: &rusqlite::Connection,
    keep: &KeepMap,
    filed_until_ms: i64,
    progress: Option<&TrimProgress>,
    chunk: usize,
) -> rusqlite::Result<TrimReport> {
    let mut walk = Walk::begin(conn, filed_until_ms, progress)?;
    walk.chunk = chunk;
    walk.clip(conn, keep, i64::MAX, progress)?;
    Ok(walk.report)
}

/// The next rows of a table to judge, off its weights index ([`super::weigh`]): a row that stays
/// costs no page of the table. By exchange, market and start, the last ones first: tapes are filed a
/// market after another, so the rows at the end of the file mostly go first, and it is cut there
/// with little to move.
pub(super) fn walk_sql(table: Table) -> String {
    format!(
        "SELECT rowid, exchange, market, from_ms, to_ms, LENGTH(ticks), {} FROM {} INDEXED BY {}
         WHERE (exchange, market, from_ms) < (?1, ?2, ?3) AND rowid <= ?4 AND updated_ms <= ?5
         ORDER BY exchange DESC, market DESC, from_ms DESC LIMIT ?6",
        table.prints_sql(),
        table.name(),
        table.weights_index()
    )
}

/// The rows of one market that touch a stretch, by the same index.
pub(super) fn ahead_sql(table: Table) -> String {
    format!(
        "SELECT rowid, exchange, market, from_ms, to_ms, LENGTH(ticks), {} FROM {} INDEXED BY {}
         WHERE exchange = ?1 AND market = ?2 AND to_ms >= ?3 AND from_ms <= ?4
         AND rowid <= ?5 AND updated_ms <= ?6",
        table.prints_sql(),
        table.name(),
        table.weights_index()
    )
}

/// A cleaning on its way through the file.
///
/// It judges the rows the file held when it began, and none that was filed between two parts of it. Such
/// a row lies above the highest rowid of the beginning, unless the rows at the top went first and
/// SQLite gave their numbers out again; and it bears a later stamp than any row of then.
pub(super) struct Walk {
    filed_until_ms: i64,
    /// The tables still to walk, the one under way last, each with its highest rowid.
    left: Vec<(Table, i64)>,
    /// The key of the last row judged in the table under way.
    after: (String, String, i64),
    chunk: usize,
    pub(super) report: TrimReport,
}

/// Above every key of a table.
fn above_all() -> (String, String, i64) {
    (char::MAX.into(), String::new(), i64::MAX)
}

impl Walk {
    /// Count what there is to judge, and take the bounds of it.
    pub(super) fn begin(
        conn: &rusqlite::Connection,
        filed_until_ms: i64,
        progress: Option<&TrimProgress>,
    ) -> rusqlite::Result<Self> {
        let mut left = Vec::with_capacity(Table::ALL.len());
        let mut total = 0u64;
        let mut newest_ms = i64::MIN;
        for table in Table::ALL {
            let (rows, last): (i64, Option<(i64, i64)>) = conn.query_row(
                &format!(
                    "SELECT COUNT(*), MAX(rowid), MAX(updated_ms) FROM {} WHERE updated_ms <= ?1",
                    table.name()
                ),
                [filed_until_ms],
                |r| {
                    let (max, newest): (Option<i64>, Option<i64>) = (r.get(1)?, r.get(2)?);
                    Ok((r.get(0)?, max.zip(newest)))
                },
            )?;
            total += rows.max(0) as u64;
            if let Some((max, newest)) = last {
                left.push((table, max));
                newest_ms = newest_ms.max(newest);
            }
        }
        if let Some(p) = progress {
            p.total.store(total, Ordering::Relaxed);
        }
        Ok(Self {
            filed_until_ms: newest_ms,
            left,
            after: above_all(),
            chunk: WALK_CHUNK,
            report: TrimReport::default(),
        })
    }

    /// Whether some row is still to be judged.
    pub(super) fn is_over(&self) -> bool {
        self.left.is_empty()
    }

    /// Judge the next rows in one transaction, until about `budget` packed bytes went.
    ///
    /// Returns:
    ///     How many packed bytes less the file holds.
    pub(super) fn clip(
        &mut self,
        conn: &rusqlite::Connection,
        keep: &KeepMap,
        budget: i64,
        progress: Option<&TrimProgress>,
    ) -> rusqlite::Result<i64> {
        let tx = conn.unchecked_transaction()?;
        self.committed(tx, progress, |walk, part| {
            walk.judge_next(part, keep, budget, progress)
        })
    }

    /// The rows of a stretch that are to go and have not had their turn. Whoever reads the stretch or
    /// files into it between two parts must find what the trim leaves there: such prints would pass
    /// for held, so that a trade that closed meanwhile would get only what lies around them, and then
    /// lose them.
    pub(super) fn condemned(
        &self,
        conn: &rusqlite::Connection,
        keep: &KeepMap,
        market: (&str, &str),
        span: (i64, i64),
    ) -> rusqlite::Result<Vec<RowMeta>> {
        let mut rows = Vec::new();
        for (at, &(table, max)) in self.left.iter().enumerate() {
            let under_way = at + 1 == self.left.len();
            for row in self.rows_ahead(conn, (table, max), market, span)? {
                let judged = (row.exchange.as_str(), row.market.as_str(), row.from_ms)
                    >= (self.after.0.as_str(), self.after.1.as_str(), self.after.2);
                if !(under_way && judged) && row.kept(keep) != row.whole() {
                    rows.push(row);
                }
            }
        }
        Ok(rows)
    }

    /// Judge rows of [`Self::condemned`] now, ahead of their turn.
    ///
    /// Returns:
    ///     How many packed bytes less the file holds.
    pub(super) fn clip_ahead(
        &mut self,
        conn: &rusqlite::Connection,
        keep: &KeepMap,
        rows: Vec<RowMeta>,
        progress: Option<&TrimProgress>,
    ) -> rusqlite::Result<i64> {
        let tx = conn.unchecked_transaction()?;
        self.committed(tx, progress, |walk, part| {
            for row in rows {
                // A row that stays is counted when its turn comes.
                let before = walk.report;
                if part.take(clip_row(&part.tx, keep, &row, &mut walk.report)?, &row) {
                    if let Some(p) = progress {
                        p.done.fetch_add(1, Ordering::Relaxed);
                    }
                } else {
                    walk.report = before;
                }
            }
            Ok(())
        })
    }

    /// Run one part, commit it and tell what went; a part that failed leaves the report as it was.
    fn committed(
        &mut self,
        tx: rusqlite::Transaction<'_>,
        progress: Option<&TrimProgress>,
        judge: impl FnOnce(&mut Self, &mut Part<'_>) -> rusqlite::Result<()>,
    ) -> rusqlite::Result<i64> {
        let before = self.report;
        let mut part = Part {
            tx,
            spent: 0,
            freed: 0,
            gone: Vec::new(),
        };
        let judged = judge(self, &mut part);
        let Part {
            tx, freed, gone, ..
        } = part;
        if let Err(error) = judged.and_then(|()| tx.commit()) {
            self.report = before;
            return Err(error);
        }
        super::filed::note_gone(gone);
        if let Some(p) = progress {
            let bytes = self.report.bytes_dropped - before.bytes_dropped;
            p.bytes.fetch_add(bytes.max(0) as u64, Ordering::Relaxed);
        }
        Ok(freed)
    }

    fn judge_next(
        &mut self,
        part: &mut Part<'_>,
        keep: &KeepMap,
        budget: i64,
        progress: Option<&TrimProgress>,
    ) -> rusqlite::Result<()> {
        while let Some(&(table, max)) = self.left.last().filter(|_| part.spent < budget) {
            let rows = self.next_rows(&part.tx, table, max)?;
            let more = rows.len() == self.chunk;
            for row in rows {
                if let Some(p) = progress {
                    p.done.fetch_add(1, Ordering::Relaxed);
                }
                let clipped = clip_row(&part.tx, keep, &row, &mut self.report)?;
                part.take(clipped, &row);
                // Its pieces, if any, start no earlier than it did, and are behind already.
                self.after = (row.exchange, row.market, row.from_ms);
                if part.spent >= budget {
                    break;
                }
            }
            if !more && part.spent < budget {
                self.left.pop();
                self.after = above_all();
            }
        }
        Ok(())
    }

    /// The rows of a market that touch a stretch, of those the walk is to judge.
    fn rows_ahead(
        &self,
        conn: &rusqlite::Connection,
        (table, max): (Table, i64),
        (exchange, market): (&str, &str),
        (from_ms, to_ms): (i64, i64),
    ) -> rusqlite::Result<Vec<RowMeta>> {
        let of = rusqlite::params![exchange, market, from_ms, to_ms, max, self.filed_until_ms];
        conn.prepare_cached(&ahead_sql(table))?
            .query_map(of, |r| RowMeta::read(table, r))?
            .collect()
    }

    /// The rows after the last one judged, without their blobs.
    fn next_rows(
        &self,
        conn: &rusqlite::Connection,
        table: Table,
        max: i64,
    ) -> rusqlite::Result<Vec<RowMeta>> {
        let (exchange, market, from_ms) = &self.after;
        let from = rusqlite::params![
            exchange,
            market,
            from_ms,
            max,
            self.filed_until_ms,
            self.chunk as i64
        ];
        conn.prepare_cached(&walk_sql(table))?
            .query_map(from, |r| RowMeta::read(table, r))?
            .collect()
    }
}

/// One transaction of a cleaning.
struct Part<'a> {
    tx: rusqlite::Transaction<'a>,
    /// What the work counts for against [`PART_BYTES`].
    spent: i64,
    /// How many packed bytes less the file holds.
    freed: i64,
    gone: Vec<Gone>,
}

impl Part<'_> {
    /// Count what was done to a row; false where nothing was.
    fn take(&mut self, clipped: Option<Clipped>, row: &RowMeta) -> bool {
        let Some(clipped) = clipped else {
            return false;
        };
        self.spent = self.spent.saturating_add(clipped.cost);
        self.freed += clipped.freed;
        // Past what is remembered the readers are only told that something went.
        if self.gone.len() <= super::filed::REMEMBERED {
            let gone = clipped.gone.spans().iter();
            self.gone.extend(gone.map(|&(from_ms, to_ms)| Gone {
                exchange: row.exchange.clone(),
                market: row.market.clone(),
                from_ms,
                to_ms,
            }));
        }
        true
    }
}

/// A row that did not stay as it was.
struct Clipped {
    /// What the work counts for against [`PART_BYTES`].
    cost: i64,
    /// How many packed bytes less the file holds.
    freed: i64,
    /// Where its prints went.
    gone: Coverage,
}

/// Judge one row against `keep` inside the caller's transaction: drop it outside the map, cut a
/// straddler to its pieces inside, leave the rest.
///
/// Returns:
///     What was done; `None` for a row that stays as it is.
fn clip_row(
    tx: &rusqlite::Transaction<'_>,
    keep: &KeepMap,
    row: &RowMeta,
    report: &mut TrimReport,
) -> rusqlite::Result<Option<Clipped>> {
    report.spans_total += 1;
    report.bytes_total += row.bytes;
    let (own, kept) = (row.whole(), row.kept(keep));
    if kept == own {
        return Ok(None);
    }
    let whole = |report: &mut TrimReport| {
        report.spans_dropped += 1;
        report.bytes_dropped += row.bytes;
        report.prints_dropped += row.prints.max(0) as u64;
        Clipped {
            cost: row.bytes,
            freed: row.bytes,
            gone: own.clone(),
        }
    };
    if kept.is_empty() {
        tx.prepare_cached(row.table.delete_sql())?
            .execute([row.rowid])?;
        return Ok(Some(whole(report)));
    }
    let (blob, source, updated_ms): (Vec<u8>, i64, i64) = tx
        .prepare_cached(&format!(
            "SELECT ticks, source, updated_ms FROM {} WHERE rowid = ?1",
            row.table.name()
        ))?
        .query_row([row.rowid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    // The row goes first: the first piece usually starts where the row did, and the key
    // is `(exchange, market, from_ms)`.
    tx.prepare_cached(row.table.delete_sql())?
        .execute([row.rowid])?;
    let ticks = match row.table.decode(&blob, row.prints) {
        Ok(ticks) => ticks,
        Err(e) => {
            // Unreadable is unkeepable: it goes whole, and the next request refetches.
            log::warn!(
                target: legacy_log_target!("trim"),
                "trade cache cleanup: a {} span of {}/{} does not decode ({e}), dropped whole",
                row.table.name(),
                row.exchange,
                row.market
            );
            return Ok(Some(whole(report)));
        }
    };
    let mut kept_bytes = 0i64;
    let mut kept_prints = 0i64;
    for &(from_ms, to_ms) in kept.spans() {
        let (prints, piece) = cut_piece(&ticks, (from_ms, to_ms));
        kept_prints += prints;
        kept_bytes += piece.len() as i64;
        tx.prepare_cached(
            "INSERT INTO packs(exchange, market, from_ms, to_ms, ticks, prints, source, updated_ms)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )?
        .execute(rusqlite::params![
            row.exchange,
            row.market,
            from_ms,
            to_ms,
            piece,
            prints,
            source,
            updated_ms
        ])?;
    }
    report.spans_cut += 1;
    report.bytes_dropped += (row.bytes - kept_bytes).max(0);
    report.prints_dropped += (ticks.len() as i64 - kept_prints).max(0) as u64;
    Ok(Some(Clipped {
        cost: row.bytes.saturating_mul(CUT_COST),
        freed: row.bytes - kept_bytes,
        gone: own.minus(&kept),
    }))
}

/// What of `held` lies inside one inclusive span. A market may be kept in thousands of stretches,
/// so the ones that reach the span are found and not walked to.
pub(super) fn part_inside(held: &Coverage, (from_ms, to_ms): (i64, i64)) -> Coverage {
    let spans = held.spans();
    let first = spans.partition_point(|&(_, end)| end < from_ms);
    let last = spans.partition_point(|&(start, _)| start <= to_ms);
    let inside = spans.get(first..last).unwrap_or_default();
    Coverage::from_spans(inside.iter().map(|&(s, e)| (s.max(from_ms), e.min(to_ms))))
}

/// A stretch cut out of a row, the way the file takes it: how many prints, and their bytes.
fn cut_piece(ticks: &[Tick], (from_ms, to_ms): (i64, i64)) -> (i64, Vec<u8>) {
    let inside = ticks_within(ticks, from_ms, to_ms);
    (inside.len() as i64, codec::encode(&inside))
}

/// The prints of `ticks` stamped inside `[from_ms, to_ms]`, in their stored order.
///
/// A linear pass, not a binary search: it runs only over the spans a cleanup actually cuts,
/// and it does not lean on the prints being sorted — `insert_span` sorts what it packs, but a
/// pass that would misfile a print on an unsorted row is not worth the microseconds.
fn ticks_within(ticks: &[Tick], from_ms: i64, to_ms: i64) -> Vec<Tick> {
    ticks
        .iter()
        .copied()
        .filter(|t| {
            let time_ms = t.time_ms as i64;
            time_ms >= from_ms && time_ms <= to_ms
        })
        .collect()
}

#[cfg(test)]
mod tests;

/// Apply the shared two-copy VACUUM budget to file databases; memory databases need no disk.
fn full_vacuum_has_room(conn: &rusqlite::Connection) -> bool {
    let Some(path) = conn
        .path()
        .filter(|path| !path.is_empty())
        .map(std::path::Path::new)
    else {
        return true;
    };
    crate::disk::vacuum_has_room(path)
}
