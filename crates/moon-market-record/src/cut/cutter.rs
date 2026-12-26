//! Cuts the stretches worth keeping out of a market's stream of prints.
//!
//! The rule of the shots, and how the stretches around them are laid, are those the collection
//! "Shots of 2026" was made with; held against MoonShot at 1.5 %, none of its 305 entries on the
//! trial set fell outside of a stretch cut so.

use std::collections::VecDeque;

use moon_tape_model::tape::Tick;

use super::conditions::Conditions;
use super::windows::{Movement, Volume};
use crate::candles::ChartCandle;

const MINUTE_MS: i64 = 60_000;
/// A longer stretch is handed over in pieces of this length.
const PIECE_MS: i64 = 60 * MINUTE_MS;
/// A stamp this much before the last one is held level with it, which no archive read so far has
/// needed; one further back is of other data.
const STEP_BACK_MS: i64 = 1_000;

/// Prints to store: all there were between two moments, both included, ascending.
#[derive(Clone, Debug)]
pub struct Piece {
    pub from_ms: i64,
    pub to_ms: i64,
    pub prints: Vec<Tick>,
}

/// What the cutter has come to. A stretch counts once it has ended, a print once its piece is handed
/// over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub stretches: u64,
    pub read: u64,
    pub kept: u64,
}

/// The prints went back in time; what was cut of them is worth nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WentBack {
    pub from_ms: i64,
    pub to_ms: i64,
}

impl std::fmt::Display for WentBack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "prints go back from {} to {}", self.from_ms, self.to_ms)
    }
}

impl std::error::Error for WentBack {}

/// Why prints that are counted twice over were not taken ([`Cutter::push_counted`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    WentBack(WentBack),
    /// The two slices are not of the same prints; none was taken.
    Uneven {
        prints: usize,
        in_coins: usize,
    },
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WentBack(back) => back.fmt(f),
            Self::Uneven { prints, in_coins } => {
                write!(f, "{prints} prints with the coins of {in_coins}")
            }
        }
    }
}

impl std::error::Error for Refused {}

/// Prints without a hole between them.
#[derive(Clone, Copy)]
struct Run {
    from_ms: i64,
    /// The last print, or where the run begins.
    last_ms: i64,
}

/// The stretch being kept.
#[derive(Clone, Copy)]
struct Keep {
    start_ms: i64,
    /// The first moment not handed over yet.
    from_ms: i64,
    /// Moves on with every new moment.
    to_ms: i64,
}

/// One market's prints against one set of conditions.
pub struct Cutter {
    keeps_all: bool,
    movement: Option<Movement>,
    volume: Option<Volume>,
    before_ms: i64,
    after_ms: i64,
    shortest_ms: i64,
    run: Option<Run>,
    /// What a stretch may still need.
    tape: VecDeque<Tick>,
    keep: Option<Keep>,
    pieces: Vec<Piece>,
    summary: Summary,
}

impl Cutter {
    pub fn new(conditions: &Conditions) -> Self {
        let keeps_all = conditions.keeps_all();
        let ms = |minutes: u32| i64::from(minutes) * MINUTE_MS;
        Self {
            keeps_all,
            movement: Movement::of(conditions),
            volume: Volume::of(conditions),
            before_ms: ms(conditions.before_min),
            after_ms: ms(conditions.after_min),
            shortest_ms: if keeps_all {
                0
            } else {
                ms(conditions.shortest_min)
            },
            run: None,
            tape: VecDeque::new(),
            keep: None,
            pieces: Vec::new(),
            summary: Summary::default(),
        }
    }

    /// Begin a run: the prints that follow are all there were from this moment on. One not begun
    /// so begins at its first print, with nothing known of before.
    ///
    /// Args:
    ///     before: The market's five-minute candles of [`Conditions::looks_back_ms`] before that
    ///         moment, ascending; what they do not tell is not known, and never taken for zero.
    pub fn begin(&mut self, from_ms: i64, before: &[ChartCandle]) {
        self.end_run();
        self.run = Some(Run {
            from_ms,
            last_ms: from_ms,
        });
        if let Some(volume) = &mut self.volume {
            volume.begin(from_ms, before);
        }
    }

    /// Take the next prints, ascending, quantities in coins. One without a price or a size is no
    /// trade and is left out.
    pub fn push(&mut self, prints: &[Tick]) -> Result<(), WentBack> {
        self.feed(prints.iter().map(|print| (*print, print.qty)))
    }

    /// [`Self::push`] for prints that are stored otherwise than in coins, as the exchanges that
    /// trade contracts count them: the pieces keep the prints as they are, and the money is
    /// reckoned in coins.
    ///
    /// Args:
    ///     prints: What is kept; the prices and the times are read here.
    ///     in_coins: The same prints with their quantities in coins, of which nothing else is read.
    pub fn push_counted(&mut self, prints: &[Tick], in_coins: &[Tick]) -> Result<(), Refused> {
        if prints.len() != in_coins.len() {
            return Err(Refused::Uneven {
                prints: prints.len(),
                in_coins: in_coins.len(),
            });
        }
        let coins = in_coins.iter().map(|print| print.qty);
        self.feed(prints.iter().copied().zip(coins))
            .map_err(Refused::WentBack)
    }

