//! The engine as what prices the search's points: the batches and the memo.
//!
//! A walk names the points of its next steps ([`Pricer::ahead`]): the step at hand first, then
//! those it asks for as long as it does not move. Those not priced yet go to the engine together,
//! the later steps filling the batch up to [`GROUP`]; when the step at hand is priced already,
//! nothing is sent. A point that was not named is a batch of one.
//!
//! The memo's key is what the engine is told: the point less the fields in effect on no strategy
//! and less the values every strategy holds already. Two spellings of one variant are one entry,
//! and a field behind a switch that is off costs one lookup per value, not one run.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rayon::prelude::*;

use super::checks::Gain;
use super::{
    BatchSearch, BatchWork, Changes, GROUP, Held, MIN_SEARCH_DEALS, ReplayedDeal, Results,
    SampleItem, SearchParams, TickParam,
};
use crate::threshold_search::SearchHandle;
use crate::threshold_search::search::install;
use crate::ticks::EntryParams;
use crate::ticks::exit::ExitParams;
use crate::ticks::params::range::Grids;
use crate::ticks::params::{formula_slot, parse_num};
use crate::ticks::search::{
    Bases, Cut, Dependents, Point, Pricer, Replayed, Slice, Spot, VariantScore, cut_with,
    dependents_over, fold, of_scope, split_open,
};
use crate::ticks::unmodelled::same_value;

/// The fields that spend the Delta Modifiers' sum on a level the model does not have.
const OTHER_SPENDERS: [&str; 2] = ["BuyModifier", "DetectModifier"];

