//! From the events of a reading to prints that are proved whole.
//!
//! The reader hands a file over while it comes, and only its end tells whether it was what it
//! should be. So the prints of a file wait in a [`Spool`] and go on when the reader has gone on to
//! the next piece or has ended; those of a file that turned out bad go nowhere. What the exchange
//! answers page by page is whole as it comes.

use std::path::Path;

use moon_market_record::fetch::bulk::{Cause, Event, Gap, Piece, Plan, Source};

use super::flow::Flow;
use super::spool::{Entry, Spool};
use super::{Halt, Why};

/// Takes the events of one plan.
pub(super) struct Intake<'a, 'b> {
    pieces: &'a [Piece],
    at: usize,
    flow: &'a mut Flow<'b>,
    spool: Spool,
    /// The first moment that has not gone on.
    from_ms: i64,
}

/// So much time of answers page by page goes on at once: no more than that is asked for again when
/// the work breaks off.
const GATHERED_MS: i64 = 3_600_000;

fn broken(error: std::io::Error) -> Halt {
    Halt::Job(Why::Temp(error.to_string()))
}

fn is_file(piece: Option<&Piece>) -> bool {
    piece.is_some_and(|piece| matches!(piece.source, Source::File(_)))
}

impl<'a, 'b> Intake<'a, 'b> {
    /// Args:
    ///     temp: Where the prints of a large file wait for its end.
    pub fn new(plan: &'a Plan, flow: &'a mut Flow<'b>, temp: &Path) -> Result<Self, Halt> {
        let intake = Self {
            pieces: &plan.pieces,
            at: 0,
            from_ms: plan.pieces.first().map_or(0, |piece| piece.from_ms),
            flow,
            spool: Spool::new(temp),
        };
        intake.check_room()?;
        Ok(intake)
    }

    /// The first moment that has not gone on: a reading that broke off is taken up again there.
    pub fn next_ms(&self) -> i64 {
        self.from_ms
    }

    /// Whether the piece that comes now fits.
    fn check_room(&self) -> Result<(), Halt> {
        let piece = self.pieces.get(self.at);
        let (wanted, whole) = piece.map_or((0, 0), |piece| match &piece.source {
            // Of a file wanted in part only that part is kept.
            Source::File(file) => {
                let share = (piece.to_ms - piece.from_ms + 1) as f64
                    / (file.to_ms - file.from_ms + 1).max(1) as f64;
                let bytes = file.bytes.unwrap_or(0);
                ((bytes as f64 * share) as u64, bytes)
            }
            _ => (0, 0),
        });
        self.flow.check_room(wanted, whole)
    }

    /// Take the next event.
    pub fn take(&mut self, event: Event<'_>) -> Result<(), Halt> {
        let to_ms = match &event {
            Event::Prints { through_ms, .. } => *through_ms,
            Event::Gap(gap) => gap.to_ms,
        };
        self.flow.desk().seen(to_ms);
        let is_past = |piece: Option<&Piece>| piece.is_some_and(|piece| to_ms > piece.to_ms);
        if is_past(self.pieces.get(self.at)) {
            // The reader has left the piece: what it gave of it is whole.
            self.settle()?;
            while is_past(self.pieces.get(self.at)) {
                self.leave_piece();
            }
            self.check_room()?;
        }
        match event {
            Event::Prints { ticks, through_ms } => {
                self.spool.push(ticks, through_ms).map_err(broken)?;
            }
            Event::Gap(gap) if is_file(self.pieces.get(self.at)) && voids(&gap.cause) => {
                // With it goes whatever the same file has given before.
                self.spool.clear().map_err(broken)?;
                let from_ms = self.from_ms;
                self.spool.push_gap(Gap { from_ms, ..gap });
                return self.settle();
            }
            Event::Gap(gap) => self.spool.push_gap(gap),
        }
        // Answers page by page are proved, and only gathered so as not to write each by itself.
        match is_file(self.pieces.get(self.at)) || to_ms - self.from_ms < GATHERED_MS {
            true => Ok(()),
            false => self.settle(),
        }
    }

    /// The reading has ended well.
    pub fn finish(&mut self) -> Result<(), Halt> {
        self.settle()?;
        while self.at < self.pieces.len() {
            self.leave_piece();
        }
        Ok(())
    }

    fn leave_piece(&mut self) {
        if is_file(self.pieces.get(self.at)) {
            self.flow.desk().file_done();
        }
        self.at += 1;
    }

    /// Let what has come go on.
    fn settle(&mut self) -> Result<(), Halt> {
        if self.spool.is_empty() {
            return Ok(());
        }
        let (flow, from_ms) = (&mut *self.flow, &mut self.from_ms);
        flow.open();
        self.spool.drain(
            |entry| {
                *from_ms = match entry {
                    Entry::Prints { ticks, through_ms } => {
                        flow.prints(*from_ms, &ticks, through_ms)?;
                        through_ms + 1
                    }
                    Entry::Gap(gap) => {
                        let to_ms = gap.to_ms;
                        flow.gap(gap)?;
                        to_ms + 1
                    }
                };
                Ok(())
            },
            broken,
        )?;
        flow.settle()
    }
}

/// Whether a gap says that the file it is of is no good: then what came of it before is not to be
/// trusted either. A refusal in the middle leaves a file whose checksum nobody has seen.
fn voids(cause: &Cause) -> bool {
    match cause {
        Cause::Damaged(_) | Cause::Refused(_) | Cause::NoFile => true,
        Cause::NotPublished | Cause::OutOfRetention | Cause::NoSource | Cause::Missing { .. } => {
            false
        }
    }
}
