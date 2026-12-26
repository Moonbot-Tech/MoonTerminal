//! A collection's prints held against conditions: which stretches of it are worth keeping, and what
//! they weigh. Nothing is written.
//!
//! A run of the cutter is a whole stored tape from its first print, the part before the collection's
//! stretch included: the windows of volume are then as full as they were on the way from an exchange,
//! and the same period cut either way comes to the same stretches. What is found is then clipped to
//! what the collection holds.
//!
//! Markets know nothing of each other and are judged several at a time, each thread with the file
//! opened for itself; what comes of them is put together in the markets' own order, so it is the same
//! on any number of threads. The file is read past the store's thread, which serves the charts
//! meanwhile, one row at a time: of 20 GB no more is in memory than a stretch for each thread.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use moon_core::db::backtest_sets::{RUN_UP_MS, SetMarket, Stretch};
use moon_core::market::ChartCandle;
use moon_core::market::cut::{Conditions, Cutter};
use moon_core::market::share::Step;
use moon_core::market::tape_weights::reading_threads;
use moon_core::market::trade_replay::trade_cache::{KeepMap, TapeFile, part_of};
use moon_core::market::trade_replay::venue_caps::TickValue;
use moon_core::market::trade_replay::{Coverage, units};

const BAR_MS: i64 = 5 * 60_000;

/// What came of it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Found {
    pub(super) by: Conditions,
    /// What is kept.
    pub(super) kept: Vec<Stretch>,
    /// What of the collection is not, of the markets that were judged.
    pub(super) gone: BTreeMap<SetMarket, Coverage>,
    /// The tapes that were judged.
    pub(super) tapes: usize,
    /// What the kept stretches weigh, and what the collection does: packed bytes, by the rule the
    /// weights of the sets go by.
    pub(super) bytes: i64,
    pub(super) of_bytes: i64,
    /// The markets that could not be judged. All that is held of them stays with the collection.
    pub(super) refused: Vec<(SetMarket, Refusal)>,
    /// The tapes whose volume before them is not known whole, for want of candles.
    pub(super) blind: usize,
    /// The collection's stretches the store no longer holds whole.
    pub(super) missing: usize,
}

/// Why a market could not be judged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Refusal {
    /// What its contracts are worth is not known, and a condition is on volume.
    Unsized,
    /// Its prints are not in the order of time.
    Disordered,
}

/// What the prints alone do not tell.
pub(super) struct Beside<'a> {
    /// What a contract of a market is worth; `None` where nobody knows.
    pub(super) worth: &'a (dyn Fn(&SetMarket) -> Option<TickValue> + Sync),
    /// A market's five-minute candles of a day and more before a moment, ascending.
    pub(super) before: &'a (dyn Fn(&SetMarket, i64) -> Vec<ChartCandle> + Sync),
}

/// Told how far a count is; `false` ends it.
pub(super) type Told<'a> = &'a (dyn Fn(Step) -> bool + Sync);

/// One market of the collection.
struct Lot {
    at: SetMarket,
    /// What the collection names of it, and what of that is held.
    named: Coverage,
    held: Coverage,
    /// The tapes under it, each from its first print to the last one that is asked about.
    runs: Vec<(i64, i64)>,
}

impl Lot {
    /// Milliseconds of tape to read.
    fn length_ms(&self) -> i64 {
        self.runs.iter().map(|(from, until)| until - from + 1).sum()
    }
}

/// Lay the collection's stretches on the tapes of the file.
fn lots(of: &[Stretch], stored: &KeepMap) -> Vec<Lot> {
    let mut named: BTreeMap<&SetMarket, Vec<(i64, i64)>> = BTreeMap::new();
    for Stretch { at, from_ms, to_ms } in of {
        named.entry(at).or_default().push((*from_ms, *to_ms));
    }
    let lot = |(at, spans): (&SetMarket, Vec<(i64, i64)>)| {
        let named = Coverage::from_spans(spans);
        let tapes = stored.get(&(at.exchange.clone(), at.market.clone()));
        let tapes = tapes.cloned().unwrap_or_default();
        let held = named.clip(&tapes);
        let runs = tapes.spans().iter().filter_map(|&(from, to)| {
            let (_, until) = held.clip(&Coverage::one((from, to))).hull()?;
            Some((from, until))
        });
        Lot {
            at: at.clone(),
            runs: runs.collect(),
            named,
            held,
        }
    };
    named.into_iter().map(lot).collect()
}

