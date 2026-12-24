//! "Search all" over the Entry and the Exit group at once (LinKvo, 2026-09-25): every entry point
//! the descent visits is scored by a whole descent of the exit under it, so a point is judged with
//! the exit that suits it rather than with the one that suited the point before.
//!
//! One descent over both groups turns one field at a time, and a move of the entry is then judged
//! under the exit tuned for the OLD entry: a better entry that needs its own exit reads as worse,
//! is refused, and the exit settles around the entry it started from (the bench of 2026-09-25,
//! `ENTRY_EXIT_TUNER.md` §11). Nesting the exit under each entry point is what reaches it.
//!
//! The price is the product: every entry point costs a whole exit descent. Two things keep it
//! down without changing what a point scores. The exit descent of an entry point starts from the
//! exit found under the best entry point so far — the neighbour's exit is the nearest start there
//! is, and a start near the answer converges in a pass or two. And an entry point is scored once
//! per restart: the exit found under it is kept ([`ExitCache`]). Not across restarts: each walks
//! from its own start, and an exit found from another restart's start would cap an entry point at
//! what that start could reach. An entry point the corridor rules refuse is refused before its exit
//! is searched: those rules read the entry alone. With the screen on ([`super::screen`]), only the
//! few entry moves of each step that score best under the exit found so far get an exit descent.
//!
//! The two descents walk by different scores ([`super::candidate`]): the exit under an entry point
//! by one that closes deals first and earns second, so it can walk the deals an entry leaves open
//! back inside the tape; the entry points, and the screen among them, by what entry and exit make
//! together on the deals they closed.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use super::screen::{Screen, Screened};
use super::{Evaluate, Hinted, Point, Walked, better_score, coupled, descend};
use crate::metrics::Tally;
use crate::threshold_search::SearchHandle;
use crate::ticks::params::TickParam;
use crate::ticks::params::range::Grids;

/// An entry point in one spelling whatever order its fields were set in.
type EntryKey = Vec<(&'static str, String)>;

fn key_of(point: &Point) -> EntryKey {
    let mut key: EntryKey = point.iter().map(|(k, v)| (*k, v.clone())).collect();
    key.sort();
    key
}

/// The exit found under each entry point one restart scored, and what the two scored together.
#[derive(Default)]
struct ExitCache {
    found: Mutex<HashMap<EntryKey, (Option<Tally>, Point)>>,
}

impl ExitCache {
    fn get(&self, key: &EntryKey) -> Option<(Option<Tally>, Point)> {
        self.found
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .cloned()
    }

    fn put(&self, key: EntryKey, found: (Option<Tally>, Point)) {
        self.found
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, found);
    }
}

/// What one nested descent walks and how: the two groups' fields in the order this restart visits
/// them, the moves each group makes, and what refuses an entry point outright.
pub(super) struct Nested<'a, 'c> {
    pub grids: &'a Grids,
    /// Where each number field starts on its grid (`deps::dependents_of`).
    pub start: &'a HashMap<&'static str, usize>,
    /// The Entry group's fields, the outer descent's.
    pub entry: &'a [&'static TickParam],
    /// The Exit group's fields, the inner descent's.
    pub exit: &'a [&'static TickParam],
    /// The Entry fields that move in pairs (`descend`).
    pub pairs: &'a [&'static TickParam],
    /// The coupling of the entry fields — none of them is in the Delta Modifiers section, so it
    /// couples nothing; it keeps the exit's diagonals out of the outer descent.
    pub entry_coupling: &'a coupled::Coupling<'c>,
    /// The coupling of the exit fields, the Delta Modifiers section's.
    pub exit_coupling: &'a coupled::Coupling<'c>,
    pub min_n: i64,
    pub max_passes: usize,
    pub handle: &'a SearchHandle,
    /// Whether an entry point is out before its exit is searched — the corridor rules, which
    /// read the entry alone; the search counts the refusal there.
    pub refused: &'a (dyn Fn(&Point) -> bool + Sync),
    /// Entry points scored by an exit descent of their own, over every restart.
    pub searched: &'a AtomicUsize,
    /// Whether the entry moves of each step are screened first, under the exit of the best entry
    /// point so far ([`super::screen`]).
    pub screen: bool,
    /// Whether two entry points come to the same entry on every strategy — a move the screen
    /// skips: a field the point leaves at the strategies' value, set to that value, moves nothing.
    pub same_entry: &'a (dyn Fn(&Point, &Point) -> bool + Sync),
}

