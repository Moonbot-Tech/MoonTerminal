//! The tuner's tapes and real trades through the library.
//!
//! What a strategy makes, under its own settings or a variant of them, is asked of [`tapes`]: the
//! strategy over whole stretches of tape. [`Backtest`] answers the one question a tape cannot: does
//! the library do what the core did? It runs a real trade's tape under the settings of its day and
//! [`Trust`] counts the ones the run repeats. Nothing is fetched: [`history`] reads the candles the terminal keeps, [`input`]
//! makes a run of them and of the prints, and what is missing is said ([`Missing`], [`Note`]).
//!
//! # Which trade of the run is this one
//!
//! A run trades its whole tape, some twenty minutes around the real trade, so it may enter several
//! times, or not where the real one did. The rules, all of them in [`answer`]:
//!
//! - **One trade of the report is one trade of the run, or none.** The other entries of the run
//!   say nothing of it.
//! - **It is the entry nearest in time to the real one**, from a minute before it to the real
//!   exit; of several orders of one signal, the nearest by price. To repeat the trade it must be
//!   within [`answer::ENTRY_WITHIN_MS`].
//! - **Several real trades side by side** share the run between them: an entry belongs to the real
//!   trade it is nearest to, and the orders of one signal take the run's in the order the price met
//!   them. A run's trade is not counted for two real ones.
//!
//! # What the run does not know
//!
//! One strategy runs alone on one coin: the profile's limits, the other strategies of the core and
//! the keys they set are not in it. There is no book: it is modelled from the prints, and so are the
//! bid and the ask except where the recorded ticker is told ([`input`]). There is no liquidation
//! price, so `StopAboveLiq` holds no stop. The least order the exchange takes is not known, so a
//! variant below it still trades.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use moon_tape_model::threshold_search::SearchHandle;
use moon_tape_model::ticks::{Deal, DealKey};

use crate::library::Library;
use crate::pool::Runner;
use crate::session::RunError;

pub mod answer;
mod engine;
pub mod history;
pub mod input;
mod pace;
pub mod strategy;
pub mod tapes;

pub use answer::Trust;
pub use history::History;
pub use input::{
    DealRun, Inputs, Missing, Note, Profile, Remark, TapeInputs, TapeRun, runs_from_tape,
};
pub use tapes::{TapeBacktest, TapeTask};

use answer::Place;
use engine::Engine;

/// Why a deal, or a variant on it, has no answer.
#[derive(Clone, Debug, PartialEq)]
pub enum Refused {
    /// The terminal does not hold what the run needs.
    Missing(Missing),
    /// The library refused or failed; its own words, in English.
    Library(String),
    /// The run was stopped.
    Cancelled,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(what) => what.fmt(f),
            Self::Library(text) => f.write_str(text),
            Self::Cancelled => RunError::Cancelled.fmt(f),
        }
    }
}

impl std::error::Error for Refused {}

impl From<Missing> for Refused {
    fn from(what: Missing) -> Self {
        Self::Missing(what)
    }
}

impl From<RunError> for Refused {
    fn from(cause: RunError) -> Self {
        match cause {
            RunError::Cancelled => Self::Cancelled,
            cause => Self::Library(cause.to_string()),
        }
    }
}

/// The library over real trades.
///
/// `L` makes a deal's run out of what the terminal holds: the prints with their quantities and the
/// candles ([`DealRun::new`]). It is asked on the pool's threads, when a deal is run, so that no
/// more tapes are in memory than runs are under way.
pub struct Backtest<L> {
    engine: Engine,
    load: L,
    places: HashMap<DealKey, Place>,
}

impl<L> Backtest<L>
where
    L: Fn(&Deal) -> Result<DealRun, Missing> + Sync,
{
    /// Args:
    ///     library: The library.
    ///     deals: Every deal of the scope, with a tape or without: a real trade knows its place by
    ///         the ones beside it. A deal not among them is taken for one that stood alone.
    ///     load: Makes a deal's run.
    pub fn new<'a>(library: Library, deals: impl IntoIterator<Item = &'a Deal>, load: L) -> Self {
        Self::over(Engine::new(library), deals, load)
    }

    /// [`Self::new`] over whoever has the library elsewhere.
    pub fn by<'a>(runner: Arc<Runner>, deals: impl IntoIterator<Item = &'a Deal>, load: L) -> Self {
        Self::over(Engine::by(runner), deals, load)
    }

    fn over<'a>(engine: Engine, deals: impl IntoIterator<Item = &'a Deal>, load: L) -> Self {
        Self {
            engine,
            load,
            places: answer::places(deals),
        }
    }

    /// How many of the deals the library repeats under the settings they were traded with. It tells
    /// how far the library is to be trusted with the strategy, and nothing of any one run over a
    /// deal's tape: a shot is begun with the very order that was filled
    /// ([`DealRun::begun_with_its_order`]).
    ///
    /// Args:
    ///     rows: Each deal with EVERY field its strategy held at the entry, in strategy spelling:
    ///         a field left out runs at the library's default.
    ///     control: Stop and progress of this pass alone; its `completed` counts the deals.
    pub fn trust(
        &self,
        rows: &[(&Deal, &HashMap<String, String>)],
        control: &SearchHandle,
    ) -> Trust {
        Trust::of(&self.engine.annotated(
            rows,
            control,
            |&(deal, own)| {
                let run = (self.load)(deal)?.begun_with_its_order(deal);
                Ok((run.job(strategy::variant(own, &Vec::new())?), ()))
            },
            |&(deal, _), (), report| answer::repeats(deal, report, self.place(deal)),
        ))
    }

    /// Where the deal stands among the strategy's other real trades.
    fn place(&self, deal: &Deal) -> Place {
        let known = self.places.get(&deal.key()).copied();
        known.unwrap_or_else(|| Place::alone(deal))
    }
}