    /// Take prints, each with its quantity in coins.
    fn feed(&mut self, prints: impl Iterator<Item = (Tick, f32)>) -> Result<(), WentBack> {
        for (print, coins) in prints {
            self.summary.read += 1;
            let is_trade = |of: f32| of.is_finite() && of > 0.0;
            if !is_trade(print.price) || !is_trade(print.qty) {
                continue;
            }
            let to_ms = print.time_ms as i64;
            if self.run.is_none() {
                self.begin(to_ms, &[]);
            }
            let last_ms = self.run.map_or(to_ms, |run| run.last_ms);
            if to_ms < last_ms - STEP_BACK_MS {
                return Err(WentBack {
                    from_ms: last_ms,
                    to_ms,
                });
            }
            let ms = to_ms.max(last_ms);
            self.take(ms, print, coins);
        }
        Ok(())
    }

    fn take(&mut self, ms: i64, print: Tick, coins: f32) {
        let Some(run) = &mut self.run else { return };
        run.last_ms = ms;
        let from_ms = run.from_ms;
        // Once a new moment could not reach back into the stretch any more. This print tells that
        // there was none up to the stretch's end, however long ago the last one was.
        if (self.keep).is_some_and(|keep| ms > keep.to_ms.saturating_add(self.before_ms)) {
            self.close();
        }
        self.tape.push_back(Tick {
            time_ms: ms as f64,
            ..print
        });

        let price = f64::from(print.price);
        // Both are to be told of every print.
        let moves =
            (self.movement.as_mut()).is_none_or(|movement| movement.push(ms, price, from_ms));
        let money = price * f64::from(coins);
        let is_traded = (self.volume.as_mut()).is_none_or(|volume| volume.push(ms, money));
        if moves && is_traded {
            let (start_ms, to_ms) = match self.keeps_all {
                true => (from_ms, i64::MAX),
                false => ((ms - self.before_ms).max(from_ms), ms + self.after_ms),
            };
            let keep = self.keep.get_or_insert(Keep {
                start_ms,
                from_ms: start_ms,
                to_ms,
            });
            keep.to_ms = to_ms;
        }
        if self.keep.is_some() {
            self.hand_over(ms);
        } else {
            let from_ms = (ms - self.before_ms) as f64;
            while self.tape.front().is_some_and(|tick| tick.time_ms < from_ms) {
                self.tape.pop_front();
            }
        }
    }

    /// Cut off the pieces of the stretch that are full, once it is sure to be long enough.
    fn hand_over(&mut self, ms: i64) {
        while let Some(keep) = self.keep {
            let cut = keep.from_ms + PIECE_MS - 1;
            let is_short = keep.to_ms.min(ms) - keep.start_ms < self.shortest_ms;
            if ms <= cut || cut >= keep.to_ms || is_short {
                return;
            }
            self.cut(keep.from_ms, cut);
            self.keep = Some(Keep {
                from_ms: cut + 1,
                ..keep
            });
        }
    }

    /// End the stretch, never past the last print read.
    fn close(&mut self) {
        let Some(run) = self.run else { return };
        self.hand_over(run.last_ms);
        let Some(keep) = self.keep.take() else { return };
        let to_ms = keep.to_ms.min(run.last_ms);
        if to_ms - keep.start_ms >= self.shortest_ms {
            self.summary.stretches += 1;
            self.cut(keep.from_ms, to_ms);
        } else {
            self.tape.drain(..self.place(to_ms + 1));
        }
    }

    /// Hand over the prints of a piece, and let go of all up to its end.
    fn cut(&mut self, from_ms: i64, to_ms: i64) {
        self.tape.drain(..self.place(from_ms));
        let prints: Vec<Tick> = self.tape.drain(..self.place(to_ms + 1)).collect();
        self.summary.kept += prints.len() as u64;
        self.pieces.push(Piece {
            from_ms,
            to_ms,
            prints,
        });
    }

    /// Where the prints from a moment on begin.
    fn place(&self, ms: i64) -> usize {
        self.tape.partition_point(|tick| (tick.time_ms as i64) < ms)
    }

    /// The prints break off here, or are at their end: what lies before says nothing of what
    /// follows.
    pub fn end_run(&mut self) {
        self.close();
        self.run = None;
        self.tape.clear();
        if let Some(movement) = &mut self.movement {
            movement.clear();
        }
        if let Some(volume) = &mut self.volume {
            volume.clear();
        }
    }

    /// The pieces cut since the last asking, ascending. Those of one stretch follow each other
    /// without a gap.
    pub fn take_pieces(&mut self) -> Vec<Piece> {
        std::mem::take(&mut self.pieces)
    }

    pub fn summary(&self) -> Summary {
        self.summary
    }
}

#[cfg(test)]
mod tests;