/// The descent of one restart over both groups, from `point`: the outer descent walks the entry
/// fields, and scores each entry point by an inner descent of the exit fields under it.
///
/// Args:
///     point: The restart's start — its entry fields start the outer descent, its exit fields
///         the first inner one.
///     nested: What to walk and how.
///     inner: The score the exit descent under an entry point walks by, of a whole point.
///     outer: The score an entry point is ranked by — the outer descent's and the screen's — of
///         the whole point, the entry with the exit found under it.
///
/// Returns:
///     Where it stopped — the entry and the exit found under it, with the entry's `outer`
///     score — or `None` when the run was stopped.
pub(super) fn descend_nested(
    point: Point,
    nested: &Nested<'_, '_>,
    inner: &(dyn Evaluate + Sync),
    outer: &(dyn Evaluate + Sync),
) -> Option<Walked> {
    let is_exit = |key: &str| nested.exit.iter().any(|f| f.key == key);
    let (exit, entry): (Point, Point) = point.into_iter().partition(|(key, _)| is_exit(key));
    // The exit found under the best entry point so far, with that point's score: where the next
    // entry point's exit descent starts. The outer descent keeps a point only when it beats the
    // score, so the best so far is the point it stands on.
    let warm: Mutex<(Option<Tally>, Point)> = Mutex::new((None, exit));
    // The entry point the outer descent stands on: the best so far, as `warm` is.
    let stands: Mutex<Point> = Mutex::new(entry.clone());
    let cache = ExitCache::default();
    // A point better than the best so far hands its exit on.
    let keep_if_best = |score: &Option<Tally>, found: &Point, entry: &Point| {
        let mut best = warm.lock().unwrap_or_else(PoisonError::into_inner);
        if better_score(score, &best.0, nested.min_n) {
            *best = (score.clone(), found.clone());
            *stands.lock().unwrap_or_else(PoisonError::into_inner) = entry.clone();
        }
    };
    // An entry point under the exit of the best entry point so far.
    let under_warm = |entry: &Point| -> Point {
        let mut full = warm
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .1
            .clone();
        full.extend(entry.iter().map(|(k, v)| (*k, v.clone())));
        full
    };
    let score_entry = |entry: &Point| -> Option<Tally> {
        if (nested.refused)(entry) {
            return None;
        }
        let key = key_of(entry);
        // Scored before in this restart, and offered as the best then.
        if let Some((score, _)) = cache.get(&key) {
            return score;
        }
        let start = under_warm(entry);
        // A stop inside reads here as a refused point; the outer descent notices the stop at its
        // next field and answers nothing.
        let walked = descend(
            start,
            nested.grids,
            nested.exit,
            &[],
            nested.exit_coupling,
            nested.start,
            inner,
            None,
            nested.min_n,
            nested.max_passes,
            nested.handle,
        )?;
        nested.searched.fetch_add(1, Ordering::Relaxed);
        nested.handle.record_point();
        // The entry is ranked by the whole point the exit descent stopped on, read the outer way:
        // the inner score is a walk's, not a result.
        let score = outer.score(&walked.point);
        let found: Point = walked
            .point
            .into_iter()
            .filter(|(key, _)| is_exit(key))
            .collect();
        keep_if_best(&score, &found, entry);
        cache.put(key, (score.clone(), found));
        score
    };
    // The screen's score of an entry point: one replay under the exit of the best entry point so
    // far, the exit the point the descent stands on was scored with. A point the corridor refuses
    // scores nothing whole either, one scored whole earlier in this restart is known to lose — the
    // descent stands on the best it scored — and one that comes to the entry it stands on is no
    // move, so none of them takes a place among the kept.
    let quick_entry = |entry: &Point| -> Screened {
        let unmoved = || {
            let stands = stands
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            (nested.same_entry)(entry, &stands)
        };
        if (nested.refused)(entry) || cache.get(&key_of(entry)).is_some() || unmoved() {
            return Screened::Skip;
        }
        Screened::Scored(outer.score(&under_warm(entry)))
    };
    let screen: Option<&Screen<'_>> = nested.screen.then_some(&quick_entry);
    // The entry points a step of the outer descent asks for are read under the exit found so far,
    // by the screen and as the start of each one's own exit descent.
    let score_entry = Hinted {
        score: score_entry,
        ahead: |groups: &mut dyn Iterator<Item = Vec<Point>>| {
            outer.ahead(&mut groups.map(|entries| {
                entries
                    .iter()
                    .filter(|entry| cache.get(&key_of(entry)).is_none())
                    .map(under_warm)
                    .collect()
            }));
        },
    };
    let walked = descend(
        entry,
        nested.grids,
        nested.entry,
        nested.pairs,
        nested.entry_coupling,
        nested.start,
        &score_entry,
        screen,
        nested.min_n,
        nested.max_passes,
        nested.handle,
    )?;
    // The exit scored with the entry the descent stopped on; a refused one never ran its own, and
    // keeps the last exit found.
    let exit = cache
        .get(&key_of(&walked.point))
        .map(|(_, exit)| exit)
        .unwrap_or_else(|| {
            warm.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .1
                .clone()
        });
    let mut point = walked.point;
    point.extend(exit);
    Some(Walked { point, ..walked })
}

#[cfg(test)]
mod tests;
