//! What prices the points of a search, and how a walk says which ones it asks for next.
//!
//! The descent, the split, the refusals and the answer are one search whoever prices a point: the
//! tape model of this crate ([`ModelPricer`]), or an outside engine that prices many points over
//! one tape far cheaper than one by one (`batch_search`). A walk stays written point by point;
//! before each step it names the points the step will ask for ([`Evaluate::ahead`]), which the
//! model ignores and an engine prices together.

use super::*;

/// How a walk reads the score of a point. Any closure over a point is one.
pub(super) trait Evaluate {
    /// The score of `point`, `None` where the point is refused.
    fn score(&self, point: &Point) -> Option<Tally>;

    /// Name the points the walk is about to ask for. The first group is the step at hand; the
    /// ones after it follow as long as the walk does not move. Lazy: a scorer that prices one
    /// point at a time builds none of them.
    fn ahead(&self, _groups: &mut dyn Iterator<Item = Vec<Point>>) {}
}

impl<F: Fn(&Point) -> Option<Tally>> Evaluate for F {
    fn score(&self, point: &Point) -> Option<Tally> {
        self(point)
    }
}

/// A scorer closure with a use for [`Evaluate::ahead`].
pub(super) struct Hinted<S, A> {
    pub(super) score: S,
    pub(super) ahead: A,
}

impl<S, A> Evaluate for Hinted<S, A>
where
    S: Fn(&Point) -> Option<Tally>,
    A: Fn(&mut dyn Iterator<Item = Vec<Point>>),
{
    fn score(&self, point: &Point) -> Option<Tally> {
        (self.score)(point)
    }

    fn ahead(&self, groups: &mut dyn Iterator<Item = Vec<Point>>) {
        (self.ahead)(groups);
    }
}

/// Deals of a search with each one's index into its bases.
pub(in crate::ticks) struct Slice<'a, D = PreparedDeal> {
    pub(in crate::ticks) deals: &'a [D],
    pub(in crate::ticks) of_deal: &'a [usize],
}

impl<D> Clone for Slice<'_, D> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<D> Copy for Slice<'_, D> {}

/// One point as it is priced.
#[derive(Clone, Copy)]
pub(in crate::ticks) struct Spot<'a> {
    /// The point, completed (`deps`).
    pub(in crate::ticks) point: &'a Point,
    /// The edits laid under it: the search's held ones, or none for the strategies as they stand.
    pub(in crate::ticks) held: &'a HashMap<String, String>,
    pub(in crate::ticks) bases: &'a Bases<'a>,
    /// The model's parameters of the point on every base.
    pub(in crate::ticks) per_base: &'a [(EntryParams, ExitParams)],
}

