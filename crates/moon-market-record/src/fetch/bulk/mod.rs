//! All the public trades of a market over a period of any length: what has to be fetched for it,
//! what that weighs, and the trades themselves, in order, a part at a time.
//!
//! [`super::archive`] fills the holes of a stored tape: a day, whole in memory. Here a month of one
//! market is a file of its own and tens of millions of trades, and nothing of it is ever held
//! whole: a file is read as it comes, unpacked and parsed on the way, and handed over in parts of
//! at most a quarter of a million trades. Nothing is written to disk either, but for the files
//! that run backwards in time ([`order`]).
//!
//! ```no_run
//! use std::{ops::ControlFlow, path::Path, sync::atomic::AtomicBool};
//! use moon_market_record::fetch::bulk::{Bulk, Event};
//! use moon_market_record::venue::{Brand, MarketKind, Venue};
//!
//! let venue = Venue { brand: Brand::Binance, kind: MarketKind::Futures };
//! let (from_ms, to_ms, now_ms) = (1_793_491_200_000, 1_796_083_199_999, 1_798_200_000_000);
//! let (bulk, stop, received) = (Bulk::new(), AtomicBool::new(false), Default::default());
//! let plan = bulk.plan(venue, "ACEUSDT", from_ms, to_ms, now_ms, &stop)?;
//! println!("{} bytes", plan.weight().bytes);
//! bulk.read(&plan, Path::new("temp"), &received, &stop, &mut |event| {
//!     match event {
//!         Event::Prints { ticks, through_ms } => println!("{} up to {through_ms}", ticks.len()),
//!         Event::Gap(gap) => println!("nothing for {}..{}: {:?}", gap.from_ms, gap.to_ms, gap.cause),
//!     }
//!     ControlFlow::Continue(())
//! })?;
//! # Ok::<(), moon_market_record::fetch::bulk::BulkError>(())
//! ```
//!
//! # Several markets at once
//!
//! [`Bulk`] is shared by as many threads as the caller runs, one market each; [`STREAMS`] of them
//! are worth running. The files lie on hosts of their own, and none of it counts against the limits
//! the cores trade under. Only the last hours, which no file has yet, are asked of the trading host,
//! a page at a time, as background work of the shared gate.
//!
//! # Quantities
//!
//! As the exchange files them: contracts for Binance COIN-M, Gate futures and OKX swaps, coins for
//! the rest, the same as the venue's own request route. So the trades are stored under
//! [`TileSource::Venue`](crate::store::tiles::TileSource::Venue), and
//! [`units::to_coins`](crate::units::to_coins) reads them.

mod index;
mod order;
mod pages;
mod plan;
mod read;
mod rows;
mod unpack;
mod web;

use std::ops::ControlFlow;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use moon_tape_model::tape::Tick;

use super::venue_caps::TradeRoute;
use crate::venue::Venue;

pub use plan::{NoReach, Reach, SETTLE_MS, reach};
pub use web::Trouble;

/// Markets worth reading at once from one archive host. Sixteen coins for November 2026 from
/// Binance, 517 MB, on 2026-12-25: 3.2 MB/s one by one, 4.8 by two, 11.0 by four, 11.4 by eight,
/// 10.8 by sixteen. Bybit, OKX and Gate gave 8 to 9 by four and 11 to 12 by eight
/// (`examples/bulk_check.rs`).
pub const STREAMS: usize = 4;

/// Markets asked about at once while plans are made: small answers, all waiting.
const PLANNERS: usize = 16;

/// Why a stretch of the wanted time has no trades to give, though there may have been some.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cause {
    /// Not to be had yet: the file is still to come out and the exchange gives the trades no other
    /// way, or they are of this very moment or later.
    NotPublished,
    /// The archive has no such file and it is long past due: the coin was not traded there then, or
    /// the file was never made.
    NoFile,
    /// Only the exchange's requests could answer, and they no longer reach so far back.
    OutOfRetention,
    /// The exchange has no way to its past trades that this build knows.
    NoSource,
    /// The exchange numbers its trades, and here the numbers jump over this many.
    Missing { prints: u64 },
    /// The exchange refused, and asking again would change nothing.
    Refused(String),
    /// The file is not what it should be: its checksum, a row, or the order of its trades. This is
    /// known only on the way, so such a gap covers the whole file and TAKES BACK the trades already
    /// handed over from it. It begins earlier, right after the last trade of the file before,
    /// where that one's end was to be proved whole by this one.
    Damaged(String),
}

