//! What no cleaning of the file may touch, whoever asks for it: the stretches that belong to a
//! saved collection of tapes, and everything while tapes are being filed for one.
//!
//! The worker asks for the stretches itself, at the moment it is about to delete, on both paths
//! that clean the terminal's file: the retention ([`super::trim`]) and the size ceiling. A caller
//! of either cannot forget them, and a collection saved a second earlier is already counted. Not
//! asked: a row that no longer decodes, which holds no prints for anybody; the one-off repair and
//! the reset of an older layout at open, both older than any collection; and the eviction of a
//! station's tape ([`super::evict`]), which has none.
//!
//! What cannot be told is not deleted: a list that cannot be read, or an insertion under way
//! ([`super::TradeCache::hold_cleaning`]), stops the cleaning of that moment, and the log says why.

use std::sync::{Arc, Weak};

use super::{KeepMap, join_stretches};

/// Reads the stretches a file's cleaning must leave, by exchange and market: of every saved
/// collection for the prints, of every tape held for the prices recorded beside them.
///
/// Called on the thread that owns the file: it must not ask that thread for anything.
pub type SavedStretches = fn() -> anyhow::Result<KeepMap>;

/// For a file no collection is made of: the station's tape, a recorder's own store.
pub(super) fn no_collections() -> anyhow::Result<KeepMap> {
    Ok(KeepMap::new())
}

/// Why nothing is cleaned while a [`CleaningHold`] lives.
pub(super) const HELD_OFF: &str = "tapes are being filed for a collection";

/// Holds every cleaning of the file off for as long as it lives.
///
/// See [`super::TradeCache::hold_cleaning`].
#[derive(Debug)]
#[must_use = "the cleaning is held off only while this lives"]
pub struct CleaningHold(#[allow(dead_code)] Arc<()>);

impl CleaningHold {
    /// A hold and the worker's end of it.
    pub(super) fn new() -> (Self, Weak<()>) {
        let alive = Arc::new(());
        let seen = Arc::downgrade(&alive);
        (Self(alive), seen)
    }
}

/// How the log names a file and whose rows it spares.
#[derive(Clone, Copy)]
pub(crate) struct Words {
    pub(crate) target: &'static str,
    pub(crate) file: &'static str,
    pub(crate) owner: &'static str,
}

/// The worker's own view of what is spared.
///
/// The prices recorded beside the prints are spared under their own ceiling the same way
/// ([`crate::price`]); an insertion's hold is not theirs, since tapes just filed already count.
pub(crate) struct Spared {
    saved: SavedStretches,
    words: Words,
    /// Insertions that asked for no cleaning; a dropped one is over.
    holds: Vec<Weak<()>>,
    /// Whether the log already says that the ceiling deletes nothing, and that it is not met: both
    /// last as long as their cause, and an insert each would repeat them.
    told_unknown: bool,
    told_over: bool,
}

impl Spared {
    /// For the prints' own file, which spares saved collections.
    pub(super) const fn new(saved: SavedStretches) -> Self {
        let words = Words {
            target: super::LOG_TARGET,
            file: "trade cache",
            owner: "saved collections",
        };
        Self::of(saved, words)
    }

    /// For the file `words` name, sparing what `saved` answers.
    pub(crate) const fn of(saved: SavedStretches, words: Words) -> Self {
        Self {
            saved,
            words,
            holds: Vec::new(),
            told_unknown: false,
            told_over: false,
        }
    }

    /// Count an insertion that holds the cleaning off.
    pub(super) fn hold(&mut self, hold: Weak<()>) {
        self.holds.push(hold);
    }

    /// The stretches to spare now; an error when nothing may be deleted.
    fn read(&mut self) -> anyhow::Result<KeepMap> {
        self.holds.retain(|hold| hold.strong_count() > 0);
        anyhow::ensure!(self.holds.is_empty(), "{HELD_OFF}");
        (self.saved)().map_err(|e| e.context(format!("the {} cannot be read", self.words.owner)))
    }

    /// [`Self::read`] for the size ceiling, which has nobody to hand an error to: `None` deletes
    /// nothing, and the reason is logged once until it is gone.
    pub(crate) fn for_ceiling(&mut self) -> Option<KeepMap> {
        match self.read() {
            Ok(kept) => {
                self.told_unknown = false;
                Some(kept)
            }
            Err(error) => {
                if !std::mem::replace(&mut self.told_unknown, true) {
                    log::warn!(
                        target: self.words.target,
                        "{}: over its size ceiling, nothing deleted: {error:#}",
                        self.words.file
                    );
                }
                None
            }
        }
    }

    /// Say once that the ceiling is not met because what is left is spared.
    pub(crate) fn note_ceiling(&mut self, held: i64, limit: i64, kept: &KeepMap) {
        let over = held > limit && !kept.is_empty();
        if over && !self.told_over {
            log::warn!(
                target: self.words.target,
                "{}: {held} bytes held over a ceiling of {limit}: the rest belongs to {} and stays",
                self.words.file,
                self.words.owner
            );
        }
        self.told_over = over;
    }

    /// The ceiling is met: what went wrong before is over, and is said again if it comes back.
    pub(crate) fn met(&mut self) {
        self.told_unknown = false;
        self.told_over = false;
    }

    /// `keep` with every spared stretch in it; an error refuses the whole retention pass.
    pub(super) fn join(&mut self, keep: Arc<KeepMap>) -> rusqlite::Result<Arc<KeepMap>> {
        let saved = self.read().map_err(|error| {
            rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ABORT),
                Some(format!("no cleaning now: {error:#}")),
            )
        })?;
        if saved.is_empty() {
            return Ok(keep);
        }
        let mut joined = Arc::unwrap_or_clone(keep);
        join_stretches(&mut joined, saved);
        Ok(Arc::new(joined))
    }
}

#[cfg(test)]
mod tests;
