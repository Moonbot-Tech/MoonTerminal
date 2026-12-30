//! The search of the "Entry/Exit" axis: coordinate descent with restarts over the discrete
//! grids the caller hands it ([`SearchParams::grids`], `params::range`), scoring a point by REPLAYING every covered deal under it — the shape
//! of `threshold_search`, with the SQL mask replaced by [`simulate`]. Restart 0 starts from the
//! strategy itself, but for a field it holds off the field's grid ([`pinned`]); the others from
//! the strategy moved a few steps on a few fields, each walking
//! the fields in an order of its own. A pass that moves no single field then tries PAIRS of the
//! Entry group's number fields, one a step down and another a step up, so a corridor's distance
//! can move between the base fields and the modifiers ([`descend`]). A search of both groups
//! scores every entry point by a descent of the exit under it ([`nested`]), so an entry that pays
//! only with its own exit is reached.
//!
//! A point is a set of strategy values in the strategy's own spelling, laid over the values
//! each deal's OWN strategy holds now ([`PreparedDeal::own`]) — a field the point leaves alone
//! runs every deal at its strategy's value, never at a default because the selected strategies
//! disagree on it; the model's parameter structs are built from that overlay through
//! the same builders the grid's "now" column uses, so what the search varies is exactly what
//! Save writes. Only the fields of the groups the caller switched on are searched, minus the
//! ones it locked.
//!
//! The objective is the total result over the fitted deals, in the scope's metric and net of
//! each deal's own execution cost as the "Fact" column counts it
//! ([`super::Outcome::profit_metric`]), with at least `min_n` of them still trading, ties broken
//! by the profit factor — `metrics::Tally`, the same figures the KPI matrix prints. A deal the
//! variant never fills is not a trade and drops out of `n`; the caller prints "by N of M" beside
//! the column so a variant that wins by trading less is visible as such. A point that buys a deal and does not close it inside its tape, or leaves a strategy
//! with nothing standing to close a trade, is never the answer ([`closing`], the developer,
//! 2026-09-24): dropping the deal would reward the loss it carries past the tape. A search of the
//! Entry group still steers by such a point — by what it makes on the deals it closed — and walks
//! the exit under it to close the rest; the best one that leaves deals open is handed back beside
//! the answer, for the axis to lay over В1 with its open deals counted ([`candidate`], LinKvo,
//! 2026-10-07). A point that closes every deal is refused outright
//! whose max drawdown or win rate on the fitted deals is worse than the fact's there by more
//! than the risk limits allow ([`risk`]). A switch the point turns on brings the values it
//! needs ([`deps`]).
//!
//! A MoonShot variant's entry is replayed the way the caller's model settings pick
//! ([`super::mshot::EntryMethod`]): the corridor model from the order's creation, or the fact's
//! order shifted at the spike. The trade's own settings take the fact's fill either way, and a
//! field the picked method does not read is not searched
//! ([`super::mshot::EntryMethod::reads`]).
//!
//! The search is one whoever prices its points ([`pricer::Pricer`]): the tape model here, or an
//! outside engine that prices many points at once (`super::batch_search`).
//!
//! Chronological order is kept on purpose: the train/holdout cut and the drawdown read the
//! SEQUENCE, and the deals arrive sorted by close from `read_deals`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rayon::prelude::*;

use super::exit::line::LinePoint;
use super::mshot::{CorridorStep, EntryMethod, MshotEntry, MshotParams};
use super::params::range::Grids;
use super::params::{ParamGroup, ParamKind, StrategyValues, TICK_PARAMS, TickParam, exit_params};
use super::settings::ModelSettings;
use super::unmodelled::same_value;
use super::{
    Deal, Deltas, EntryParams, ExitModel, ExitParams, Fill, Outcome, custom_ema::SeriesMemo,
    simulate, simulate_prepared,
};
use crate::metrics::Tally;
use crate::tape::Tick;
use crate::threshold_search::search::{install, install_column, restart_seed};
use crate::threshold_search::{SearchHandle, train_split};

/// types items for tick searches.
mod types;
pub use types::{
    Candidate, DEFAULT_MAX_PASSES, DEFAULT_RESTARTS, PreparedDeal, SampleItem, SearchMiss,
    SearchParams, SearchResult, SearchStats,
};

/// descent items for tick searches.
mod descent;
use descent::*;

/// scoring items for tick searches.
mod scoring;
use scoring::*;
pub use scoring::{
    CorridorCheck, ReplayedDeal, VariantScore, check_corridors, fold, purged_train, train_len,
};

/// What prices a search's points.
mod pricer;
use pricer::*;
pub(in crate::ticks) use pricer::{Pricer, Slice, Spot};