/// A stretch without its trades, both ends included, Unix ms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gap {
    pub from_ms: i64,
    pub to_ms: i64,
    pub cause: Cause,
}

/// Where the trades of one piece come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// A file of the archive.
    File(File),
    /// The exchange's own requests, page by page.
    Pages(TradeRoute),
    /// Nowhere.
    None(Cause),
}

/// A file of the archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub url: String,
    /// The time the file is of, both ends included; the piece may want less of it.
    pub from_ms: i64,
    pub to_ms: i64,
    /// Its size where the archive has said it.
    pub bytes: Option<u64>,
}

/// One piece of a plan, both ends included.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub from_ms: i64,
    pub to_ms: i64,
    pub source: Source,
}

/// What a period of one market is put together from: pieces in time order that cover the wanted
/// time with no overlap and nothing left out, what cannot be had named among them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub venue: Venue,
    pub market: String,
    pub pieces: Vec<Piece>,
}

/// What a plan costs to fetch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Weight {
    /// Bytes of its files.
    pub bytes: u64,
    /// Whether every file's size is known; else those not asked about count as heavy for their time
    /// as those that were.
    pub exact: bool,
    /// Time asked for page by page, ms: its bytes nobody can tell beforehand.
    pub pages_ms: i64,
}

impl Plan {
    /// What the plan costs to fetch.
    pub fn weight(&self) -> Weight {
        // Bytes known, the time they are of, and the time of all the files, ms.
        let (mut bytes, mut known, mut all) = (0u64, 0u128, 0u128);
        for piece in &self.pieces {
            let Source::File(file) = &piece.source else {
                continue;
            };
            let time = (file.to_ms - file.from_ms + 1) as u128;
            all += time;
            if let Some(size) = file.bytes {
                bytes += size;
                known += time;
            }
        }
        Weight {
            bytes: (u128::from(bytes) * all / known.max(1)) as u64,
            exact: known == all,
            pages_ms: (self.pieces.iter())
                .filter(|piece| matches!(piece.source, Source::Pages(_)))
                .map(|piece| piece.to_ms - piece.from_ms + 1)
                .sum(),
        }
    }

    /// The parts that cannot be had, as they are known before anything is fetched.
    pub fn gaps(&self) -> impl Iterator<Item = Gap> + '_ {
        self.pieces.iter().filter_map(|piece| match &piece.source {
            Source::None(cause) => Some(Gap {
                from_ms: piece.from_ms,
                to_ms: piece.to_ms,
                cause: cause.clone(),
            }),
            _ => None,
        })
    }
}

/// What a reading hands over. The events follow one another in time and together cover the plan:
/// each begins right after the end of the one before. The one exception is [`Cause::Damaged`].
#[derive(Clone, Debug)]
pub enum Event<'a> {
    /// Every trade after the last event's end up to `through_ms`, that millisecond included; none
    /// means that nothing was traded. Ascending; two events never share a millisecond.
    Prints { ticks: &'a [Tick], through_ms: i64 },
    /// The trades of this stretch are not to be had.
    Gap(Gap),
}

/// Why the work did not go through. A new plan from the last event on goes on with the rest. The
/// files before the one it broke off in have been checked; that one's checksum was still to come.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BulkError {
    /// The caller stopped it.
    Stopped,
    /// The host has not been reached for some minutes.
    Offline(String),
    /// The temporary file could not be written.
    Disk(String),
}

impl std::fmt::Display for BulkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Stopped => f.write_str("stopped"),
            Self::Offline(detail) => write!(f, "no connection: {detail}"),
            Self::Disk(detail) => write!(f, "temporary file: {detail}"),
        }
    }
}

impl std::error::Error for BulkError {}

/// The reader; its connections are shared by all the threads that use it.
pub struct Bulk {
    line: web::Line,
}

