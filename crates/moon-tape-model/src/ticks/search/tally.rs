//! tally items for tick searches.

use super::*;

/// The fact of `deals`, in order: each deal's reported result — the same per-deal value
/// [`crate::ticks::fact_stats`] folds into the "Fact" column, so the two cannot drift. Every deal
/// counts, as there.
pub fn fact_tally(deals: &[PreparedDeal]) -> Tally {
    crate::ticks::stats::fact_tally_of(deals.iter().map(|d| &d.deal)).0
}

/// The deals a variant and the fact are compared over: `deals` less those the strategies as
/// they stand leave open inside the tape ([`closing::closable_at_base`]) and, under
/// [`SearchParams::keep_corridor`], those they already place nearer the price than the trade's
/// own corridor ([`nearer_at_base`]) — the cut the search makes before it fits, so the search's
/// fact and the "Fact" column over the variant columns are one set while both are handed the
/// same switch. A kept deal a variant leaves open stays out of its tally; its tape-end
/// estimate is counted beside it ([`VariantScore::open_profit`]).
///
/// Args:
///     deals: The covered deals, chronological.
///     params: What the base is completed with — `held`, `defaults`, `kind`, `model`, and the
///         grids and groups the dependents are read from.
///
/// Returns:
///     The kept deals, in order, how many the base leaves open, and how many the base comes
///     nearer than (zero with the corridor switch off).
pub fn comparable(
    deals: &[PreparedDeal],
    params: &SearchParams<'_>,
) -> (Vec<PreparedDeal>, usize, usize) {
    let cut = install_column(|| cut(deals, params));
    (cut.kept, cut.left_open.len(), cut.nearer.len())
}

/// The sample's bases, their completion, and the sample less the deals the strategies as they
/// stand leave open inside the tape or, under the corridor switch, come nearer than — the one cut
/// both the search and the variant columns ([`comparable`]) make.
pub(in crate::ticks) struct Cut<'a, D = PreparedDeal> {
    /// The strategies of the whole sample, the dropped deals' among them.
    pub(in crate::ticks) whole: Bases<'a>,
    /// Where each number field starts on its grid ([`deps::dependents_of`]).
    pub(in crate::ticks) start: HashMap<&'static str, usize>,
    /// What completes a point over `whole`.
    pub(in crate::ticks) deps: deps::Dependents,
    /// The kept deals, in order.
    pub(in crate::ticks) kept: Vec<D>,
    /// Each kept deal's index into `whole.owns`.
    pub(in crate::ticks) of_kept: Vec<usize>,
    /// The dropped deals' ids.
    pub(in crate::ticks) left_open: Vec<i64>,
    /// Deals excluded under held edits that close with the current strategy settings.
    pub(in crate::ticks) left_open_by_held: usize,
    /// The ids of the kept-closable deals whose strategy as stored places the entry nearer the
    /// price than the trade's own corridor did — taken out under
    /// [`SearchParams::keep_corridor`] ([`nearer_at_base`]).
    pub(in crate::ticks) nearer: Vec<i64>,
}

/// Make the [`Cut`] of `deals` under `params` (`closing::closable_at_base`).
pub(super) fn cut<'a>(deals: &'a [PreparedDeal], params: &SearchParams<'_>) -> Cut<'a> {
    cut_with(
        deals,
        params,
        |owns| deps::dependents_of(params, owns),
        |whole, deps| closing::closable_at_base(deals, whole, params, deps),
    )
}

/// The [`Cut`] by what completes a point and by which deals the base closes.
pub(in crate::ticks) fn cut_with<'a, D: SampleItem>(
    deals: &'a [D],
    params: &SearchParams<'_>,
    dependents: impl FnOnce(
        &[&HashMap<String, String>],
    ) -> (HashMap<&'static str, usize>, deps::Dependents),
    closable: impl FnOnce(&Bases<'a>, &deps::Dependents) -> closing::Closable<D>,
) -> Cut<'a, D> {
    let whole = Bases::of(deals);
    let (start, deps) = dependents(&whole.owns);
    let (kept, of_kept, left_open, left_open_by_held) = closable(&whole, &deps);
    let (kept, of_kept, nearer) = if params.keep_corridor {
        nearer_at_base(kept, of_kept, &whole, params, &deps)
    } else {
        (kept, of_kept, Vec::new())
    };
    Cut {
        whole,
        start,
        deps,
        kept,
        of_kept,
        left_open,
        left_open_by_held,
        nearer,
    }
}

