//! What of a market has to be fetched, and what is held already.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use moon_market_record::cut::Conditions;
use moon_market_record::fetch::bulk::{BulkError, Piece, Plan, Source};
use moon_market_record::venue::Venue;
use moon_tape_model::coverage::Coverage;

use super::Exchange;

const DAY_MS: i64 = 86_400_000;

/// Markets asked about at once: small answers, all waiting. As many as `Bulk::plan_many` asks for.
const PLANNERS: usize = 16;

/// A part of the wanted time.
#[derive(Clone, Debug)]
pub(super) enum Segment {
    /// The store holds all of it.
    Held((i64, i64)),
    /// To be fetched, though short stretches of it may be held.
    Fetch(Plan),
}

/// What is to be done for one market.
#[derive(Clone, Debug)]
pub(super) struct Task {
    pub market: String,
    /// The stretches wanted, each cut into its parts, in the order of time.
    pub wanted: Vec<Vec<Segment>>,
}

impl Task {
    pub fn plans(&self) -> impl Iterator<Item = &Plan> {
        let segments = self.wanted.iter().flatten();
        segments.filter_map(|segment| match segment {
            Segment::Fetch(plan) => Some(plan),
            Segment::Held(_) => None,
        })
    }

    pub fn files(&self) -> usize {
        let pieces = self.plans().flat_map(|plan| &plan.pieces);
        let files = pieces.filter(|piece| matches!(piece.source, Source::File(_)));
        files.count()
    }
}

/// How far around a time not read yet the conditions have to look again. What was read before was
/// cut off where that time begins: a shot shortly before it was kept without all of what follows,
/// and one shortly after it was judged without what goes before.
fn margins(conditions: &Conditions) -> (i64, i64) {
    if conditions.keeps_all() {
        return (0, 0);
    }
    let minutes = |of: u32| i64::from(of) * 60_000;
    let shot = 2 * i64::from(conditions.shot.within_s) * 1_000;
    let window = shot.max(conditions.range.over.seconds() * 1_000);
    let (before, after) = (
        minutes(conditions.before_min),
        minutes(conditions.after_min),
    );
    (before.max(after) + window, before + after + window)
}

/// The time to be gone over for what a market of a job has not been read of.
///
/// Args:
///     period: The job's, both ends included, Unix ms.
///     read: What was read already.
pub(super) fn wanted(period: (i64, i64), read: &Coverage, conditions: &Conditions) -> Coverage {
    let (before, after) = margins(conditions);
    let whole = Coverage::one(period);
    let unread = whole.minus(read);
    let wide = unread.spans().iter();
    Coverage::from_spans(wide.map(|&(from, to)| (from - before, to + after))).clip(&whole)
}

/// Cut one wanted stretch into what is held and what is to be fetched.
///
/// A held stretch shorter than a day is no reason to break a plan: the file around it is fetched
/// all the same, once. Neither is one that would have the file of a month fetched twice.
fn segments(
    exchange: &dyn Exchange,
    (venue, market): (Venue, &str),
    span: (i64, i64),
    held: &Coverage,
    now_ms: i64,
    stop: &AtomicBool,
) -> Result<Vec<Segment>, BulkError> {
    let mut holes: Vec<(i64, i64)> = Vec::new();
    for &hole in Coverage::one(span).minus(held).spans() {
        match holes.last_mut() {
            Some(last) if hole.0 - last.1 <= DAY_MS => last.1 = hole.1,
            _ => holes.push(hole),
        }
    }
    let plan = |span: (i64, i64)| exchange.plan(venue, market, span, now_ms, stop);
    let mut plans: Vec<((i64, i64), Plan)> = Vec::new();
    for hole in holes {
        let next = plan(hole)?;
        if let Some((last, before)) = plans.last_mut() {
            let file = file_of(before.pieces.last());
            if file.is_some() && file == file_of(next.pieces.first()) {
                last.1 = hole.1;
                *before = plan(*last)?;
                continue;
            }
        }
        plans.push((hole, next));
    }
    let (mut out, mut from) = (Vec::new(), span.0);
    for ((hole_from, hole_to), plan) in plans {
        if from < hole_from {
            out.push(Segment::Held((from, hole_from - 1)));
        }
        out.push(Segment::Fetch(plan));
        from = hole_to + 1;
    }
    if from <= span.1 {
        out.push(Segment::Held((from, span.1)));
    }
    Ok(out)
}

fn file_of(piece: Option<&Piece>) -> Option<&str> {
    match &piece?.source {
        Source::File(file) => Some(&file.url),
        _ => None,
    }
}

/// Make a market's [`Task`].
///
/// Args:
///     wanted: The time to be gone over.
///     held: What the store holds of it.
pub(super) fn task(
    exchange: &dyn Exchange,
    (venue, market): (Venue, &str),
    wanted: &Coverage,
    held: &Coverage,
    now_ms: i64,
    stop: &AtomicBool,
) -> Result<Task, BulkError> {
    let spans = wanted.spans().iter();
    let cut = spans.map(|&span| segments(exchange, (venue, market), span, held, now_ms, stop));
    Ok(Task {
        market: market.to_owned(),
        wanted: cut.collect::<Result<_, _>>()?,
    })
}

/// Do something for each of many markets, several at a time.
///
/// Returns:
///     The answers in the order of `of`.
pub(super) fn each<T: Sync, R: Send>(of: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let answers = Mutex::new((0..of.len()).map(|_| None).collect::<Vec<_>>());
    std::thread::scope(|scope| {
        for _ in 0..PLANNERS.min(of.len()) {
            scope.spawn(|| {
                while let Some((at, one)) = {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    of.get(at).map(|one| (at, one))
                } {
                    let answer = work(one);
                    answers.lock().unwrap_or_else(PoisonError::into_inner)[at] = Some(answer);
                }
            });
        }
    });
    let answers = answers.into_inner().unwrap_or_else(PoisonError::into_inner);
    answers.into_iter().flatten().collect()
}

#[cfg(test)]
mod tests;