/// One variant: whether it lies over the held edits, and what it moves, by field name.
pub(super) type Key = (bool, Vec<(&'static str, String)>);

/// A variant's fold over the training slice, and its gain there on the strategies as they stand.
#[derive(Clone, Debug)]
pub(super) struct Priced {
    pub(super) score: VariantScore,
    pub(super) gain: Gain,
}

/// What one run has priced.
struct Memo<D: SampleItem> {
    /// The held edits some strategy does not already hold — a formula threshold, under the held
    /// formula.
    held: Held,
    /// Every variant priced over the training slice, folded: a long run scores tens of thousands.
    train: HashMap<Key, Priced>,
    /// Per-deal results of the few variants scored outside the walks: the strategies as they
    /// stand, the held edits over them, the answer and its neighbours on the holdout.
    by_deal: HashMap<Key, HashMap<D::Key, Results>>,
    work: BatchWork,
    /// Each strategy of the whole sample, once: what a variant is told apart by, whichever deals
    /// it is priced on.
    owns: Vec<Arc<Held>>,
    /// The slices the answer is finished over ([`Pricer::finishing`]).
    slices: (Vec<D>, Vec<D>),
}

impl<D: SampleItem> Default for Memo<D> {
    fn default() -> Self {
        Self {
            held: Held::new(),
            train: HashMap::new(),
            by_deal: HashMap::new(),
            work: BatchWork::default(),
            owns: Vec::new(),
            slices: (Vec::new(), Vec::new()),
        }
    }
}

/// The engine behind one run of the search.
pub(super) struct BatchPricer<'a, D: SampleItem> {
    pub(super) search: &'a BatchSearch<'a, D>,
    pub(super) params: &'a SearchParams<'a>,
    handle: &'a SearchHandle,
    /// The field rules, for what is in effect; it completes nothing.
    rules: Dependents,
    memo: Mutex<Memo<D>>,
    /// Whether the walks are over, and a kept Stop no longer interrupts.
    finishing: AtomicBool,
}

impl<'a, D: SampleItem> BatchPricer<'a, D> {
    pub(super) fn new(
        search: &'a BatchSearch<'a, D>,
        params: &'a SearchParams<'a>,
        handle: &'a SearchHandle,
    ) -> Self {
        Self {
            search,
            params,
            handle,
            rules: Dependents::new(&Grids::default(), &[], &HashMap::new())
                .over_schema(params.defaults),
            memo: Mutex::default(),
            finishing: AtomicBool::new(false),
        }
    }

    /// What the run asked of the engine so far.
    pub(super) fn work(&self) -> BatchWork {
        self.memo().work
    }

    fn memo(&self) -> MutexGuard<'_, Memo<D>> {
        self.memo.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether what is being priced is no longer wanted.
    fn stopped(&self) -> bool {
        if self.finishing.load(Ordering::Relaxed) {
            self.handle.aborts_trim()
        } else {
            self.handle.is_cancelled()
        }
    }

    /// The variant a completed point comes to over `held`.
    pub(super) fn key(&self, bases: &Bases<'_>, point: &Point, held: &Held) -> Key {
        let mut moved: Vec<(&'static str, String)> = self
            .rules
            .prune(point, &bases.owns, held, self.params.defaults)
            .into_iter()
            .filter(|(key, value)| {
                bases.moves(held, key, value) && !self.at_default(bases, key, value)
            })
            .collect();
        moved.sort();
        (!held.is_empty() && !self.memo().held.is_empty(), moved)
    }

    /// Whether every strategy holds `value` of `key`, one that leaves the field out by the
    /// schema's default.
    fn at_default(&self, bases: &Bases<'_>, key: &str, value: &str) -> bool {
        let default = self.params.defaults.get(&key.to_ascii_lowercase());
        bases.owns.iter().all(
            |own| match own.get(key).filter(|held| !held.trim().is_empty()) {
                Some(held) => same_value(held, value),
                None => default.is_some_and(|default| same_value(&default.to_string(), value)),
            },
        )
    }

    /// Ask the engine for `keys` over `deals`: per key, each deal's result in the deals' order.
    /// `None` when the run was stopped.
    fn ask(&self, deals: &[D], keys: &[Key]) -> Option<Vec<Vec<Results>>> {
        if self.stopped() {
            return None;
        }
        let variants: Vec<Changes> = {
            let mut memo = self.memo();
            memo.work.batches += 1;
            keys.iter()
                .map(|(over_held, moved)| {
                    let mut changes: Changes = moved
                        .iter()
                        .map(|(key, value)| ((*key).to_string(), value.clone()))
                        .collect();
                    if *over_held {
                        changes.extend(memo.held.iter().map(|(k, v)| (k.clone(), v.clone())));
                        changes.sort();
                    }
                    changes
                })
                .collect()
        };
        let priced = match self
            .search
            .scorer
            .price(deals, &variants, &|| self.stopped())
        {
            Some(priced) => {
                let mut memo = self.memo();
                memo.work.runs += deals.len() * keys.len().div_ceil(GROUP);
                memo.work.evaluations += deals.len() * keys.len();
                priced
            }
            None if self.stopped() => return None,
            // Given up with nobody asking: an engine that failed, not a stop.
            None => Vec::new(),
        };
        let at = |deal: usize, variant: usize| {
            priced
                .get(deal)
                .and_then(|variants| variants.get(variant))
                .cloned()
                .unwrap_or_else(|| vec![ReplayedDeal::failed()])
        };
        Some(
            (0..keys.len())
                .map(|variant| (0..deals.len()).map(|deal| at(deal, variant)).collect())
                .collect(),
        )
    }

    /// Per key, each deal's result, asking the engine only for the keys not at hand by deal.
    pub(super) fn by_deal(&self, deals: &[D], keys: &[Key]) -> Option<Vec<Vec<Results>>> {
        let at_hand = |key: &Key| -> Option<Vec<Results>> {
            let memo = self.memo();
            let known = memo.by_deal.get(key)?;
            deals
                .iter()
                .map(|deal| known.get(&deal.key()).cloned())
                .collect()
        };
        let mut missing: Vec<Key> = Vec::new();
        for key in keys {
            if !missing.contains(key) && at_hand(key).is_none() {
                missing.push(key.clone());
            }
        }
        if !missing.is_empty() {
            let results = self.ask(deals, &missing)?;
            let mut memo = self.memo();
            for (key, results) in missing.into_iter().zip(results) {
                let known = memo.by_deal.entry(key).or_default();
                known.extend(deals.iter().map(SampleItem::key).zip(results));
            }
        }
        keys.iter().map(at_hand).collect()
    }

    /// The gain of `results` over the strategies as they stand on `deals`.
    pub(super) fn gain(&self, deals: &[D], results: &[Results]) -> Gain {
        let made = |results: &Results| results.iter().map(ReplayedDeal::made).sum::<f64>();
        let memo = self.memo();
        let as_is = memo.by_deal.get(&(false, Vec::new()));
        Gain::of(deals.iter().zip(results).map(|(deal, results)| {
            let base = as_is.and_then(|known| known.get(&deal.key()));
            (results, made(results) - base.map_or(0.0, made))
        }))
    }

    /// The training fold of each of `keys`, asking the engine for those not priced before.
    pub(super) fn on_train(&self, train: &[D], keys: &[Key]) -> Option<Vec<Priced>> {
        let mut missing: Vec<Key> = Vec::new();
        {
            let memo = self.memo();
            let mut seen = HashSet::new();
            for key in keys {
                if !memo.train.contains_key(key) && seen.insert(key) {
                    missing.push(key.clone());
                }
            }
        }
        // The base was priced over the whole sample when it was cut.
        let (base, missing): (Vec<Key>, Vec<Key>) = missing
            .into_iter()
            .partition(|key| self.memo().by_deal.contains_key(key));
        for (keys, results) in [
            (&base, self.by_deal(train, &base)?),
            (
                &missing,
                if missing.is_empty() {
                    Vec::new()
                } else {
                    self.ask(train, &missing)?
                },
            ),
        ] {
            for (key, results) in keys.iter().zip(results) {
                let gain = self.gain(train, &results);
                let score = fold(results.into_iter().flatten().collect());
                let mut memo = self.memo();
                memo.work.variants += 1;
                memo.train.insert(key.clone(), Priced { score, gain });
            }
        }
        let memo = self.memo();
        keys.iter()
            .map(|key| memo.train.get(key).cloned())
            .collect()
    }

    /// The slices the answer is finished over: training, holdout.
    pub(super) fn slices(&self) -> (Vec<D>, Vec<D>) {
        self.memo().slices.clone()
    }

    /// The strategies of the whole sample.
    pub(super) fn owns(&self) -> Vec<Arc<Held>> {
        self.memo().owns.clone()
    }

    /// The held edits as the search left them.
    pub(super) fn held(&self) -> Held {
        self.memo().held.clone()
    }
}

impl<D: SampleItem> Pricer<D> for BatchPricer<'_, D> {
    fn offered(&self, params: &SearchParams<'_>) -> Vec<&'static TickParam> {
        of_scope(self.search.fields.iter().copied(), params).collect()
    }

    /// The deals the engine has no answer for at the base are left out here: one of them would
    /// refuse every point. An interrupted cut keeps no deal, and the search answers nothing.
    fn cut<'d>(&self, deals: &'d [D], params: &SearchParams<'_>) -> Cut<'d, D> {
        cut_with(
            deals,
            params,
            |owns| {
                let (start, deps) = dependents_over(self.offered(params), params, owns);
                (start, deps.over_schema(params.defaults))
            },
            |bases, deps| {
                let none = Held::new();
                let formula: Held = params
                    .held
                    .iter()
                    .filter(|(key, _)| formula_slot(key).is_none())
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect();
                self.memo().held = params
                    .held
                    .iter()
                    // A formula threshold lies over the held formula, where there is one.
                    .filter(|(key, value)| {
                        let under = if formula_slot(key).is_some() {
                            &formula
                        } else {
                            &none
                        };
                        bases.moves(under, key, value)
                    })
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect();
                self.memo().owns = (0..bases.owns.len())
                    .filter_map(|base| bases.of_deal.iter().position(|of| *of == base))
                    .map(|deal| Arc::clone(deals[deal].own()))
                    .collect();
                let key = |held: &Held| {
                    let point = deps.complete(&Point::new(), &bases.owns, held, params.defaults);
                    self.key(bases, &point, held)
                };
                let keys = [key(&none), key(params.held)];
                let Some(results) = self.by_deal(deals, &keys) else {
                    return (Vec::new(), Vec::new(), Vec::new(), 0);
                };
                let any = |by_deal: &[Results], i: usize, of: fn(&ReplayedDeal) -> bool| {
                    by_deal[i].iter().any(of)
                };
                let failed: HashSet<D::Key> = deals
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| {
                        (results.iter()).any(|by_deal| any(by_deal, *i, ReplayedDeal::is_failed))
                    })
                    .map(|(_, deal)| deal.key())
                    .collect();
                self.memo().work.failed_deals = failed.len();
                let (as_is, at_base) = (&results[0], &results[1]);
                let (kept, of_kept, left_open, by_held) = split_open(
                    deals,
                    bases,
                    |i| any(at_base, i, ReplayedDeal::is_open),
                    |i| any(as_is, i, ReplayedDeal::is_closed),
                );
                let (kept, of_kept) = kept
                    .into_iter()
                    .zip(of_kept)
                    .filter(|(deal, _)| !failed.contains(&deal.key()))
                    .unzip();
                (kept, of_kept, left_open, by_held)
            },
        )
    }

    fn replay(&self, train: Slice<'_, D>, spot: &Spot<'_>) -> Option<Replayed> {
        let key = self.key(spot.bases, spot.point, spot.held);
        let priced = self.on_train(train.deals, &[key])?.pop()?;
        Some(Replayed {
            unjudged: priced.score.unjudged,
            closed: priced.score.tally,
            open: priced.score.open,
        })
    }

    /// A deal without an answer is one with no result on record, as an open one is, and is counted
    /// there with no estimate: the search reads no failure count off a slice it only scores.
    fn score(&self, slice: Slice<'_, D>, spot: &Spot<'_>) -> VariantScore {
        let key = self.key(spot.bases, spot.point, spot.held);
        let mut score = self
            .by_deal(slice.deals, &[key])
            .and_then(|mut results| results.pop())
            .map(|results| fold(results.into_iter().flatten().collect()))
            .unwrap_or_default();
        if score.unjudged > 0 {
            score.open += std::mem::take(&mut score.unjudged);
            score.open_profit = f64::NAN;
        }
        score
    }

    fn same(&self, a: &Spot<'_>, b: &Spot<'_>) -> bool {
        self.key(a.bases, a.point, a.held) == self.key(b.bases, b.point, b.held)
    }

    /// The points compared move entry fields alone, so the same entry is the same variant.
    fn same_entry(&self, a: &Spot<'_>, b: &Spot<'_>) -> bool {
        self.same(a, b)
    }

    fn ahead(
        &self,
        train: Slice<'_, D>,
        held: &Held,
        bases: &Bases<'_>,
        groups: &mut dyn Iterator<Item = Vec<Point>>,
    ) {
        let mut batch: Vec<Key> = Vec::new();
        let mut taken: HashSet<Key> = HashSet::new();
        for points in groups {
            let mut group: Vec<Key> = install(|| {
                points
                    .par_iter()
                    .map(|point| self.key(bases, point, held))
                    .collect()
            });
            {
                let memo = self.memo();
                group.retain(|key| {
                    !memo.train.contains_key(key)
                        && !memo.by_deal.contains_key(key)
                        && !taken.contains(key)
                });
            }
            if batch.is_empty() {
                // The step at hand is priced: nothing to send.
                if group.is_empty() {
                    return;
                }
            } else if batch.len() + group.len() > GROUP {
                break;
            }
            for key in group {
                if taken.insert(key.clone()) {
                    batch.push(key);
                }
            }
            if batch.len() >= GROUP {
                break;
            }
        }
        if !batch.is_empty() {
            // A stopped batch prices nothing; the walk notices the stop itself.
            let _ = self.on_train(train.deals, &batch);
        }
    }

    fn side_by_side(&self) -> bool {
        false
    }

    fn nests(&self) -> bool {
        self.search.nest
    }

    fn least_deals(&self) -> usize {
        MIN_SEARCH_DEALS
    }

    fn spends_elsewhere(&self, bases: &Bases<'_>, held: &Held) -> bool {
        let spends = |values: &Held, key: &str| {
            values
                .get(key)
                .and_then(|value| parse_num(value))
                .is_some_and(|value| value != 0.0)
        };
        OTHER_SPENDERS.iter().any(|key| {
            spends(held, key)
                || bases.owns.iter().any(|own| spends(own, key))
                || self
                    .offered(self.params)
                    .iter()
                    .any(|field| field.key == *key && !self.params.locked.contains(*key))
        })
    }

    fn unknown_takes(
        &self,
        _slice: Slice<'_, D>,
        _per_base: &[(EntryParams, ExitParams)],
    ) -> usize {
        // The engine places every take itself.
        0
    }

    fn finishing(&self, train: &[D], holdout: &[D]) {
        self.memo().slices = (train.to_vec(), holdout.to_vec());
        self.finishing.store(true, Ordering::Relaxed);
    }
}