/// Split off the deals whose strategy as stored (held edits left out) already brings the entry
/// nearer the price than the trade's own corridor ([`keeps_corridor`]).
///
/// The sample holds only orders that filled: an order nearer the price would also have caught
/// spikes the sample has no trade of (docs-internal/ENTRY_EXIT_TUNER.md §1), so such a deal's
/// replayed entry is one the sample cannot vouch for. Left in, it skewed every point of an exit
/// search alike, and it refused every point of a search that cannot widen the corridor back —
/// the base itself failed the corridor rule (LinKvo, 2026-12-07: drop them from the sample).
///
/// Returns:
///     The kept deals, each one's index into `whole.owns`, and the ids of the deals taken out.
pub(super) fn nearer_at_base<D: SampleItem>(
    kept: Vec<D>,
    of_kept: Vec<usize>,
    whole: &Bases<'_>,
    params: &SearchParams<'_>,
    deps: &deps::Dependents,
) -> (Vec<D>, Vec<usize>, Vec<i64>) {
    // The strategies as stored, without the held edits: the sample is what they traded, and an
    // edit of the user's that comes nearer is a point the corridor rule refuses in the search,
    // not a reason to drop the deals it would be judged on.
    let stored = HashMap::new();
    let point = deps.complete(&Point::new(), &whole.owns, &stored, params.defaults);
    let base = whole.params(
        &stored,
        params.defaults,
        &point,
        params.kind,
        params.model.sanitized(),
    );
    let mut nearer = Vec::new();
    let (mut kept_out, mut of_out) = (
        Vec::with_capacity(kept.len()),
        Vec::with_capacity(kept.len()),
    );
    for (deal, base_of) in kept.into_iter().zip(of_kept) {
        let breaks = (deal.own_corridor())
            .is_some_and(|(own, deltas)| !keeps_corridor(&base[base_of].0, &own, &deltas));
        if breaks {
            nearer.push(deal.id());
        } else {
            kept_out.push(deal);
            of_out.push(base_of);
        }
    }
    if !nearer.is_empty() {
        log::info!(
            target: crate::observe::TICKS_AXIS_TARGET,
            "[x] ticks search: {} deal(s) whose strategy as it stands places the entry nearer the price than the trade's own corridor are out of the sample: {:?}",
            nearer.len(),
            nearer
        );
    }
    (kept_out, of_out, nearer)
}

/// The trade floor a search holds when the caller sets none: half the deals it fits on.
pub fn default_min_n(train_n: usize) -> i64 {
    (train_n as i64 / 2).max(1)
}

/// The fewest held-back deals that make an out-of-sample check: a holdout under this is no
/// check at all, and the answer reads as fitted and judged on the same deals.
pub const MIN_HOLDOUT: i64 = 5;

/// The fewest deals a search of the Entry/Exit axis is fitted on: under it a point is fitted
/// on noise. 20 keeps, at the 70 % training share, at least 6 held-back deals — above
/// [`MIN_HOLDOUT`], so every answer the search gives can be checked out of sample.
pub const MIN_SEARCH_DEALS: usize = 20;

/// Whether a scored set of `n` deals is large enough to search ([`MIN_SEARCH_DEALS`]) — the
/// one rule both the search buttons and a hand-typed variant's column read.
///
/// Returns:
///     `Err(SearchMiss::TooFew)` under the floor.
pub fn sample_floor(n: usize) -> Result<(), SearchMiss> {
    if n < MIN_SEARCH_DEALS {
        Err(SearchMiss::TooFew { n })
    } else {
        Ok(())
    }
}