impl Default for Bulk {
    fn default() -> Self {
        Self::new()
    }
}

impl Bulk {
    /// A reader on the process's shared gate.
    pub fn new() -> Self {
        Self {
            line: web::Line::live(super::gate::shared()),
        }
    }

    /// Find out what a period of one market has to be fetched from. Costs a few small requests to
    /// the archive.
    ///
    /// Args:
    ///     from_ms, to_ms: The wanted time, both ends included.
    ///     now_ms: Now, by the clock the caller trusts.
    ///     stop: Give up as soon as this is set.
    pub fn plan(
        &self,
        venue: Venue,
        market: &str,
        from_ms: i64,
        to_ms: i64,
        now_ms: i64,
        stop: &AtomicBool,
    ) -> Result<Plan, BulkError> {
        plan::plan(&self.line, venue, market, (from_ms, to_ms), now_ms, stop)
    }

    /// [`Self::plan`] for many markets, several at a time.
    ///
    /// Returns:
    ///     The answers in the order of `markets`.
    pub fn plan_many(
        &self,
        venue: Venue,
        markets: &[String],
        from_ms: i64,
        to_ms: i64,
        now_ms: i64,
        stop: &AtomicBool,
    ) -> Vec<Result<Plan, BulkError>> {
        let next = AtomicUsize::new(0);
        let answers = Mutex::new(vec![Err(BulkError::Stopped); markets.len()]);
        std::thread::scope(|scope| {
            for _ in 0..PLANNERS.min(markets.len()) {
                scope.spawn(|| {
                    while let Some((at, market)) = {
                        let at = next.fetch_add(1, Ordering::Relaxed);
                        markets.get(at).map(|market| (at, market))
                    } {
                        let answer = self.plan(venue, market, from_ms, to_ms, now_ms, stop);
                        answers.lock().unwrap_or_else(PoisonError::into_inner)[at] = answer;
                    }
                });
            }
        });
        answers.into_inner().unwrap_or_else(PoisonError::into_inner)
    }

    /// The requests that fail and are being repeated at this moment, one entry each: files, the
    /// lists and sizes a plan asks for, the pages of an exchange, and those a host has put off
    /// (429). Empty while everything goes through. A coin that is read without trouble does not
    /// hide another one's, on the same host or not; it takes about five minutes of failures until
    /// a request is given up and the work ends with [`BulkError::Offline`].
    pub fn trouble(&self) -> Vec<Trouble> {
        self.line.troubles.now()
    }

    /// Read a plan from its first piece to its last. A file that turns out not to be there or to be
    /// damaged is a gap, and the reading goes on after it.
    ///
    /// Args:
    ///     temp: A directory for the temporary file a backwards archive needs: 25 bytes a trade of
    ///         one file, gone when the reading ends, however it ends.
    ///     received: Grows by the bytes of the files as they come, those of all readings that share
    ///         it. A lost connection goes on where it broke off and counts nothing twice, so a
    ///         plan with no file lost and an exact weight ends at that weight.
    ///     stop: Give up as soon as this is set.
    ///     sink: Takes the events; a break stops the reading.
    pub fn read(
        &self,
        plan: &Plan,
        temp: &Path,
        received: &Arc<AtomicU64>,
        stop: &AtomicBool,
        sink: &mut dyn FnMut(Event<'_>) -> ControlFlow<()>,
    ) -> Result<(), BulkError> {
        read::read(&self.line, plan, temp, received, stop, sink, None)
    }
    /// Keep a validated prefix on interruption. Only a chart stages compressed bodies
    /// for short-term reuse, with a single disk allowance for the entire plan.
    pub fn read_chart(
        &self,
        plan: &Plan,
        temp: &Path,
        available: u64,
        stop: &AtomicBool,
        sink: &mut dyn FnMut(Event<'_>) -> ControlFlow<()>,
    ) -> Result<(), (BulkError, Option<i64>)> {
        let mut chart = read::Chart {
            available,
            validated: None,
        };
        read::read(
            &self.line,
            plan,
            temp,
            &Default::default(),
            stop,
            sink,
            Some(&mut chart),
        )
        .map_err(|error| (error, chart.validated))
    }
}

#[cfg(test)]
mod tests;
