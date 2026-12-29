//! Which stretches of a market's prints are worth keeping: conditions on price and volume, and the
//! cutter that holds a stream of prints against them.
//!
//! The same cutter serves prints on their way from an exchange and prints that are stored already.
//! It is told where a run of prints begins and where one ends, and nothing else of where they came
//! from; the same runs make the same stretches, however the prints are split into chunks.
//!
//! ```no_run
//! # use moon_market_record::cut::{Bounds, Conditions, Cutter, FiveFold, Shot, WentBack};
//! # use moon_market_record::candles::ChartCandle;
//! # use moon_tape_model::tape::Tick;
//! # fn market(
//! #     chunks: Vec<Vec<Tick>>, (from_ms, to_ms): (i64, i64), day_before: &[ChartCandle],
//! # ) -> Result<(), WentBack> {
//! let shots = Conditions {
//!     shot: Shot { down: Bounds::at_least(1.5), up: Bounds::at_least(1.5), ..Shot::default() },
//!     ..Conditions::default()
//! };
//! let mut cutter = Cutter::new(&shots);
//! // The prints that follow are all there were from this moment on.
//! cutter.begin(from_ms, day_before);
//! let mut fold = FiveFold::new(from_ms, day_before.last().map(|row| row.close));
//! let mut fives = Vec::new();
//! for prints in chunks {
//!     cutter.push(&prints)?;
//!     fold.push(&prints, &mut fives);
//!     for piece in cutter.take_pieces() {
//!         // File `piece.prints` over `piece.from_ms..=piece.to_ms`.
//!     }
//! }
//! // Where prints are missing: both end here, and begin anew after the hole.
//! cutter.end_run();
//! fold.finish(to_ms, &mut fives);
//! let _last = cutter.take_pieces();
//! println!("{:?}", cutter.summary());
//! # Ok(())
//! # }
//! ```

mod conditions;
mod cutter;
mod fives;
mod windows;
mod within;

pub use conditions::{AROUND_MAX_MIN, WITHIN_MAX_S};
pub use conditions::{Bounds, Conditions, Range, RangeWindow, Shot, Turnover, TurnoverWindow};
pub use cutter::{Cutter, Piece, Refused, Summary, WentBack};
pub use fives::FiveFold;