/// Stretches with what is protected, and weighs, before each of them.
fn run_up_to(of: &Coverage) -> Coverage {
    let spans = of.spans().iter();
    Coverage::from_spans(spans.map(|&(from, to)| (from.saturating_sub(RUN_UP_MS), to)))
}

/// Why a market was left.
enum Left {
    Refused(Refusal),
    Stopped,
}

/// What the threads of one count share.
struct Count<'a> {
    by: &'a Conditions,
    beside: Beside<'a>,
    step: Told<'a>,
    /// Milliseconds of tape read by all of them, and to read.
    done_ms: Mutex<i64>,
    total_ms: i64,
    /// It is over before its end: told so, or for an error.
    is_over: AtomicBool,
}

impl Count<'_> {
    /// So much more is read; whether to go on.
    fn read(&self, ms: i64) -> bool {
        // Told under the lock: of two threads the later one tells of more.
        let mut done = self.done_ms.lock().unwrap_or_else(PoisonError::into_inner);
        *done += ms;
        if self.is_over.load(Ordering::Relaxed) {
            return false;
        }
        let goes_on = (self.step)(Step {
            done: (*done).max(0) as usize,
            total: self.total_ms.max(1) as usize,
        });
        if !goes_on {
            self.is_over.store(true, Ordering::Relaxed);
        }
        goes_on
    }
}

/// Ends the count where its thread panics: the others have nothing to go on for, and would for minutes.
struct EndsWithPanic<'a>(&'a AtomicBool);

impl Drop for EndsWithPanic<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.store(true, Ordering::Relaxed);
        }
    }
}

/// One thread of a count.
struct Sift<'a> {
    count: &'a Count<'a>,
    file: TapeFile,
    /// Of the market at hand.
    blind: usize,
}

/// What came of one market.
#[derive(Default)]
struct Judged {
    kept: Coverage,
    gone: Coverage,
    tapes: usize,
    bytes: i64,
    of_bytes: i64,
    refused: Option<Refusal>,
    blind: usize,
    missing: usize,
}

