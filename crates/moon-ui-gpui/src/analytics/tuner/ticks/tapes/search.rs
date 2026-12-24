//! The search over the tapes: the backtest's side of what `variants.rs` runs and `estimate.rs`
//! prices.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;
use std::time::Duration;

use gpui::Context;
use moon_backtest::tuner::TapeTask;
use moon_core::db::tuner::ticks::batch_search::{
    BatchScorer, BatchSearch, batch_search_size, suggest_batched,
};
use moon_core::db::tuner::ticks::params::TickParam;
use moon_core::db::tuner::ticks::search::{SampleItem as _, SearchParams, SearchSize, train_len};
use moon_core::db::tuner::ticks::tapes::lost_since;

use super::super::axis::TicksAxis;
use super::super::variants::SearchSample;
use super::count::unasked;
use super::ground::Placed;
use crate::analytics::AnalyticsView;

/// (Tape, variant) pairs up to which a search of both groups walks the exit under every entry it
/// tries: it reaches an entry that pays only with its own exit, at many times the price.
const NEST_EVALUATIONS: f64 = 60_000.0;

/// The search over `fields`, as it is run and as it is counted: `tapes` is its training slice.
fn search_over<'a>(
    fields: &'a [&'static TickParam],
    params: &SearchParams<'a>,
    tapes: usize,
    scorer: &'a dyn BatchScorer<TapeTask>,
) -> BatchSearch<'a, TapeTask> {
    let mut search = BatchSearch {
        // The corridor rule reads the model's entry, which no tape carries.
        params: SearchParams {
            keep_corridor: false,
            ..*params
        },
        fields,
        nest: true,
        scorer,
    };
    search.nest = batch_search_size(&search, tapes).evaluations() <= NEST_EVALUATIONS;
    search
}

/// How much a search runs, its time estimate being priced on it; `None` without a library.
pub(in crate::analytics::tuner::ticks) fn size(
    fields: &[&'static TickParam],
    params: &SearchParams<'_>,
    tapes: usize,
) -> Option<SearchSize> {
    let scorer = unasked(super::library::loaded()?);
    let mut size = batch_search_size(&search_over(fields, params, tapes, &scorer), tapes).size;
    // A variant is priced once however many starts come to it, and one field has no more of them
    // than its values.
    if size.entry_fields + size.exit_fields == 1 {
        let values = (fields.iter())
            .filter(|field| !params.locked.contains(field.key))
            .map(|field| params.grids.arity(field))
            .max();
        size.points = size.points.min(values.unwrap_or_default() as f64);
        size.fresh = size.fresh.min(size.points);
    }
    Some(size)
}

/// How long the library takes for so many variants over so many tapes for one kind, by its own
/// measure of the reference machine: the estimate of a first search, before one was timed here.
pub(in crate::analytics::tuner::ticks) fn first_run(
    kind: &str,
    tapes: usize,
    variants: f64,
) -> Option<Duration> {
    let library = super::library::loaded()?;
    let kinds = std::iter::repeat_n(kind, tapes);
    Some(unasked(library).estimate(kinds, variants.clamp(0.0, 1e9) as usize))
}

impl AnalyticsView {
    /// The search's sample: the runs "Count" would make, in the order they were over.
    pub(in crate::analytics::tuner::ticks) fn tapes_sample(
        &self,
        cx: &Context<Self>,
    ) -> Option<SearchSample> {
        let ground = self.tapes_ground(cx)?;
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let at = tapes.played_at(&tapes.shown());
        // A store that lets tapes go under the search leaves its variants to different ones.
        let (read_after, listed) = (tapes.read_after, Arc::clone(&ground.listed));
        let places: BTreeSet<usize> = at.iter().map(|&(tape, _)| tape).collect();
        let lost = move || {
            let of: Vec<_> = places.iter().map(|&at| &listed.list.tapes[at]).collect();
            lost_since(&of, read_after)
        };
        let mut tasks: Vec<TapeTask> = (ground.tasks(at.into_iter()).into_iter())
            .map(|Placed { task, .. }| task)
            .collect();
        TapeTask::sort(&mut tasks);
        // A tape several strategies are run over is one tape, on whichever side of the split.
        let keys: Vec<_> = tasks
            .iter()
            .map(|task| (task.key.clone(), task.trade))
            .collect();
        let told = move |train: usize| {
            let tapes = |of: &[_]| of.iter().collect::<HashSet<_>>().len();
            let (train, held) = keys.split_at(train.min(keys.len()));
            (tapes(train), tapes(held))
        };
        Some(SearchSample {
            over_ms: tasks.iter().map(TapeTask::over_ms).collect(),
            told: Box::new(told),
            run: Box::new(move |fields, params, handle| {
                let backtest = ground.with_round_trips().backtest();
                let over: Vec<i64> = tasks.iter().map(TapeTask::over_ms).collect();
                let train = train_len(&over, params.train_frac);
                let search = search_over(fields, params, train, &backtest);
                let found = suggest_batched(&tasks, &search, handle);
                log::info!(
                    target: moon_core::diagnostics::TICKS_AXIS_TARGET,
                    "[x] tapes search: the backtest ran {:?}",
                    found.work
                );
                (found.suggested, found.checks, lost())
            }),
        })
    }
}