/// The score of one explicit set of values over `deals` — a variant column: its tally, the
/// spend of the deals it traded, and the deals it left open or never traded.
///
/// Args:
///     deals: The covered deals, chronological; each is run over its own strategy's values
///         ([`PreparedDeal::own`]).
///     defaults: Schema defaults.
///     kind: The strategy kind.
///     values: The variant's changes over each deal's base, in strategy spelling.
///     model: The model's own settings, the entry method among them.
pub fn variant_tally(
    deals: &[PreparedDeal],
    defaults: &HashMap<String, f64>,
    kind: &str,
    values: &[(String, String)],
    model: ModelSettings,
) -> VariantScore {
    install_column(|| variant_tally_here(deals, defaults, kind, values, model))
}

/// [`variant_tally`] in whatever pool the caller runs in — for [`super::point_cost`], which
/// measures a replay the way a search runs it, on the search's own pool: through the columns'
/// pool every replay of its batch would queue on two threads, and the time it reports would be
/// that queue's.
pub(super) fn variant_tally_here(
    deals: &[PreparedDeal],
    defaults: &HashMap<String, f64>,
    kind: &str,
    values: &[(String, String)],
    model: ModelSettings,
) -> VariantScore {
    let bases = Bases::of(deals);
    let per_base = bases.params(
        &HashMap::new(),
        defaults,
        &point_of(values),
        kind,
        model.sanitized(),
    );
    score(deals, &bases.of_deal, &per_base)
}

/// One variant on one deal, as the tuner's trade pane draws it.
#[derive(Clone, Debug, PartialEq)]
pub struct VariantPicture {
    /// Where the entry filled and the exit closed.
    pub outcome: Outcome,
    /// The order's corridor as the model walked it, placement by placement — a MoonShot variant
    /// replayed by the corridor model only; empty for a shift and for a kind without an entry
    /// model, which walk no corridor of their own.
    pub corridor: Vec<CorridorStep>,
    /// The sell order's path as the exit model walked it from the fill — every level the line
    /// stood at, placement first; empty when the entry never filled or the take is unknown.
    pub sell_line: Vec<LinePoint>,
}

/// One variant replayed on ONE deal — what the tuner's trade pane draws beside the fact: where
/// the variant's entry filled and where its exit closed, by the same parameters and the same
/// replay [`variant_tally`] scores the column with, and the corridor its order walked.
///
/// Args:
///     deal: The deal with its tape limited to its own held trail, as in the columns.
///     defaults, kind, values, model: As for [`variant_tally`].
///
/// Returns:
///     The modelled outcome and corridor; an unknown take keeps only the entry fill.
pub fn variant_picture(
    deal: &PreparedDeal,
    defaults: &HashMap<String, f64>,
    kind: &str,
    values: &[(String, String)],
    model: ModelSettings,
) -> VariantPicture {
    let (entry, exit) = params_of(
        &deal.own,
        &HashMap::new(),
        defaults,
        &point_of(values),
        kind,
        model.sanitized(),
    );
    let line = deal.entry_line.as_deref();
    let unknown = scoring::take_unknown(&deal.deal, &exit);
    let outcome = if unknown {
        Outcome {
            fill: super::super::entry_fill(&deal.deal, &deal.ticks, &entry, line),
            exit: None,
            profit_pct: None,
        }
    } else {
        simulate(&deal.deal, &deal.ticks, &entry, &exit, line)
    };
    // A variant that keeps the trade's own entry fills where the report says (`simulate`), and
    // the fact's own line is already on the chart: a modelled path beside it would end somewhere
    // else than the fill it is drawn with.
    let own = |params: &crate::ticks::MshotParams| {
        matches!(
            deal.deal.own_entry.as_ref(),
            Some(EntryParams::MoonShot(own)) if own.same_strategy(params)
        )
    };
    let corridor = match &entry {
        EntryParams::MoonShot(params)
            if params.model.entry_method == EntryMethod::Model && !own(params) =>
        {
            MshotEntry::new(params)
                .corridor(&deal.deal, &deal.ticks, line)
                .1
        }
        _ => Vec::new(),
    };
    // The same walk `simulate` took its exit from — `ExitModel::exit` is this walk's `exit` —
    // run again for its levels: one deal, once per pane refresh.
    let sell_line = outcome
        .fill
        .filter(|_| !unknown)
        .map_or_else(Vec::new, |fill| {
            ExitModel::new(&exit)
                .walk(&deal.deal, &deal.ticks, fill)
                .points
        });
    VariantPicture {
        outcome,
        corridor,
        sell_line,
    }
}

