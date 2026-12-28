//! A plan read from end to end.

use crate::fetch::archive::{day_cache, fits_reserve};
use std::io::{Read, Seek};
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use moon_tape_model::tape::Tick;

use super::order::{Order, WINDOW};
use super::rows::{Numbers, Reader, Row, numbers};
use super::unpack::each_line;
use super::web::{Halt, Line, NOT_FOUND, STOPPED};
use super::{BulkError, Cause, Event, File, Gap, Piece, Plan, Source, pages};
use crate::fetch::venue_caps::{BulkRoute, bulk_route};

/// How long the numbers of the trades may jump over some before it is a gap. Binance leaves a few
/// numbers out now and then with the trades around them milliseconds apart; the tape is none the
/// worse for that. Over 285 GB of its files read in December 2026 this told the two apart.
const HOLE_MS: i64 = 1_000;

/// A trade stamped further than this outside its file is not a trade of another day: its stamp
/// counts something else than was thought.
const ASTRAY_MS: i64 = 3_600_000;

/// Output through this point survived checksum validation. The next file may still fail.
pub(super) struct Chart {
    pub available: u64,
    pub validated: Option<i64>,
}

/// See [`super::Bulk::read`].
pub(super) fn read(
    line: &Line,
    plan: &Plan,
    temp: &Path,
    received: &Arc<AtomicU64>,
    stop: &AtomicBool,
    sink: &mut dyn FnMut(Event<'_>) -> ControlFlow<()>,
    mut chart: Option<&mut Chart>,
) -> Result<(), BulkError> {
    let Some(first) = plan.pieces.first() else {
        return Ok(());
    };
    let mut out = Outlet {
        sink,
        stop,
        through_ms: first.from_ms - 1,
        to_ms: first.to_ms,
        ahead: Vec::new(),
    };
    let route = bulk_route(plan.venue, &plan.market);
    // The last trade of the file before, where the numbers go on from it.
    let mut before = None;
    for piece in &plan.pieces {
        out.to_ms = piece.to_ms;
        let open_ms = out.through_ms + 1;
        let goes_on = before.is_some() && matches!(piece.source, Source::File(_));
        if !goes_on {
            before = None;
            out.prints(&[], piece.from_ms - 1).map_err(end)?;
        }
        let read = match (&piece.source, route) {
            (Source::File(file), Some(route)) => read_file(
                line,
                route,
                (piece, file, chart.as_deref()),
                temp,
                received,
                stop,
                before,
                &mut out,
            ),
            (Source::Pages(route), _) => {
                pages::read(line, *route, &plan.market, piece, stop, &mut out).map(|()| None)
            }
            (Source::None(cause), _) => {
                let gap = gap(piece.from_ms, piece.to_ms, cause.clone());
                out.gap(gap).map(|()| None)
            }
            (Source::File(_), None) => Err(Halt::Refused("not a market of the archive".into())),
        };
        before = match read {
            Ok(last) => last,
            Err(Halt::Refused(why)) => {
                out.ahead.clear();
                let cause = match why == NOT_FOUND {
                    true => Cause::NoFile,
                    false => Cause::Refused(why),
                };
                let rest = gap(out.through_ms + 1, piece.to_ms, cause);
                out.gap(rest).map_err(end)?;
                None
            }
            Err(Halt::Damaged(why)) => {
                out.ahead.clear();
                // The end of the file before was left open for the numbers of this one.
                let from_ms = piece.from_ms.min(open_ms);
                let whole = gap(from_ms, piece.to_ms, Cause::Damaged(why));
                out.gap(whole).map_err(end)?;
                None
            }
            Err(halt) => return Err(end(halt)),
        };
        if let Some(state) = chart.as_deref_mut() {
            state.validated = Some(out.through_ms);
        }
    }
    out.prints(&[], out.to_ms).map_err(end)
}

/// The outlet stops for nothing but the caller.
fn end(halt: Halt) -> BulkError {
    match halt {
        Halt::End(error) => error,
        Halt::Refused(_) | Halt::Damaged(_) => BulkError::Stopped,
    }
}

fn gap(from_ms: i64, to_ms: i64, cause: Cause) -> Gap {
    Gap {
        from_ms,
        to_ms,
        cause,
    }
}

/// Read one file into `out`.
///
/// Where the numbers go on from file to file, the time after its last trade is left open: whether
/// it was quiet or the file is short of its end, only the number of the next file's first tells.
///
/// Returns:
///     The number and the time of its last trade, for the file after it to go on from.
fn read_file(
    line: &Line,
    route: BulkRoute,
    (piece, file, chart): (&Piece, &File, Option<&Chart>),
    temp: &Path,
    received: &Arc<AtomicU64>,
    stop: &AtomicBool,
    before: Option<(u64, i64)>,
    out: &mut Outlet<'_>,
) -> Result<Option<(u64, i64)>, Halt> {
    let mut reader = Reader::new(route);
    let mut order = Order::new(temp, WINDOW);
    let mut staged = None;
    let feed: Box<dyn Read + '_> = if let Some(chart) = chart {
        if let Some(saved) = day_cache::cached(temp, &file.url) {
            Box::new(saved)
        } else {
            let disk = |error: std::io::Error| Halt::End(BulkError::Disk(error.to_string()));
            let (pending, mut body) =
                day_cache::Download::create(temp, file.url.clone()).map_err(disk)?;
            let mut network = line.open(route.host(), file.url.clone(), received, stop);
            let mut buffer = vec![0; 64 * 1024];
            loop {
                let read = network.read(&mut buffer)?;
                if read == 0 {
                    break;
                }
                if !fits_reserve(received.load(Ordering::Relaxed), Some(chart.available)) {
                    return Err(Halt::End(BulkError::Disk("archive reserve".into())));
                }
                std::io::Write::write_all(&mut body, &buffer[..read]).map_err(disk)?;
            }
            body.rewind().map_err(disk)?;
            staged = Some(pending);
            Box::new(body)
        }
    } else {
        Box::new(line.open(route.host(), file.url.clone(), received, stop))
    };
    // The trade before, by time, among those that are numbered.
    let mut last = before;
    let mut ticks = Vec::new();
    // Rows in order; the holes among them, and those that are wanted.
    let mut take = |rows: &[Row], through_ms: i64| {
        ticks.clear();
        for Row { id, tick } in rows {
            let ms = tick.time_ms as i64;
            if let Some(id) = *id {
                last = Some(follow(last, (id, ms), &mut out.ahead));
            }
            if ms >= piece.from_ms && ms <= piece.to_ms && tick.qty > 0.0 {
                ticks.push(*tick);
            }
        }
        // Of the last rows of a file only this is known: they are there.
        let latest = rows.last().map_or(i64::MIN, |row| row.tick.time_ms as i64);
        out.prints(&ticks, through_ms.max(latest).min(piece.to_ms))
    };
    let mut astray = 0u64;
    each_line(route.format(), feed, |text| {
        let Some(mut row) = reader.read(text)? else {
            return Ok(());
        };
        let mut ms = row.tick.time_ms as i64;
        // Rounding may carry the last trade over the end of the file.
        if ms == file.to_ms + 1 {
            ms = file.to_ms;
            row.tick.time_ms = ms as f64;
        }
        if ms < file.from_ms - ASTRAY_MS || ms > file.to_ms + ASTRAY_MS {
            return Err(Halt::Damaged("a trade of another time".into()));
        }
        if ms < file.from_ms || ms > file.to_ms {
            // The file it belongs to has it, or this one would run twice.
            astray += 1;
            return Ok(());
        }
        order.push(row, &mut take)
    })?;
    if astray > 0 {
        log::warn!(
            "bulk archive: {astray} trade(s) of {} lie outside its days and were left out",
            file.url
        );
    }
    let through = numbers(route) == Numbers::Through;
    order.finish(if through { i64::MIN } else { file.to_ms }, &mut take)?;
    if let Some(pending) = staged {
        pending.keep(temp);
    }
    // What lies past the piece is another piece's.
    out.ahead.clear();
    Ok(last.filter(|_| through))
}

