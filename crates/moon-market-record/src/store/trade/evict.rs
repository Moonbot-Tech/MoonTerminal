//! Eviction for free disk space: the station's tape file gives room back to the server
//! (`docs-internal/STATION.md` §1 п. 7, §4.9 п. 4). The mode a file needs to give pages back at all
//! is here too, for the terminal's file as well ([`super::trim`] releases the pages there).
//!
//! A row deleted from SQLite leaves a free page inside the file, not free space on the disk: the
//! file keeps its length, and a disk short of space stays short however much is deleted. So a file
//! that evicts for the disk is kept with `auto_vacuum = INCREMENTAL`, and every eviction hands its
//! freed pages back to the filesystem (`incremental_vacuum`, then a checkpoint that cuts the file
//! in WAL mode) — the next look at the disk sees the room it made. A file that is not in that mode
//! (its one `VACUUM` at open failed — it needs about the file's size free) evicts nothing: rows
//! deleted there would give the disk nothing back and only lose the tape. The switch is not tried
//! again here: a `VACUUM` on a disk already short is the last thing it needs; the next start tries.

use std::sync::atomic::{AtomicUsize, Ordering};

use rusqlite::Connection;

/// `PRAGMA auto_vacuum` of a file that gives pages back on request.
const INCREMENTAL: i64 = 2;

/// How many files are being rewritten into that mode now.
static REWRITTEN: AtomicUsize = AtomicUsize::new(0);

/// Whether a file of an older build is being rewritten so that it can give pages back: once in its
/// life, a quarter of an hour for tens of gigabytes, and its owner answers nobody meanwhile.
pub fn is_rewriting() -> bool {
    REWRITTEN.load(Ordering::Acquire) > 0
}

/// Tells of a rewrite for as long as it lives.
pub(super) struct Rewriting(());

impl Rewriting {
    /// To be held over a `VACUUM`; `None` for a file in the mode already, whose rewrite turns
    /// nothing.
    pub(super) fn of(conn: &Connection) -> Option<Self> {
        if gives_pages_back(conn).unwrap_or(true) {
            return None;
        }
        REWRITTEN.fetch_add(1, Ordering::AcqRel);
        Some(Self(()))
    }
}

impl Drop for Rewriting {
    fn drop(&mut self) {
        REWRITTEN.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Make `conn`'s file able to give pages back: `auto_vacuum = INCREMENTAL`, and a `VACUUM` once
/// for a file made without it — SQLite takes the mode only when it rebuilds the file.
///
/// Errors:
///     Any SQLite failure; the file then evicts nothing until a later start switches it.
pub(super) fn make_shrinkable(conn: &Connection) -> rusqlite::Result<()> {
    ask_shrinkable(conn)?;
    if !gives_pages_back(conn)? {
        let _told = Rewriting::of(conn);
        crate::sqlite::wal::vacuum(conn)?;
    }
    Ok(())
}

/// Ask for the mode without paying for it: a file with nothing in it yet takes it at once, any
/// other at the next `VACUUM` this connection runs, whatever that one is for.
pub(super) fn ask_shrinkable(conn: &Connection) -> rusqlite::Result<()> {
    if !gives_pages_back(conn)? {
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
    }
    Ok(())
}

/// Whether the file is in the mode that hands freed pages back a part at a time.
pub(super) fn gives_pages_back(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row("PRAGMA auto_vacuum", [], |r| r.get::<_, i64>(0))
        .map(|mode| mode == INCREMENTAL)
}

/// What one eviction did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Evicted {
    /// Rows gone and their pages handed back; `shrunk` is whether the checkpoint that cuts the
    /// file ran (a reader kept it busy otherwise — the next one cuts it).
    Freed { held: i64, shrunk: bool },
    /// The file cannot give pages back, so nothing was deleted.
    NotShrinkable,
}

/// Drop the spans written longest ago until `bytes` packed bytes are gone — or nothing is left —
/// and give the freed pages back to the filesystem. The deletes and the page hand-back are one
/// transaction: rows never go without their pages.
///
/// Args:
///     conn: The open connection, outside any transaction.
///     held: Packed bytes the file holds now.
///     bytes: Packed bytes to free.
pub(super) fn evict_oldest(conn: &Connection, held: i64, bytes: i64) -> rusqlite::Result<Evicted> {
    if !gives_pages_back(conn)? {
        return Ok(Evicted::NotShrinkable);
    }
    let tx = conn.unchecked_transaction()?;
    let ceiling = Some(held.saturating_sub(bytes).max(0));
    // The station's tape: no collection is made of it.
    let mut gone = Vec::new();
    let kept = super::KeepMap::new();
    let after = super::trim_to_ceiling(&tx, held, ceiling, None, &kept, &mut gone)?;
    {
        let mut stmt = tx.prepare("PRAGMA incremental_vacuum")?;
        let mut rows = stmt.query([])?;
        while rows.next()?.is_some() {}
    }
    tx.commit()?;
    super::filed::note_gone(gone);
    // `(busy, log frames, checkpointed frames)`: busy is a row, not an error. The connection's
    // busy timeout already waits for a reader (the station's pull of the tape); one still reading
    // after it leaves the cut to the next checkpoint.
    let shrunk = conn
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
            r.get::<_, i64>(0)
        })
        .is_ok_and(|busy| busy == 0);
    Ok(Evicted::Freed {
        held: after,
        shrunk,
    })
}

#[cfg(test)]
mod tests;
