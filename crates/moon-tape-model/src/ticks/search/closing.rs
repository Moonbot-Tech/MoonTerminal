//! What a point must keep so that every trade it buys can close while it lasts (the developer,
//! 2026-09-24): "something must work on every trade — the stop, or the trailing without a take
//! profit; a trade closes by its stop or its sell". The second and third stops live on the first
//! (`UseStopLoss`), and a trailing with a take profit stands nowhere until the take profit is
//! passed, so neither guards a trade on its own.

use std::collections::HashMap;

use super::{
    Bases, Point, PreparedDeal, SampleItem, SearchParams, Tally, params_of, point_of, results,
};
use crate::ticks::EntryParams;
#[cfg(test)]
use crate::ticks::Fill;
use crate::ticks::exit::ExitParams;
use crate::ticks::settings::ModelSettings;

/// Whether every strategy of the point keeps a guard that stands from the fill on: a stop, or a
/// trailing stop without a take profit.
pub(super) fn protected(per_base: &[(EntryParams, ExitParams)]) -> bool {
    per_base.iter().all(|(_, exit)| guarded(exit))
}

/// How many of the strategies `owns` a variant's `values` would leave with nothing standing to
/// close a trade — the rule the search refuses a point by ([`protected`]), asked of a variant as
/// it will be written, typed or found.
///
/// Args:
///     owns: Each strategy's own values, once per strategy.
///     defaults: The live schema's numeric defaults.
///     kind: The strategies' kind, for the entry model; the guard is the exit's either way.
///     values: The variant's changes, in strategy spelling.
///     model: The model's own settings.
pub fn unguarded_strategies<'a>(
    owns: impl IntoIterator<Item = &'a HashMap<String, String>>,
    defaults: &HashMap<String, f64>,
    kind: &str,
    values: &[(String, String)],
    model: ModelSettings,
) -> usize {
    let point = point_of(values);
    let held = HashMap::new();
    owns.into_iter()
        .filter(|own| {
            let (_, exit) = params_of(own, &held, defaults, &point, kind, model.sanitized());
            !guarded(&exit)
        })
        .count()
}

/// One strategy's guard.
fn guarded(exit: &ExitParams) -> bool {
    exit.use_stop_loss || (exit.trailing_pct != 0.0 && exit.trailing_take_profit_pct.is_none())
}

/// One point's replay of a slice, read the two ways the search needs it: the trades it closed
/// inside the tape, and how many deals it bought and left open there.
#[derive(Clone, Debug, Default)]
pub(in crate::ticks) struct Replayed {
    /// Deals with a fill but no judgeable exit; the entire point must be refused.
    pub(in crate::ticks) unjudged: usize,
    /// The deals the point bought and closed inside the tape, in order.
    pub(in crate::ticks) closed: Tally,
    /// The deals the point bought and closed neither inside the tape nor provably in a hole of
    /// it ([`crate::ticks::Outcome::left_open`]).
    pub(in crate::ticks) open: usize,
}

impl Replayed {
    /// Answer only when every bought deal has a judged close inside the tape. Dropping an
    /// unjudged or open deal would reward a point for losses absent from its scored sample.
    pub(super) fn closed_all(&self) -> Option<&Tally> {
        (self.open == 0 && self.unjudged == 0).then_some(&self.closed)
    }
}

/// Replay `deals` under `params` on the entry `fills` read for them
/// ([`super::fills::FillCache`]), folding closed profits in simulated close order.
#[cfg(test)]
pub(super) fn replay(
    deals: &[PreparedDeal],
    of_deal: &[usize],
    params: &[(EntryParams, ExitParams)],
    fills: &[Option<Fill>],
) -> Replayed {
    fold_replays(results(deals, of_deal, params, Some((fills, &[]))))
}

/// Fold closed profits in simulated close order.
pub(super) fn fold_replays(mut results: Vec<super::ReplayedDeal>) -> Replayed {
    let mut replayed = Replayed {
        unjudged: results.iter().filter(|deal| deal.unjudged).count(),
        closed: Tally::default(),
        open: results.iter().filter(|deal| deal.left_open).count(),
    };
    results.retain(|deal| deal.result.is_some());
    results.sort_by_key(|deal| deal.exit_ms);
    for deal in results {
        if let Some((money, _)) = deal.result {
            replayed.closed.push(money);
        }
    }
    replayed
}