impl Sift<'_> {
    /// Whether any of the conditions is on volume, for which the quantities have to be in coins.
    fn asks_volume(&self) -> bool {
        self.count.by.looks_back_ms() > 0
    }

    /// The candles before a tape, and whether they fill the longest window.
    fn before(&mut self, at: &SetMarket, from_ms: i64) -> Vec<ChartCandle> {
        if !self.asks_volume() {
            return Vec::new();
        }
        let rows = (self.count.beside.before)(at, from_ms);
        let first = from_ms - self.count.by.looks_back_ms();
        let there = |row: &&ChartCandle| {
            let open_ms = row.t_open_ms as i64;
            // One of coins without their money tells the cutter nothing.
            let is_told = row.quote_volume > 0.0 || row.volume == 0.0;
            is_told && open_ms + BAR_MS > first && open_ms < from_ms
        };
        let needed = (from_ms - 1).div_euclid(BAR_MS) - first.div_euclid(BAR_MS) + 1;
        self.blind += usize::from((rows.iter().filter(there).count() as i64) < needed);
        rows
    }

    /// The stretches of a market that are kept, and all that was read of it: a cleaning under way cuts
    /// rows anew, and one that was listed may not be there when its turn comes.
    fn market(&mut self, lot: &Lot) -> anyhow::Result<Result<[Coverage; 2], Left>> {
        let SetMarket { exchange, market } = &lot.at;
        let worth = match self.asks_volume() {
            true => (self.count.beside.worth)(&lot.at),
            // The shape of the price is the same in any unit.
            false => Some(TickValue::Unknown),
        };
        let Some(worth) = worth else {
            return Ok(Err(Left::Refused(Refusal::Unsized)));
        };
        let mut cutter = Cutter::new(self.count.by);
        let mut kept = Vec::new();
        let mut read = Vec::new();
        for &(from_ms, until_ms) in &lot.runs {
            let before = self.before(&lot.at, from_ms);
            cutter.begin(from_ms, &before);
            let mut read_to = from_ms - 1;
            for span in self.file.spans(exchange, market, from_ms, until_ms)? {
                let mut span = span?;
                if span.from_ms > read_to + 1 {
                    // What follows a hole would be judged without what came before it. It is not
                    // judged at all, and stays with the collection as what was not read.
                    break;
                }
                if self.asks_volume() && !units::to_coins(&mut span.ticks, span.source, worth) {
                    return Ok(Err(Left::Refused(Refusal::Unsized)));
                }
                let asked = |tick: &moon_core::feed::types::Tick| tick.time_ms as i64 <= until_ms;
                let prints = &span.ticks[..span.ticks.partition_point(asked)];
                if let Err(back) = cutter.push(prints) {
                    log::warn!("[x] tapes: {exchange}/{market} cannot be cut: {back}");
                    return Ok(Err(Left::Refused(Refusal::Disordered)));
                }
                let pieces = cutter.take_pieces();
                kept.extend(pieces.iter().map(|piece| (piece.from_ms, piece.to_ms)));
                let read_ms = span.to_ms.min(until_ms) - span.from_ms + 1;
                read_to = span.to_ms;
                read.push((span.from_ms, span.to_ms));
                if !self.count.read(read_ms) {
                    return Ok(Err(Left::Stopped));
                }
            }
            cutter.end_run();
            let pieces = cutter.take_pieces();
            kept.extend(pieces.iter().map(|piece| (piece.from_ms, piece.to_ms)));
        }
        // The pieces of one stretch touch and are one again; what lies off the collection is none of
        // it, and what is left of a stretch at its edge may be too short by now. Of a moment just off
        // the collection what is kept around it may still reach inside.
        let kept = Coverage::from_spans(kept).clip(&lot.held);
        let shortest_ms = i64::from(self.count.by.shortest_min) * 60_000;
        let long = |&&(from, to): &&(i64, i64)| to - from >= shortest_ms;
        let kept = Coverage::from_spans(kept.spans().iter().filter(long).copied());
        Ok(Ok([kept, Coverage::from_spans(read)]))
    }

    /// What two parts of a market weigh.
    fn weigh(&mut self, at: &SetMarket, parts: [&Coverage; 2]) -> anyhow::Result<[i64; 2]> {
        let parts = parts.map(run_up_to);
        let rows = (self.file).market_rows(&(at.exchange.clone(), at.market.clone()))?;
        let mut out = [0; 2];
        for row in &rows.rows {
            let of_row = parts.each_ref().map(|part| part_of(row, part));
            if of_row.iter().all(Coverage::is_empty) {
                continue;
            }
            for (sum, bytes) in out.iter_mut().zip(rows.kept_bytes(row, &of_row)?) {
                *sum += bytes;
            }
        }
        Ok(out)
    }

    /// Judge a market; `None` where the count is over.
    fn judge(&mut self, lot: &Lot) -> anyhow::Result<Option<Judged>> {
        self.blind = 0;
        if !self.count.read(0) {
            return Ok(None);
        }
        let [kept, read] = match self.market(lot)? {
            Ok(both) => both,
            Err(Left::Stopped) => return Ok(None),
            Err(Left::Refused(why)) => {
                return Ok(Some(Judged {
                    of_bytes: self.weigh(&lot.at, [&lot.held, &Coverage::none()])?[0],
                    refused: Some(why),
                    blind: self.blind,
                    ..Judged::default()
                }));
            }
        };
        let [of_bytes, bytes] = self.weigh(&lot.at, [&lot.held, &kept])?;
        let whole = |span: &&(i64, i64)| lot.held.clip(&read).contains(**span);
        let spans = lot.named.spans();
        // What is held and could not be read is not judged: it stays with the collection.
        let unread = lot.held.minus(&read);
        Ok(Some(Judged {
            gone: lot.named.minus(&kept).minus(&unread),
            kept,
            tapes: lot.held.spans().len(),
            bytes,
            of_bytes,
            refused: None,
            blind: self.blind,
            missing: spans.len() - spans.iter().filter(whole).count(),
        }))
    }
}

