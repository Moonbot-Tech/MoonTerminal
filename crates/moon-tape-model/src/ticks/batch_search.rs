//! The search of the "Backtest" axis: the search of "Entry/Exit" ([`super::search`]) with its
//! points priced by an outside engine instead of the tape model.
//!
//! The walk, the split and its purge, the trade floor, the risk limits, the dependents, the
//! pinned fields, the restarts, the trim, the handle and the answer are that search's own code.
//! What is here is what an engine needs of it: an engine runs one deal's tape for many variants
//! at once far cheaper than one by one, so the points a walk names ahead are gathered into
//! batches ([`pricer`]), every variant is priced once, and two checks of the answer come with it
//! ([`checks`]).
//!
//! Where it differs from the model's search, because the engine does:
//!
//! - any field of a strategy can be varied, not only the modelled ones ([`schema_field`]); a
//!   modelled one keeps the kinds it is offered to;
//! - the restarts run one after another: the engine runs the deals of a batch side by side, and a
//!   later restart finds most of its points priced by the ones before;
//! - a deal the engine has no answer for refuses the point, and one it has none for under the
//!   strategies as they stand is left out of the sample; on the deals held back, which refuse
//!   nothing, it counts as one the answer left open;
//! - a sample under [`MIN_SEARCH_DEALS`] is refused before it is searched, not after;
//! - the exit is walked under every entry point only when the caller asks ([`BatchSearch::nest`]);
//! - a hard cancel answers nothing even when some restarts had finished.
//!
//! A sample is of real trades, or of anything else an engine runs as one piece and that may make
//! several trades ([`SampleItem`]); below, a "deal" is an item of it.
//!
//! One thing it does not reach: `BuyModifier` or `DetectModifier` with every `Add*` term at zero.
//! Either half alone moves nothing, and the walk that leaves such a corner for the sell and the
//! stop (`search::coupled`) reads the model's parameters, which have no such level.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use super::mshot::EntryMethod;
use super::params::{ParamGroup, ParamKind, ParamSection, TICK_PARAMS, TickParam};
use super::search::{
    MIN_SEARCH_DEALS, PreparedDeal, ReplayedDeal, SampleItem, SearchMiss, SearchParams, SearchSize,
    Suggested, of_scope, size_over, suggest_by, unlocked,
};
use super::settings::ModelSettings;
use crate::threshold_search::SearchHandle;

mod checks;
mod pricer;
pub use checks::{Checks, FieldNeighbours, Gain, Neighbour};
use pricer::BatchPricer;

/// One variant: `(field, value)` pairs in strategy spelling, laid over each deal's own strategy.
/// A threshold of a custom EMA formula is a field of its own here (`SellByCustomEMA#1`), which no
/// engine knows: the scorer folds it into each deal's own formula with
/// `params::fold_formula_edits`, as a write of the variant does.
pub type Changes = Vec<(String, String)>;

/// The variants an engine runs together over one tape; a batch is filled up to it.
pub const GROUP: usize = 64;

/// What one item of the sample came to under one variant: one entry for a real trade; for an item
/// that may make several, one for each, or a single [`ReplayedDeal::not_entered`].
pub type Results = Vec<ReplayedDeal>;

/// An outside engine that prices variants over the items of a sample: real trades, or anything
/// else that is a [`SampleItem`].
pub trait BatchScorer<D = PreparedDeal>: Sync {
    /// Price every variant on every deal.
    ///
    /// The answer for a (deal, variant) pair must not depend on what else is in the batch, nor on
    /// when it is asked for: every pair is priced once and compared with pairs priced earlier. An
    /// engine with random delays runs in its repeatable mode, under one seed.
    ///
    /// Args:
    ///     deals: Items of the sample; each is known by its [`SampleItem::key`].
    ///     variants: What each variant changes; an empty one is the deal's strategy as it stands.
    ///     cancelled: Whether to give the batch up; asked as often as the engine can afford.
    ///
    /// Returns:
    ///     Per deal, in the order given, each variant's results in the variants' order; `None` when
    ///     the batch was cancelled. A pair left out reads as [`ReplayedDeal::failed`], and so
    ///     does every pair of a batch given up with nobody asking.
    fn price(
        &self,
        deals: &[D],
        variants: &[Changes],
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Option<Vec<Vec<Results>>>;
}

/// One search over an outside engine.
pub struct BatchSearch<'a, D = PreparedDeal> {
    /// What the search varies and how, as for the model's search. `vary_entry` and `vary_exit`
    /// pick among [`Self::fields`]; `model` is not read, but for the corridor rule, which holds
    /// both bounds whatever the entry method says.
    pub params: SearchParams<'a>,
    /// Every field the axis offers, the locked ones among them: a switch the search turns on
    /// completes a locked field too.
    pub fields: &'a [&'static TickParam],
    /// Whether a search of both groups walks the exit under every entry point it scores
    /// (`params.screen_entry` keeps the best few of each step), as the model's search does. It
    /// reaches an entry that pays only with its own exit, at several times to hundreds of times
    /// the price; without it one walk turns the fields of both groups. [`batch_search_size`]
    /// says what either costs.
    pub nest: bool,
    pub scorer: &'a dyn BatchScorer<D>,
}