/// What a sample comes to at its base: the kept deals, their base indices, the excluded ids, and
/// the number closed as-is but open with held edits.
pub(in crate::ticks) type Closable<D = PreparedDeal> = (Vec<D>, Vec<usize>, Vec<i64>, usize);

/// The sample less the deals the strategies as they stand leave open inside the tape — the
/// variant's held edits over them and nothing else moved, completed as every point is
/// (`deps::Dependents::complete`), over the same bases the search then scores on: restart 0's
/// point less the fields it pins on their grids (`pinned`) — with the kept deals' indices into
/// `bases.owns`, and the dropped deals' ids.
///
/// Such a deal is no point's doing: a gap in its tape, a rule the model does not have. Held in the
/// sample it would refuse every point, the strategy itself among them, and the search could not
/// move even the one field it was asked about (LinKvo, 2026-09-24: "the stops are in the strategy
/// and must stay; only the selected field is searched"). A point is still refused when it leaves
/// open a deal the strategies as they stand close ([`Replayed::closed_all`]).
///
/// Args:
///     deals: The sample, each tape limited to its deal's held trail.
///     bases: The sample's bases ([`Bases::of`] over `deals`), kept by the search as they are.
///     params: The search's parameters: the held edits, the defaults, the kind, the model.
///     deps: The search's completion ([`super::deps::dependents_of`]) over `bases`.
///
/// Returns:
///     Kept deals, their base indices, excluded ids, and the number closed as-is but open with
///     held edits. The as-is replay starts from its own empty-point completion.
pub(super) fn closable_at_base(
    deals: &[PreparedDeal],
    bases: &Bases<'_>,
    params: &SearchParams<'_>,
    deps: &super::deps::Dependents,
) -> Closable {
    let base_for = |held: &HashMap<String, String>| {
        let point = deps.complete(&Point::new(), &bases.owns, held, params.defaults);
        bases.params(
            held,
            params.defaults,
            &point,
            params.kind,
            params.model.sanitized(),
        )
    };
    let base = base_for(params.held);
    let as_is = (!params.held.is_empty()).then(|| {
        let empty_held = HashMap::new();
        let base = base_for(&empty_held);
        results(deals, &bases.of_deal, &base, None)
    });
    let at_base = results(deals, &bases.of_deal, &base, None);
    split_open(
        deals,
        bases,
        |i| at_base[i].left_open,
        |i| {
            as_is
                .as_ref()
                .is_some_and(|as_is| as_is[i].result.is_some())
        },
    )
}

/// The split of [`closable_at_base`] over results already at hand.
///
/// Args:
///     deals: The sample.
///     bases: The sample's bases.
///     left_open_at: Whether the deal of this index is left open under the held edits.
///     closed_as_is: Whether it is closed without them; asked of an open one alone, and `false`
///         with nothing held.
pub(in crate::ticks) fn split_open<D: SampleItem>(
    deals: &[D],
    bases: &Bases<'_>,
    left_open_at: impl Fn(usize) -> bool,
    closed_as_is: impl Fn(usize) -> bool,
) -> Closable<D> {
    let mut kept = Vec::with_capacity(deals.len());
    let mut of_kept = Vec::with_capacity(deals.len());
    let mut left_open = Vec::new();
    let mut left_open_by_held = 0;
    for (i, (deal, &base_of)) in deals.iter().zip(&bases.of_deal).enumerate() {
        if left_open_at(i) {
            left_open.push(deal.id());
            if closed_as_is(i) {
                left_open_by_held += 1;
            }
        } else {
            kept.push(deal.clone());
            of_kept.push(base_of);
        }
    }
    if !left_open.is_empty() {
        log::info!(
            target: crate::observe::TICKS_AXIS_TARGET,
            "[x] ticks search: {} of {} deal(s) the strategies as they stand leave open inside the tape are out of the sample: {:?}",
            left_open.len(),
            deals.len(),
            left_open
        );
    }
    (kept, of_kept, left_open, left_open_by_held)
}

#[cfg(test)]
mod tests;