/// Hold a collection against conditions. Blocks for as long as it takes to read it: off the UI thread
/// only.
///
/// Args:
///     path: The file of the tapes.
///     of: The collection's stretches, all of them.
///     step: Told of every row read, milliseconds of tape; `false` ends it.
///
/// Returns:
///     `None` where it was ended.
pub(super) fn sift(
    path: &Path,
    of: &[Stretch],
    by: &Conditions,
    beside: Beside<'_>,
    step: Told<'_>,
) -> anyhow::Result<Option<Found>> {
    sift_on(reading_threads(), path, of, by, beside, step)
}

/// [`sift`] on so many threads.
fn sift_on(
    threads: usize,
    path: &Path,
    of: &[Stretch],
    by: &Conditions,
    beside: Beside<'_>,
    step: Told<'_>,
) -> anyhow::Result<Option<Found>> {
    let lots = lots(of, &TapeFile::open(path)?.coverage()?);
    let count = Count {
        by,
        beside,
        step,
        done_ms: Mutex::new(0),
        total_ms: lots.iter().map(Lot::length_ms).sum(),
        is_over: AtomicBool::new(false),
    };
    // The longest first: one of them begun last would be waited for alone.
    let mut turns: Vec<usize> = (0..lots.len()).collect();
    turns.sort_by_key(|&at| Reverse(lots[at].length_ms()));
    let next = AtomicUsize::new(0);
    let worker = || -> anyhow::Result<Vec<(usize, Judged)>> {
        let _ends = EndsWithPanic(&count.is_over);
        let mut sift = Sift {
            count: &count,
            file: TapeFile::open(path)?,
            blind: 0,
        };
        let mut done = Vec::new();
        while let Some(&at) = turns.get(next.fetch_add(1, Ordering::Relaxed)) {
            match sift.judge(&lots[at]) {
                Ok(Some(judged)) => done.push((at, judged)),
                Ok(None) => break,
                Err(error) => {
                    // The others have nothing to go on for.
                    count.is_over.store(true, Ordering::Relaxed);
                    return Err(error);
                }
            }
        }
        Ok(done)
    };
    let answers: Vec<anyhow::Result<Vec<(usize, Judged)>>> = std::thread::scope(|scope| {
        let workers = 0..threads.clamp(1, lots.len().max(1));
        let workers: Vec<_> = workers.map(|_| scope.spawn(worker)).collect();
        let answers = workers.into_iter().map(|worker| match worker.join() {
            Ok(answer) => answer,
            Err(panic) => std::panic::resume_unwind(panic),
        });
        answers.collect()
    });
    let mut judged = Vec::with_capacity(lots.len());
    for answer in answers {
        judged.extend(answer?);
    }
    if judged.len() < lots.len() {
        return Ok(None);
    }
    judged.sort_unstable_by_key(|(at, _)| *at);
    let mut found = Found {
        by: *by,
        kept: Vec::new(),
        gone: BTreeMap::new(),
        tapes: 0,
        bytes: 0,
        of_bytes: 0,
        refused: Vec::new(),
        blind: 0,
        missing: 0,
    };
    for (lot, (_, of)) in lots.into_iter().zip(judged) {
        found.tapes += of.tapes;
        found.bytes += of.bytes;
        found.of_bytes += of.of_bytes;
        found.blind += of.blind;
        found.missing += of.missing;
        let stretch = |&(from_ms, to_ms): &(i64, i64)| Stretch {
            at: lot.at.clone(),
            from_ms,
            to_ms,
        };
        found.kept.extend(of.kept.spans().iter().map(stretch));
        if let Some(why) = of.refused {
            found.refused.push((lot.at, why));
        } else if !of.gone.is_empty() {
            found.gone.insert(lot.at, of.gone);
        }
    }
    Ok(Some(found))
}

#[cfg(test)]
mod tests;