/// What a search over an engine answers.
#[derive(Debug)]
pub struct BatchSuggested {
    /// The answer, the point beside it and the searched fields, as the model's search gives them.
    pub suggested: Suggested,
    /// What the answer rests on; `None` without an answer.
    pub checks: Option<Checks>,
    /// What the run asked of the engine.
    pub work: BatchWork,
}

/// What one run asked of the engine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BatchWork {
    /// Calls of [`BatchScorer::price`].
    pub batches: usize,
    /// Tapes run: the deals of every batch, once per started [`GROUP`] of its variants.
    pub runs: usize,
    /// Variants priced over the training deals, each once.
    pub variants: usize,
    /// (Deal, variant) pairs priced, the base, the holdout and the checks among them.
    pub evaluations: usize,
    /// Deals left out of the sample because the engine had no answer for them under the
    /// strategies as they stand, with or without the held edits.
    pub failed_deals: usize,
}

/// Run the search on the calling thread.
///
/// Args:
///     deals: The sample, in the order its items were over ([`SampleItem::over_ms`]).
///     search: What to vary, how hard to look, and the engine.
///     handle: Stop and progress; a fresh one per run. A kept Stop still prices what finishes the
///         answer: its trim, its holdout and its checks.
pub fn suggest_batched<D: SampleItem>(
    deals: &[D],
    search: &BatchSearch<'_, D>,
    handle: &SearchHandle,
) -> BatchSuggested {
    let params = SearchParams {
        model: ModelSettings {
            entry_method: EntryMethod::Model,
            ..search.params.model
        },
        ..search.params
    };
    let pricer = BatchPricer::new(search, &params, handle);
    let mut suggested = suggest_by(deals, &params, handle, &pricer);
    let mut checks = match &suggested.result {
        Ok(found) => pricer.checks(found),
        Err(_) => None,
    };
    if handle.aborts_trim() {
        (suggested.result, suggested.candidate, checks) = (Err(SearchMiss::Nothing), None, None);
    }
    BatchSuggested {
        suggested,
        checks,
        work: pricer.work(),
    }
}

/// How much a search over an engine asks of it, known before it runs.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BatchSize {
    /// The variants, counted as the model's search counts its points: every value of every varied
    /// field, though a field out of effect costs the engine nothing.
    pub size: SearchSize,
    /// Deals the search fits on.
    pub deals: usize,
}

impl BatchSize {
    /// (Deal, variant) pairs to price.
    pub fn evaluations(&self) -> f64 {
        self.size.points * self.deals as f64
    }
}

/// The size of a search whose training slice holds `deals` (`search::train_len`).
pub fn batch_search_size<D>(search: &BatchSearch<'_, D>, deals: usize) -> BatchSize {
    let offered = of_scope(search.fields.iter().copied(), &search.params).collect();
    let fields = unlocked(offered, &search.params);
    BatchSize {
        size: size_over(&search.params, &fields, search.nest),
        deals,
    }
}

/// How a field of the strategy schema is typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldValues<'a> {
    /// A number; its candidate values are the grid's.
    Number,
    /// `YES` / `NO`.
    Switch,
    /// One of these spellings.
    Choice(&'a [String]),
}

/// The search's descriptor of any strategy field: the axis' own ([`TICK_PARAMS`]) where the model
/// has the field, else one made from the live schema and kept for the process — a field asked for
/// again is the same descriptor, so what is kept is bounded by the schema.
///
/// Args:
///     key: The field, as a strategy stores it.
///     group: Whether it moves the entry or the exit.
///     values: How it is typed.
pub fn schema_field(key: &str, group: ParamGroup, values: FieldValues<'_>) -> &'static TickParam {
    static MADE: Mutex<Vec<&'static TickParam>> = Mutex::new(Vec::new());
    if let Some(known) = TICK_PARAMS.iter().find(|field| field.key == key) {
        return known;
    }
    let typed = |kind: &ParamKind| match (kind, values) {
        (ParamKind::Num, FieldValues::Number) | (ParamKind::Bool, FieldValues::Switch) => true,
        (ParamKind::Enum(have), FieldValues::Choice(want)) => {
            have.iter().copied().eq(want.iter().map(String::as_str))
        }
        _ => false,
    };
    let mut made = MADE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(known) = made
        .iter()
        .find(|field| field.key == key && field.group == group && typed(&field.kind))
    {
        return known;
    }
    let keep = |text: &str| -> &'static str { Box::leak(text.into()) };
    let field: &'static TickParam = Box::leak(Box::new(TickParam {
        key: keep(key),
        group,
        section: ParamSection::Filters,
        kind: match values {
            FieldValues::Number => ParamKind::Num,
            FieldValues::Switch => ParamKind::Bool,
            FieldValues::Choice(options) => {
                ParamKind::Enum(options.iter().map(|o| keep(o)).collect::<Vec<_>>().leak())
            }
        },
        kinds: &[],
        not_kinds: &[],
    }));
    made.push(field);
    field
}

/// The held edits as the search leaves them, by field.
type Held = HashMap<String, String>;

#[cfg(test)]
mod tests;