/// Go on to the next numbered trade by time, and note a hole before it.
///
/// Returns:
///     The trade the one after is to be held against.
fn follow(last: Option<(u64, i64)>, next: (u64, i64), holes: &mut Vec<Gap>) -> (u64, i64) {
    match last {
        Some(last) if next.0 > last.0 => hole(last, next, holes),
        // Two that changed places a moment apart; numbers that start anew stay so.
        Some(last) if next.1 - last.1 <= HOLE_MS => return last,
        _ => {}
    }
    next
}

/// Note a jump in the numbers between two neighbours.
fn hole(last: (u64, i64), next: (u64, i64), holes: &mut Vec<Gap>) {
    let missing = next.0 - last.0 - 1;
    if missing > 0 && next.1 - last.1 > HOLE_MS {
        let cause = Cause::Missing { prints: missing };
        holes.push(gap(last.1 + 1, next.1 - 1, cause));
    }
}

/// Where the trades leave: puts the holes found on the way at their places among them.
pub(super) struct Outlet<'a> {
    sink: &'a mut dyn FnMut(Event<'_>) -> ControlFlow<()>,
    stop: &'a AtomicBool,
    /// The last millisecond that has been accounted for.
    through_ms: i64,
    /// The end of the piece being read.
    to_ms: i64,
    /// Holes among the trades about to be handed over, in the order of time.
    ahead: Vec<Gap>,
}

impl Outlet<'_> {
    /// Hand over the trades after the last ones, all of them up to `through_ms`.
    pub fn prints(&mut self, mut ticks: &[Tick], through_ms: i64) -> Result<(), Halt> {
        while (self.ahead.first()).is_some_and(|gap| gap.from_ms <= through_ms) {
            let mut gap = self.ahead.remove(0);
            // A hole at an end of the wanted time reaches out of it.
            gap.from_ms = gap.from_ms.max(self.through_ms + 1);
            gap.to_ms = gap.to_ms.min(self.to_ms);
            if gap.from_ms > gap.to_ms {
                continue;
            }
            let at = ticks.partition_point(|tick| (tick.time_ms as i64) < gap.from_ms);
            self.hand(&ticks[..at], gap.from_ms - 1)?;
            ticks = &ticks[at..];
            self.gap(gap)?;
        }
        self.hand(ticks, through_ms)
    }

    /// Hand over a gap that begins where the last event ended.
    pub fn gap(&mut self, gap: Gap) -> Result<(), Halt> {
        if gap.from_ms > gap.to_ms {
            return Ok(());
        }
        self.through_ms = self.through_ms.max(gap.to_ms);
        self.tell(Event::Gap(gap))
    }

    fn hand(&mut self, ticks: &[Tick], through_ms: i64) -> Result<(), Halt> {
        if through_ms <= self.through_ms {
            return Ok(());
        }
        self.through_ms = through_ms;
        self.tell(Event::Prints { ticks, through_ms })
    }

    fn tell(&mut self, event: Event<'_>) -> Result<(), Halt> {
        // The network looks at the stop by itself; a backwards file read back does not.
        if self.stop.load(Ordering::Relaxed) {
            return Err(STOPPED);
        }
        match (self.sink)(event) {
            ControlFlow::Continue(()) => Ok(()),
            ControlFlow::Break(()) => Err(STOPPED),
        }
    }
}

#[cfg(test)]
mod tests;