/// tally items for tick searches.
mod tally;
use tally::*;
pub(in crate::ticks) use tally::{Cut, cut_with};
pub use tally::{
    DealResults, MIN_HOLDOUT, MIN_SEARCH_DEALS, VariantPicture, comparable, default_min_n,
    fact_tally, sample_floor, variant_picture, variant_tally, variant_tally_by_deal,
};

/// Run the search.
///
/// Args:
///     deals: The covered deals, chronological by close.
///     params: What to vary and how hard to look.
///     handle: Stop and progress; a fresh one per run.
///
/// Returns:
///     The best point found, or why there is none ([`SearchMiss`]): nothing to search or a
///     stop, no point that keeps `min_n` trades — the richest point under the floor is not what
///     the caller asked for — none that keeps the corridor, none that closes what it buys, or
///     none within the risk limits.
pub fn suggest(
    deals: &[PreparedDeal],
    params: &SearchParams<'_>,
    handle: &SearchHandle,
) -> Result<SearchResult, SearchMiss> {
    suggest_with_candidate(deals, params, handle).result
}

/// What a search answers, and the point beside it that leaves deals open.
#[derive(Debug)]
pub struct Suggested {
    /// The answer, or why there is none — as [`suggest`].
    pub result: Result<SearchResult, SearchMiss>,
    /// The best point a search of the Entry group met that leaves deals of the training slice
    /// open inside the tape, when it earns more on the deals it closed than the answer — or
    /// when there is no answer ([`candidate`]). Never [`Self::result`]: what its open deals make
    /// is on no record, so a caller that shows it says how many it left open.
    pub candidate: Option<Candidate>,
    /// The fields the search varied, sorted — as [`SearchResult::searched`], and there too when
    /// the search has no answer, so a candidate can be laid over them.
    pub searched: Vec<String>,
}

impl Suggested {
    /// Hold the answer to the sample floor over the deals that were scored: those the strategies as
    /// they stand leave open, or place nearer the price than the trade did, are cut from a sample
    /// first. A sample too small to search has no point worth showing beside its refusal either.
    ///
    /// Args:
    ///     sample: The deals the search was given.
    pub fn over_floor(mut self, sample: usize) -> Self {
        self.result = self.result.and_then(|found| {
            let cut = found.stats.left_open + found.stats.nearer_corridor;
            sample_floor(sample.saturating_sub(cut)).map(|()| found)
        });
        if matches!(self.result, Err(SearchMiss::TooFew { .. })) {
            self.candidate = None;
        }
        self
    }
}

/// Run the search, and keep the point that leaves deals open beside its answer
/// ([`Suggested::candidate`]); arguments as for [`suggest`].
pub fn suggest_with_candidate(
    deals: &[PreparedDeal],
    params: &SearchParams<'_>,
    handle: &SearchHandle,
) -> Suggested {
    // The whole search in the tuner's pool, not only its restart fan-out: the base score, the
    // cut, the refusal count, the trim and the held-back score replay the sample in parallel too,
    // and outside the pool they would reach rayon's global one. The nested `install` of the
    // restarts runs in place.
    install(|| suggest_by(deals, params, handle, &ModelPricer::default()))
}

/// [`suggest_with_candidate`] on the calling thread, its points priced by `pricer`.
pub(in crate::ticks) fn suggest_by<D: SampleItem>(
    deals: &[D],
    params: &SearchParams<'_>,
    handle: &SearchHandle,
    pricer: &dyn Pricer<D>,
) -> Suggested {
    let mut candidate = None;
    let result = search(deals, params, handle, pricer, &mut candidate);
    let mut searched: Vec<String> = searched_fields(params, pricer, &Bases::of(deals))
        .iter()
        .map(|f| f.key.to_string())
        .collect();
    searched.sort();
    Suggested {
        result,
        candidate,
        searched,
    }
}

/// The fields a search varies on the strategies of `bases`.
fn searched_fields<D: SampleItem>(
    params: &SearchParams<'_>,
    pricer: &dyn Pricer<D>,
    bases: &Bases<'_>,
) -> Vec<&'static TickParam> {
    let varied = unlocked(pricer.offered(params), params);
    deps::compatible_slots(varied, &bases.owns, params.held)
}

