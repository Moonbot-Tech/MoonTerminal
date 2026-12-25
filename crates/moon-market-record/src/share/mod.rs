//! Stretches of recorded tape as files: one as a Moonbot `.bin`, several as a `.zip`, both read back
//! and put into the stores.
//!
//! # The two files
//!
//! A `.bin` is one market's chart ([`bin`]). Moonbot's player and the MoonBacktest library read
//! what is written here; read back are the terminal's own files, the pieces cut out of a chart, the
//! charts Moonbot saves with a deal and the days it converts from an exchange's archive.
//!
//! A `.zip` holds several of them, and beside them what a `.bin` has no place for ([`pack`]): what
//! each file is, and the candles a run reads around it. Any zip tool opens it.
//!
//! # The three calls
//!
//! ```no_run
//! # use moon_market_record::share::{self, Answer, Hints, Item, Save, Stores, Stretch, To};
//! # use moon_market_record::fetch::venue_caps::TickValue;
//! # fn page(stores: &Stores, stretches: &[Stretch], paths: &[std::path::PathBuf]) {
//! // Out: one stretch makes a .bin, several a .zip.
//! let save = Save {
//!     name: "Shots of December",
//!     stretches,
//!     // What a connected core of the exchange says, or the market's own tapes: `worth_of` of
//!     // `moon-core`.
//!     worth: &|_stretch| TickValue::Unknown,
//!     btc: &|exchange| (exchange == "4:00000000").then(|| "BTCUSDT".to_string()),
//! };
//! let saved = share::save(&save, To::Folder("D:/out".as_ref()), stores, &|_step| true);
//!
//! // In: look first, ask what the files do not say, put.
//! let hints = Hints {
//!     exchanges: &["4:00000000".to_string()],
//!     zone: &|_unix_ms| 120,
//! };
//! let look = share::look(paths, &hints, stores, &|_step| true).expect("not stopped");
//! let answers: Vec<Answer> = look
//!     .items
//!     .iter()
//!     .enumerate()
//!     .filter_map(|(item, Item { found, .. })| {
//!         let found = found.as_ref().ok()?;
//!         // What is known needs no answer; a guess has to be shown to the user and confirmed.
//!         Some(Answer {
//!             item,
//!             exchange: found.exchange.guess().cloned(),
//!             clock: found.clock.guess().copied(),
//!         })
//!     })
//!     .collect();
//! let put = share::put(&look, &answers, &hints, stores, &|_step| true).expect("room for it");
//! // The collection is saved from `put.stretches()`, and only then is `put` let go of: until then
//! // it holds the cleaning of the tape store off.
//! let of_the_collection = put.stretches();
//! drop(put);
//! # }
//! ```
//!
//! Every call blocks on the disk and the stores: run them off the UI thread.
//!
//! # What a file is trusted with
//!
//! Nothing: every count is checked against the bytes there are, sizes are bounded before anything is
//! unpacked, a name inside a zip is only ever shown, and what a file says of its market and clock is
//! held against the terminal's own prints and candles before a print is written ([`fit`]).

mod bin;
mod fit;
mod fold;
mod look;
mod name;
mod pack;
mod put;
mod save;

pub use bin::BadFile;
pub use fit::{Better, Check};
pub use look::{Found, Hints, Item, Look, Origin, Said, look};
pub use put::{Answer, Outcome, Placed, Put, PutError, Totals, Weighed, Why, put, weigh};
pub use save::{Lacking, Save, SaveError, Saved, To, save};

use std::path::PathBuf;

use moon_tape_model::coverage::Coverage;
use moon_tape_model::tape::Tick;

use crate::kline::cache::KlineCache;
use crate::store::trade::{StoredSpan, TradeCache};

/// A stretch of one market's tape, both ends included.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Stretch {
    /// The exchange, as the stores key it: `4:00000000`.
    pub exchange: String,
    /// The market, as the exchange spells it.
    pub market: String,
    /// Unix ms, UTC.
    pub from_ms: i64,
    pub to_ms: i64,
}

/// The terminal's stores.
#[derive(Clone)]
pub struct Stores {
    pub trades: TradeCache,
    pub klines: Option<KlineCache>,
    /// `market_prices.sqlite`, for the mark price of what is written.
    pub prices: Option<PathBuf>,
}

/// How far a call has got. What it is handed to answers whether to go on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    pub done: usize,
    /// Never zero.
    pub total: usize,
}

/// Shown every step; `false` stops the call before the next one.
pub type Watch<'a> = &'a dyn Fn(Step) -> bool;

impl Stores {
    /// The stored spans that touch a stretch, whole; `None` when the store did not answer.
    fn spans(&self, stretch: &Stretch) -> Option<Vec<StoredSpan>> {
        let Stretch {
            exchange,
            market,
            from_ms,
            to_ms,
        } = stretch;
        self.trades.read_waiting(exchange, market, *from_ms, *to_ms)
    }
}

/// Cut a stored span to a stretch.
fn clip(span: StoredSpan, stretch: &Stretch) -> (Coverage, Vec<Tick>) {
    let inside = Coverage::one((
        span.from_ms.max(stretch.from_ms),
        span.to_ms.min(stretch.to_ms),
    ));
    let mut ticks = span.ticks;
    ticks.retain(|tick| inside.contains_ms(tick.time_ms as i64));
    (inside, ticks)
}

/// Whether a text is a key the stores use: the platform's number and the eight digits of its group.
fn is_key(exchange: &str) -> bool {
    exchange.split_once(':').is_some_and(|(code, group)| {
        let digit = |c: char| c.is_ascii_digit() || ('a'..='f').contains(&c);
        code.parse::<u8>().is_ok() && group.len() == 8 && group.chars().all(digit)
    })
}

/// Ask a store that gives up after a quarter of a second until it answers, ten seconds in all.
fn patient<T>(ask: impl Fn() -> Option<T>) -> Option<T> {
    (0..40).find_map(|_| ask())
}

#[cfg(test)]
mod tests;