/// What prices the points of one search.
pub(in crate::ticks) trait Pricer<D: SampleItem = PreparedDeal>: Sync {
    /// The fields the search may vary or complete, the locked ones among them.
    fn offered(&self, params: &SearchParams<'_>) -> Vec<&'static TickParam>;

    /// The sample less the deals the strategies as they stand cannot answer for ([`Cut`]).
    fn cut<'d>(&self, deals: &'d [D], params: &SearchParams<'_>) -> Cut<'d, D>;

    /// A point's folded replay of the training slice, or `None` when a stop interrupted it.
    fn replay(&self, train: Slice<'_, D>, spot: &Spot<'_>) -> Option<Replayed>;

    /// A point's score over any slice, outside the walks.
    fn score(&self, slice: Slice<'_, D>, spot: &Spot<'_>) -> VariantScore;

    /// Whether two points come to the same variant.
    fn same(&self, a: &Spot<'_>, b: &Spot<'_>) -> bool;

    /// Whether two points come to the same entry.
    fn same_entry(&self, a: &Spot<'_>, b: &Spot<'_>) -> bool;

    /// Take the points a walk is about to ask for, completed, as [`Evaluate::ahead`] names them.
    fn ahead(
        &self,
        _train: Slice<'_, D>,
        _held: &HashMap<String, String>,
        _bases: &Bases<'_>,
        _groups: &mut dyn Iterator<Item = Vec<Point>>,
    ) {
    }

    /// Whether the restarts run side by side in the search's pool; one after another otherwise.
    fn side_by_side(&self) -> bool {
        true
    }

    /// Whether a search of both groups runs the exit's descent under every entry point (`nested`).
    fn nests(&self) -> bool {
        true
    }

    /// The fewest deals worth starting on once the sample is cut.
    fn least_deals(&self) -> usize {
        0
    }

    /// Whether some strategy spends the Delta Modifiers' sum on a level the model does not have.
    fn spends_elsewhere(&self, _bases: &Bases<'_>, _held: &HashMap<String, String>) -> bool {
        false
    }

    /// Deals whose take the point leaves unknown before any replay ([`unknown_takes`]).
    fn unknown_takes(
        &self,
        _slice: Slice<'_, D>,
        _per_base: &[(EntryParams, ExitParams)],
    ) -> usize {
        0
    }

    /// The walks are over: what is priced from here on finishes the answer over these two
    /// slices, which a kept Stop does not interrupt ([`SearchHandle::aborts_trim`]).
    fn finishing(&self, _train: &[D], _holdout: &[D]) {}

    /// Points scored on entry fills read before ([`SearchStats::fills_reused`]).
    fn fills_reused(&self) -> usize {
        0
    }
}

/// The tape model of this crate: a replay per point, its entry fills and folds kept.
#[derive(Default)]
pub(super) struct ModelPricer {
    /// The fills of the entries scored lately: most points share their entry with the point
    /// before (`fills`).
    fills: fills::FillCache,
    replays: replays::ReplayCache,
    /// The training rows are fixed for the whole run, as for the entry fills.
    series: std::sync::OnceLock<Vec<SeriesMemo>>,
}

impl Pricer for ModelPricer {
    fn offered(&self, params: &SearchParams<'_>) -> Vec<&'static TickParam> {
        deps::offered(params)
    }

    fn cut<'d>(&self, deals: &'d [PreparedDeal], params: &SearchParams<'_>) -> Cut<'d> {
        cut(deals, params)
    }

    /// Keeps the fills cache's access and statistics on every request; only the folded replay is
    /// memoized.
    fn replay(&self, train: Slice<'_>, spot: &Spot<'_>) -> Option<Replayed> {
        let (deals, of_deal, per_base) = (train.deals, train.of_deal, spot.per_base);
        let fills = replays::PROFILE.timed_fills(|| self.fills.fills(deals, of_deal, per_base));
        Some(self.replays.replay(per_base, || {
            let series: &[SeriesMemo] =
                if per_base.iter().any(|(_, exit)| exit.custom_ema.is_some()) {
                    self.series
                        .get_or_init(|| (0..deals.len()).map(|_| SeriesMemo::default()).collect())
                } else {
                    &[]
                };
            closing::fold_replays(results(deals, of_deal, per_base, Some((&fills, series))))
        }))
    }

    fn score(&self, slice: Slice<'_>, spot: &Spot<'_>) -> VariantScore {
        score(slice.deals, slice.of_deal, spot.per_base)
    }

    fn same(&self, a: &Spot<'_>, b: &Spot<'_>) -> bool {
        a.per_base == b.per_base
    }

    fn same_entry(&self, a: &Spot<'_>, b: &Spot<'_>) -> bool {
        a.per_base
            .iter()
            .zip(b.per_base)
            .all(|((a, _), (b, _))| a == b)
    }

    fn unknown_takes(&self, slice: Slice<'_>, per_base: &[(EntryParams, ExitParams)]) -> usize {
        unknown_takes(slice.deals, slice.of_deal, per_base)
    }

    fn fills_reused(&self) -> usize {
        self.fills.reused()
    }
}