/// Each deal's `(report_uid, (money, per cent))` under one variant, in the deals' order; `None`
/// where the variant makes no trade of the deal.
pub type DealResults = Vec<(i64, Option<(f64, f64)>)>;

/// Every deal's result under one variant — `(money, per cent)`: money in the deal's own money
/// (the sample's unit, except under the percent metric, where each row keeps its quote and only
/// the per cent is read) and per cent of the deal's spend, both net of the fact's cost
/// ([`crate::ticks::Outcome::profit_money`]) —
/// what the deal table's plan column shows. `None` where the variant makes no trade of the deal
/// (no fill, or still open where the tape ends): the same rule that leaves the deal out of
/// [`variant_tally`].
/// An unknown take is likewise absent and counted separately in [`VariantScore::unjudged`].
///
/// Args:
///     deals, defaults, kind, values, model: As for [`variant_tally`].
///
/// Returns:
///     The score in simulated close order ([`VariantScore`]) and each deal's result in input
///     order ([`DealResults`]).
pub fn variant_tally_by_deal(
    deals: &[PreparedDeal],
    defaults: &HashMap<String, f64>,
    kind: &str,
    values: &[(String, String)],
    model: ModelSettings,
) -> (VariantScore, DealResults) {
    let bases = Bases::of(deals);
    let per_base = bases.params(
        &HashMap::new(),
        defaults,
        &point_of(values),
        kind,
        model.sanitized(),
    );
    let outcomes: Vec<_> = install_column(|| {
        deals
            .par_iter()
            .zip(bases.of_deal.par_iter())
            .map(|(d, &base)| {
                let (entry, exit) = &per_base[base];
                (!scoring::take_unknown(&d.deal, exit))
                    .then(|| simulate(&d.deal, &d.ticks, entry, exit, d.entry_line.as_deref()))
            })
            .collect()
    });
    tally_by_deal(deals, &outcomes)
}

/// The score of one variant and each deal's result, off its outcomes.
///
/// Args:
///     deals: The deals.
///     outcomes: What the variant came to on each, in their order; `None` where there is no
///         answer.
///
/// Returns:
///     As [`variant_tally_by_deal`].
fn tally_by_deal(
    deals: &[PreparedDeal],
    outcomes: &[Option<Outcome>],
) -> (VariantScore, DealResults) {
    let (replayed, made) = (deals.iter().zip(outcomes))
        .map(|(d, outcome)| {
            let Some(outcome) = outcome else {
                return (ReplayedDeal::failed(), (d.deal.report_uid, None));
            };
            // A deal that spent nothing has no per cent. The percent projection admits only
            // `spentbtc > 0`, so the zero is never a percent-metric cell or tally value.
            let made = (outcome.profit_money(&d.deal))
                .map(|money| (money, outcome.profit_on_spent(&d.deal).unwrap_or(0.0)));
            (ReplayedDeal::of(d, outcome), (d.deal.report_uid, made))
        })
        .unzip();
    (scoring::fold(replayed), made)
}

/// A variant's changes as a point — the one reading [`variant_tally`],
/// [`variant_tally_by_deal`] and [`variant_picture`] take, so a column, its per-deal share and a
/// picture cannot differ. A key the grid does not know is dropped.
pub(super) fn point_of(values: &[(String, String)]) -> Point {
    let mut point = Point::new();
    for (key, value) in values {
        if let Some(field) = TICK_PARAMS.iter().find(|f| f.key == key) {
            point.insert(field.key, value.clone());
        }
    }
    point
}