/// The search itself; `candidate_out` takes the point beside the answer ([`Suggested`]).
/// Training replays are purged against the holdout; folded replays share no per-request decisions.
fn search<D: SampleItem>(
    deals: &[D],
    params: &SearchParams<'_>,
    handle: &SearchHandle,
    pricer: &dyn Pricer<D>,
    candidate_out: &mut Option<Candidate>,
) -> Result<SearchResult, SearchMiss> {
    let fields = searched_fields(params, pricer, &Bases::of(deals));
    // A searched field starts from the strategies (or its grid step, `pinned`), never from what
    // the held edits put there (LinKvo, 2026-09-25: "a ticked field is searched anew, whatever
    // В1 holds"): its held value is set aside, and only the fields the search leaves alone are
    // held.
    let held: HashMap<String, String> = params
        .held
        .iter()
        .filter(|(key, _)| !fields.iter().any(|f| f.key == key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let params = &SearchParams {
        held: &held,
        ..*params
    };
    // The corridor rules hold only where the search moves an entry field: a searchable Entry
    // group whose every field is locked moves no corridor. Read off the group flag alone, an
    // exit search over strategies that already stand nearer the price than some trade ran had
    // every point refused for a corridor it could not move (LinKvo, 2026-12-07).
    let moves_entry = params.vary_entry && fields.iter().any(|f| f.group == ParamGroup::Entry);
    // The strategies of the WHOLE sample stay the bases throughout, a strategy whose every deal
    // leaves the sample below among them: where each number field starts, what completes a point
    // (`deps`) and the parameters built per base are then the same for the filter and for every
    // point scored after it, restart 0's included.
    let Cut {
        whole,
        start,
        deps,
        kept,
        of_kept,
        left_open,
        left_open_by_held,
        nearer,
    } = pricer.cut(deals, params);
    let deals = kept.as_slice();
    // A sample the corridor cut emptied is too small, not a search with nothing to do: said
    // as such, since a miss carries no stats to show the cut by.
    if deals.is_empty() && !nearer.is_empty() {
        return Err(SearchMiss::TooFew { n: 0 });
    }
    if deals.len() < pricer.least_deals() && !handle.is_cancelled() {
        return Err(SearchMiss::TooFew { n: deals.len() });
    }
    if deals.is_empty() || fields.is_empty() {
        return Err(SearchMiss::Nothing);
    }
    let closes: Vec<i64> = deals.iter().map(SampleItem::over_ms).collect();
    let train_n = train_len(&closes, params.train_frac);
    let train_indices = purged_train(deals, train_n);
    let purged = train_n - train_indices.len();
    let train: Vec<D> = train_indices.iter().map(|&i| deals[i].clone()).collect();
    let seed = params.seed.unwrap_or_else(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(1)
            | 1
    });
    let restarts = params.restarts.max(1);
    let max_passes = params.max_passes.max(1);
    let model = params.model.sanitized();
    let bases = Bases {
        owns: whole.owns,
        of_deal: of_kept,
    };
    let train_of: Vec<usize> = train_indices.iter().map(|&i| bases.of_deal[i]).collect();
    // A searched field some strategy holds off its grid starts every restart on the grid
    // (`pinned`): the value the range leaves out is never an answer by standing still.
    let pinned = pinned::off_grid(&fields, params.grids, &start, &bases.owns, params.defaults);
    // Held over the whole sample, the holdout included: a corridor nearer the price than a
    // trade's own is out whichever side of the cut the trade sits on.
    // An Entry field the search does not move but В1 holds moves the corridor of every point
    // alike: the sample was cut by the strategies as stored (`tally::nearer_at_base`), so such
    // an edit is held to the rule here.
    let holds_entry = params.held.keys().any(|key| {
        TICK_PARAMS
            .iter()
            .any(|f| f.key == key.as_str() && f.group == ParamGroup::Entry)
    });
    let guard =
        (params.keep_corridor && (moves_entry || holds_entry)).then(|| CorridorGuard::of(deals));
    // Which bases start with their corridor fields in order: the search must not invert one
    // that is, and must not be held hostage by one that already is — a strategy stored inverted
    // would otherwise refuse every point of a search that never touches its corridor. The
    // write warns about that one (`check_corridors`).
    let start_ordered: Vec<bool> = bases
        .params(
            params.held,
            params.defaults,
            &Point::new(),
            params.kind,
            model,
        )
        .iter()
        .map(|(entry, _)| ordered(entry))
        .collect();
    let evaluations = std::sync::atomic::AtomicUsize::new(0);
    // Why points were refused, for the answer's reason when none is left.
    let (cornered, unknown_take, unclosed, unjudged_refused) = (
        std::sync::atomic::AtomicUsize::new(0),
        std::sync::atomic::AtomicUsize::new(0),
        std::sync::atomic::AtomicUsize::new(0),
        std::sync::atomic::AtomicUsize::new(0),
    );
    // Every number field the point switches on stands at a value (`deps`).
    let per_base_at = |point: &Point| {
        let full = deps.complete(point, &bases.owns, params.held, params.defaults);
        bases.params(params.held, params.defaults, &full, params.kind, model)
    };
    let elsewhere = pricer.spends_elsewhere(&bases, params.held);
    let coupling = coupled::Coupling::of(&fields, &per_base_at).spent_elsewhere(elsewhere);
    // A point that inverts the corridor's two fields is never proposed, whatever the switch: the
    // searched fields are gridded one by one, and nothing else ties them. Only a search of the
    // Entry group can produce one — an Exit search leaves the strategy's own fields alone,
    // whatever they hold. Both rules read the entry alone, which is what lets the nested search
    // refuse an entry point before it searches the exit under it. Unknown variant takes are
    // refused here too, before either the fill cache or replay cache can score a guessed take —
    // and counted apart: a search refused for unknown takes is told so, not sent to the corridor.
    let breaks_corridor = |per_base: &[(EntryParams, ExitParams)]| {
        (moves_entry && inverts(&start_ordered, per_base))
            || guard
                .as_ref()
                .is_some_and(|g| !g.holds(&bases.of_deal, per_base))
    };
    let whole_slice = Slice {
        deals,
        of_deal: &bases.of_deal,
    };
    let corridor_refuses = |per_base: &[(EntryParams, ExitParams)]| {
        if breaks_corridor(per_base) {
            cornered.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return true;
        }
        let unknown = pricer.unknown_takes(whole_slice, per_base) > 0;
        if unknown {
            unknown_take.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        unknown
    };
    let train_slice = Slice {
        deals: &train,
        of_deal: &train_of,
    };
    // The points a walk is about to ask for, less those refused before a replay. Built side by
    // side: whoever prices them waits, and a point reads every field of every strategy.
    let look_ahead = |groups: &mut dyn Iterator<Item = Vec<Point>>| {
        let mut priced = groups.map(|points: Vec<Point>| {
            let complete =
                |point: &Point| deps.complete(point, &bases.owns, params.held, params.defaults);
            let allowed = |full: &Point| {
                let per_base = bases.params(params.held, params.defaults, full, params.kind, model);
                !breaks_corridor(&per_base) && closing::protected(&per_base)
            };
            install(|| points.par_iter().map(complete).filter(allowed).collect())
        });
        pricer.ahead(train_slice, params.held, &bases, &mut priced);
    };
    // Whether a stop cut a replay short: the walk under it read a refusal that is none.
    let interrupted = std::sync::atomic::AtomicBool::new(false);
    // A point's replay of the training slice, or `None` where it cannot trade at all: a corridor
    // rule refuses it, or a strategy is left with nothing standing to close a trade (`closing`).
    let replay_point = |point: &Point| -> Option<closing::Replayed> {
        let full = deps.complete(point, &bases.owns, params.held, params.defaults);
        let per_base = bases.params(params.held, params.defaults, &full, params.kind, model);
        if corridor_refuses(&per_base) {
            return None;
        }
        // Count requests past the corridor refusal, including a replay read from the memo.
        evaluations.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if !closing::protected(&per_base) {
            unclosed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return None;
        }
        // Refusals and tracker offers run for every request, whatever the pricer keeps.
        let spot = Spot {
            point: &full,
            held: params.held,
            bases: &bases,
            per_base: &per_base,
        };
        let Some(replayed) = pricer.replay(train_slice, &spot) else {
            interrupted.store(true, std::sync::atomic::Ordering::Relaxed);
            return None;
        };
        // Missing exit history refuses the whole point, like an unknown take above.
        if replayed.unjudged > 0 {
            unjudged_refused.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return None;
        }
        Some(replayed)
    };
    // A point the search may answer: one that closes every deal it bought (`closing`).
    let score_point = |point: &Point| -> Option<Tally> {
        let replayed = replay_point(point)?;
        let closed = replayed.closed_all().cloned();
        if closed.is_none() {
            unclosed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        closed
    };
    // Where the search starts on the training slice — the strategies under the held edits, held
    // to the rules an answer must keep — which the log sets the answer against. Not the base the
    // verdict uses: that one is `as_is` below.
    let base_score = score_point(&Point::new());
    // What a write of the answer replaces: the strategies with no held edit over them and no
    // field moved, replayed by the same model. The answer's verdict is held against this, so the
    // model's error on the scope is on both sides; `base_score` above carries the held edits and
    // the rules an answer must keep, neither of which the strategies as they stand answer to.
    // `None` where the replay is no account of them (`whole_replay`).
    let as_is = |slice: &[D], of: &[usize]| -> Option<Tally> {
        let none_held = HashMap::new();
        let point = deps.complete(&Point::new(), &bases.owns, &none_held, params.defaults);
        let per_base = bases.params(&none_held, params.defaults, &point, params.kind, model);
        let spot = Spot {
            point: &point,
            held: &none_held,
            bases: &bases,
            per_base: &per_base,
        };
        let slice = Slice {
            deals: slice,
            of_deal: of,
        };
        D::account(pricer.score(slice, &spot), slice.deals.len())
    };
    let base_train = as_is(&train, &train_of);
    // The fact on the same slice — the "Fact" column the KPI matrix compares a variant with, and
    // always there, where a replayed base may be refused — is what the risk limits hold a point
    // to (`risk`). Items without one are held to the base.
    let fact_or = |slice: &[D], base: &Option<Tally>| -> Tally {
        D::fact(slice).or_else(|| base.clone()).unwrap_or_default()
    };
    let fact_train = fact_or(&train, &base_train);
    let min_n = params
        .min_n
        .unwrap_or_else(|| D::least_trades(train.len(), base_train.as_ref()))
        .max(1);
    let risky = std::sync::atomic::AtomicUsize::new(0);
    let within_risk = |tally: &Tally| {
        let allowed = params.risk.allows(tally, &fact_train);
        if !allowed {
            risky.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        allowed
    };
    let evaluate = |point: &Point| -> Option<Tally> {
        let tally = score_point(point)?;
        within_risk(&tally).then_some(tally)
    };
    // The best points the restarts met: the one to answer, and the one beside it that leaves
    // deals open (`candidate`).
    let tracker = candidate::Tracker::default();
    // Points each restart scored, for the progress of a run whose restarts each take minutes
    // (`SearchHandle::scored`); a point the corridor refuses is counted too, as the size counts
    // it (`search_size`).
    let restart_scored: Vec<std::sync::atomic::AtomicUsize> = (0..restarts)
        .map(|_| std::sync::atomic::AtomicUsize::new(0))
        .collect();
    // How a restart scores a point, offering it to the tracker on the way. An exit search walks
    // by the answer's own score; a search of the Entry group steers by what a point makes on the
    // deals it closed (`Steer::Closed`) and, under an entry point, walks the exit to close its
    // deals first (`Steer::Closing`).
    let scored_in = |restart: usize, steer: Steer, point: &Point| -> Option<Tally> {
        handle.record_scored();
        restart_scored[restart].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let replayed = replay_point(point)?;
        if replayed.open > 0 {
            unclosed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            // An exit search answers or refuses; nothing else is made of an open point.
            if steer == Steer::Answer {
                return None;
            }
        }
        // The risk limits refuse what may be answered — a point that closes every deal, as they
        // always did. A point that leaves deals open is not refused by them: they would read a
        // curve with holes in it, and refuse the very points the exit walk passes through on its
        // way to closing them. It is held to them on the deals it closed only to be shown as the
        // candidate, uncounted, since nothing was refused.
        let within = if replayed.open == 0 {
            if !within_risk(&replayed.closed) {
                return None;
            }
            true
        } else {
            params.risk.allows(&replayed.closed, &fact_train)
        };
        if within {
            tracker.offer(point, &replayed, restart, min_n);
            #[cfg(test)]
            handle.answered(|| tracker.answer().is_some());
        }
        match steer {
            Steer::Answer => replayed.closed_all().cloned(),
            Steer::Closed => Some(replayed.closed),
            Steer::Closing => Some(candidate::closing_score(&replayed)),
        }
    };
    // The fields that move in pairs: the Entry group's numbers, where a corridor's distance is
    // shared between the base fields and the modifiers and one field alone cannot move it.
    let pairs: Vec<&'static TickParam> = if params.vary_entry {
        fields
            .iter()
            .filter(|f| f.group == ParamGroup::Entry && f.kind == ParamKind::Num)
            .copied()
            .collect()
    } else {
        Vec::new()
    };
    // Both groups searched: every entry point is scored by a search of the exit under it
    // (`nested`), each group with its own coupling — the Delta Modifiers diagonals are the exit's.
    let (entry_fields, exit_fields): (Vec<&'static TickParam>, Vec<&'static TickParam>) =
        fields.iter().partition(|f| f.group == ParamGroup::Entry);
    let nested_on = !entry_fields.is_empty() && !exit_fields.is_empty() && pricer.nests();
    let entry_coupling = coupled::Coupling::of(&entry_fields, &per_base_at);
    let exit_coupling =
        coupled::Coupling::of(&exit_fields, &per_base_at).spent_elsewhere(elsewhere);
    let entry_scored = std::sync::atomic::AtomicUsize::new(0);
    let refuses_entry = |entry: &Point| corridor_refuses(&per_base_at(entry));
    let same_entry = |a: &Point, b: &Point| {
        let full = [a, b].map(|p| deps.complete(p, &bases.owns, params.held, params.defaults));
        let built = full
            .each_ref()
            .map(|p| bases.params(params.held, params.defaults, p, params.kind, model));
        let spot = |i: usize| Spot {
            point: &full[i],
            held: params.held,
            bases: &bases,
            per_base: &built[i],
        };
        pricer.same_entry(&spot(0), &spot(1))
    };
    let run = |restart: usize| -> Option<Run> {
        handle.continue_restart()?;
        // Restart 0 starts from the base itself, in grid order, the fields pinned on
        // their grids aside. The others start from
        // the base moved a few steps on a few fields, and walk the fields in an order of
        // their own: a start anywhere on the grid lands far from anything a strategy
        // would run and descends into a worse valley every time (2026-09-24: 19 of 20
        // random restarts lost to restart 0 on every run).
        let mut order = fields.clone();
        let mut point = Point::new();
        if restart > 0 {
            let mut state = restart_seed(seed, restart);
            shuffle(&mut order, &mut state);
            perturb(&mut point, params.grids, &order, &start, &mut state);
        }
        for (key, value) in &pinned {
            point.entry(key).or_insert_with(|| value.clone());
        }
        let walked = if nested_on {
            // Each group in this restart's own order.
            let (entry, exit): (Vec<&'static TickParam>, Vec<&'static TickParam>) =
                order.iter().partition(|f| f.group == ParamGroup::Entry);
            let walk = nested::Nested {
                grids: params.grids,
                start: &start,
                entry: &entry,
                exit: &exit,
                pairs: &pairs,
                entry_coupling: &entry_coupling,
                exit_coupling: &exit_coupling,
                min_n,
                max_passes,
                handle,
                refused: &refuses_entry,
                searched: &entry_scored,
                screen: params.screen_entry,
                same_entry: &same_entry,
            };
            let inner = Hinted {
                score: |p: &Point| scored_in(restart, Steer::Closing, p),
                ahead: look_ahead,
            };
            let outer = Hinted {
                score: |p: &Point| scored_in(restart, Steer::Closed, p),
                ahead: look_ahead,
            };
            nested::descend_nested(point, &walk, &inner, &outer)
        } else {
            // An entry search steers by the deals a point closes; an exit search by the
            // answer's own score, as it always did.
            let steer = if params.vary_entry && !entry_fields.is_empty() {
                Steer::Closed
            } else {
                Steer::Answer
            };
            descend(
                point,
                params.grids,
                &order,
                &pairs,
                &coupling,
                &start,
                &Hinted {
                    score: |p: &Point| scored_in(restart, steer, p),
                    ahead: look_ahead,
                },
                None,
                min_n,
                max_passes,
                handle,
            )
        }?;
        if interrupted.load(std::sync::atomic::Ordering::Relaxed) {
            handle.note_abandoned();
            return None;
        }
        handle.record_finished_scored(
            restart_scored[restart].load(std::sync::atomic::Ordering::Relaxed),
        );
        handle.record_restart();
        Some(Run {
            restart,
            point: walked.point,
            score: walked.score,
            passes: walked.passes,
            converged: walked.converged,
        })
    };
    let runs: Vec<Run> = if pricer.side_by_side() {
        install(|| (0..restarts).into_par_iter().map(run).flatten().collect())
    } else {
        (0..restarts).filter_map(run).collect()
    };
    pricer.finishing(&train, &deals[train_n..]);
    // Among equal scores the LOWEST restart wins, so the parallel fan-out answers as a
    // sequential run would: in restart order, a later run takes the lead only by beating it.
    let mut runs = runs;
    runs.sort_by_key(|run| run.restart);
    // An end point by the parameters it comes to on every base, not by its spelling: restart 0
    // leaves an on-grid field at its base by not holding it, a random restart by holding the base's
    // value — or the schema default's, for a field the strategy leaves out — and those are one
    // end point, not two.
    let mut ends: Vec<(Point, Vec<(EntryParams, ExitParams)>)> = Vec::new();
    for run in &runs {
        let full = deps.complete(&run.point, &bases.owns, params.held, params.defaults);
        let per_base = bases.params(params.held, params.defaults, &full, params.kind, model);
        let known = ends.iter().any(|(point, built)| {
            let spot = |point, per_base| Spot {
                point,
                held: params.held,
                bases: &bases,
                per_base,
            };
            pricer.same(&spot(point, built), &spot(&full, &per_base))
        });
        if !known {
            ends.push((full, per_base));
        }
    }
    let distinct = ends.len();
    let restarts_done = runs.len();
    let answer = tracker.answer();
    if runs.is_empty() && (answer.is_none() || !handle.keeps()) {
        return Err(SearchMiss::Nothing);
    }
    // What the descents refused, read before the counts below and the trim add to it.
    let load = |c: &std::sync::atomic::AtomicUsize| c.load(std::sync::atomic::Ordering::Relaxed);
    let (cornered_n, unknown_take_n, unclosed_n, risky_n) = (
        load(&cornered),
        load(&unknown_take),
        load(&unclosed),
        load(&risky),
    );
    let unjudged_refused_n = load(&unjudged_refused);
    // A restart steered by the deals a point closes can end on one that leaves some open: it is
    // refused all the same, read the answer's way.
    let refused = runs
        .iter()
        .filter(|run| run.score.is_none() || (params.vary_entry && evaluate(&run.point).is_none()))
        .count();
    // The answer is the best point that closes every deal, met anywhere in any restart — a
    // descent steered by the deals closed need not stand on it at its end.
    let best_restart = answer.as_ref().map_or(0, |met| met.restart);
    let (passes, converged) = answer
        .as_ref()
        .and_then(|met| runs.iter().find(|run| run.restart == met.restart))
        .map_or((0, false), |run| (run.passes, run.converged));
    let (point, score) = match answer {
        Some(met) => drop_passengers(
            met.point,
            Some(met.score),
            &pinned,
            &Hinted {
                score: evaluate,
                ahead: look_ahead,
            },
            min_n,
            &|| handle.aborts_trim(),
        ),
        None => (Point::new(), None),
    };
    // Every point scored, the trim's trials included.
    let stats = SearchStats {
        requested: restarts,
        stopped: handle.abandoned(),
        restarts: restarts_done,
        best_restart,
        passes,
        converged,
        distinct,
        evaluations: evaluations.load(std::sync::atomic::Ordering::Relaxed),
        refused,
        left_open: left_open.len(),
        left_open_by_held,
        nearer_corridor: nearer.len(),
        entry_points: entry_scored.load(std::sync::atomic::Ordering::Relaxed),
        fills_reused: pricer.fills_reused(),
        cornered: load(&cornered),
        unknown_take: load(&unknown_take),
        unjudged_refused: load(&unjudged_refused),
    };
    // The strategies as they stand against the answer, on the slice both were fitted on: a best
    // below its own base is a search that could not reach the base — or one whose typed range
    // leaves the base's value out, which no restart stands on ([`pinned`]) — and the log says so.
    let rounded_profit = |t: &Tally| (t.profit * 100.0).round() / 100.0;
    // Which rule refused the base, when one did: how many deals' corridors it comes nearer
    // than, whether it inverts, whether it is guarded.
    let base_why = base_score.is_none().then(|| {
        let full = deps.complete(&Point::new(), &bases.owns, params.held, params.defaults);
        let per_base = bases.params(params.held, params.defaults, &full, params.kind, model);
        let nearer = guard.as_ref().map(|g| {
            g.deals
                .iter()
                .filter(|(i, own, deltas)| {
                    !keeps_corridor(&per_base[bases.of_deal[*i]].0, own, deltas)
                })
                .count()
        });
        (
            moves_entry && inverts(&start_ordered, &per_base),
            nearer,
            closing::protected(&per_base),
            pricer.unknown_takes(whole_slice, &per_base),
        )
    });
    log::info!(
        target: crate::observe::TICKS_AXIS_TARGET,
        "[x] ticks search: base_n={:?} base_profit={:?} vs best_n={:?} best_profit={:?}, over {} training deal(s), {} purged, {} left out; base refused by (inverts, deals nearer than their own corridor, guarded, unknown takes) {:?}; points refused by the corridor {}, by an unknown take {}, by an unjudged deal {}, by a deal left open {}, by the risk limits {}; points scored on entry fills read before {} of {}; stopped {}/{} ({})",
        base_score.as_ref().map(|t| t.n),
        base_score.as_ref().map(rounded_profit),
        score.as_ref().map(|t| t.n),
        score.as_ref().map(rounded_profit),
        train.len(),
        purged,
        left_open.len(),
        base_why,
        cornered_n,
        unknown_take_n,
        unjudged_refused_n,
        unclosed_n,
        risky_n,
        stats.fills_reused,
        stats.evaluations,
        stats.restarts,
        stats.requested,
        stats.stopped
    );
    // A point as scored — every field it switched on at a value — less what is in effect on no
    // strategy, and the fields of it that moved: a field every deal's base already spells so is
    // not a change, and a value one strategy holds and another does not is a change for the
    // other.
    let spelled = |point: &Point| -> (Point, Vec<(String, String)>) {
        let point = deps.prune(
            &deps.complete(point, &bases.owns, params.held, params.defaults),
            &bases.owns,
            params.held,
            params.defaults,
        );
        let mut values: Vec<(String, String)> = point
            .iter()
            .filter(|(key, value)| bases.moves(params.held, key, value))
            .map(|(key, value)| ((*key).to_string(), value.clone()))
            .collect();
        values.sort();
        (point, values)
    };
    // The answer, the passengers already dropped.
    let (point, values) = spelled(&point);
    // The best point that leaves deals open, when it earns more on the deals it closed than the
    // answer does on all of them — or when there is no answer at all: handed back beside the
    // answer, or beside why there is none, never as it (`candidate`).
    *candidate_out = tracker
        .candidate()
        .filter(|met| better_score(&Some(met.score.clone()), &score, min_n))
        .map(|met| Candidate {
            values: spelled(&met.point).1,
            train: met.score,
            open: met.open,
            deals: train.len(),
        });
    if let Some(c) = candidate_out.as_ref() {
        log::info!(
            target: crate::observe::TICKS_AXIS_TARGET,
            "[x] ticks search: candidate_closed_n={} candidate_profit={}, {} left open, vs answer_n={:?} answer_profit={:?}, parameters={:?}",
            c.train.n,
            rounded_profit(&c.train),
            c.open,
            score.as_ref().map(|t| t.n),
            score.as_ref().map(rounded_profit),
            c.values
        );
    }
    // `better_score` ranks a refused point below every other, and `better` one under the floor
    // below any above it: a best refused or under the floor means no point held either.
    let Some(train_tally) = score else {
        // The rule that refused the most points is the one to name; a tie goes to the earlier
        // rule a point meets — the corridor, then the take, then closing, then the risk limits.
        let (unclosed, cornered, unknown, risky) =
            (unclosed_n, cornered_n, unknown_take_n, risky_n);
        let top = cornered.max(unknown).max(unclosed).max(risky);
        return Err(if cornered == top {
            SearchMiss::Corridor
        } else if unknown == top {
            SearchMiss::UnknownTake
        } else if unclosed == top {
            SearchMiss::Unclosed
        } else {
            SearchMiss::Risk
        });
    };
    if train_tally.n < min_n {
        return Err(SearchMiss::Floor);
    }
    let (holdout, holdout_open, holdout_open_profit) = if train_n < deals.len() {
        let per_base = bases.params(params.held, params.defaults, &point, params.kind, model);
        let held_back = pricer.score(
            Slice {
                deals: &deals[train_n..],
                of_deal: &bases.of_deal[train_n..],
            },
            &Spot {
                point: &point,
                held: params.held,
                bases: &bases,
                per_base: &per_base,
            },
        );
        (Some(held_back.tally), held_back.open, held_back.open_profit)
    } else {
        (None, 0, 0.0)
    };
    let base_holdout = holdout
        .as_ref()
        .and_then(|_| as_is(&deals[train_n..], &bases.of_deal[train_n..]));
    let fact_holdout = holdout
        .is_some()
        .then(|| fact_or(&deals[train_n..], &base_holdout));
    // Against the strategies' own replay where the model has one, the fact otherwise — the
    // choice `SearchResult::holdout_reference` makes for the verdict.
    let holdout_loses = match (&holdout, base_holdout.as_ref().or(fact_holdout.as_ref())) {
        (Some(ours), Some(reference)) => holdout_open > 0 || ours.profit < reference.profit,
        _ => false,
    };
    let mut searched: Vec<String> = fields.iter().map(|f| f.key.to_string()).collect();
    searched.sort();
    Ok(SearchResult {
        values,
        searched,
        train: train_tally,
        holdout,
        holdout_open,
        holdout_open_profit,
        fact_train,
        base_train,
        purged,
        fact_holdout,
        base_holdout,
        holdout_loses,
        seed,
        stats,
    })
}

mod candidate;
use self::candidate::Steer;
mod closing;
pub use self::closing::unguarded_strategies;
pub(in crate::ticks) use self::closing::{Replayed, split_open};
mod coupled;
mod deps;
pub use self::deps::compatible_slots;
mod fills;
mod nested;
mod pinned;
mod replays;
pub use self::replays::SearchProfile;
mod risk;
mod screen;
pub use self::risk::{DEFAULT_WORSE_PCT, RiskLimits};
mod size;
pub(in crate::ticks) use self::deps::{Dependents, dependents_over, of_scope, strategy_values};
pub(in crate::ticks) use self::descent::{Bases, Point, unlocked};
pub(in crate::ticks) use self::size::size_over;
pub use self::size::{SearchSize, full_replays, point_cost, search_size};

#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub mod test_grids;
#[cfg(test)]
mod tests;
