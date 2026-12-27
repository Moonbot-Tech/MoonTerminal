//! scoring items for tick searches.

use super::*;

/// One replay result, retaining its simulated close for chronological risk aggregation.
#[derive(Clone, Debug, Default)]
pub struct ReplayedDeal {
    /// The variant lacks the inputs needed to judge this deal's take or SellLevel history.
    pub(super) unjudged: bool,
    /// Closed result in the scope's metric and the entry spend.
    pub(super) result: Option<(f64, f64)>,
    /// Whether the position remains open at the tape's end.
    pub(super) left_open: bool,
    /// Estimated result of an open position at the tape's end.
    pub(super) at_tape_end: Option<f64>,
    /// Simulated exit time; stable sorting preserves input order for equal times.
    pub(super) exit_ms: Option<i64>,
}

impl ReplayedDeal {
    /// The variant bought nothing.
    pub fn not_entered() -> Self {
        Self::default()
    }

    /// Bought and closed.
    ///
    /// Args:
    ///     value: The result in the scope's metric, net of cost.
    ///     spent: The entry size, as `Deal::spent` holds it.
    ///     exit_ms: When it was over, Unix ms.
    pub fn closed(value: f64, spent: f64, exit_ms: i64) -> Self {
        Self {
            result: Some((value, spent)),
            exit_ms: Some(exit_ms),
            ..Self::default()
        }
    }

    /// Bought and still open where the tape ends, with what it would make closed there.
    pub fn open(at_tape_end: Option<f64>) -> Self {
        Self {
            left_open: true,
            at_tape_end,
            ..Self::default()
        }
    }

    /// No answer for this deal: the variant is refused rather than scored without it.
    pub fn failed() -> Self {
        Self {
            unjudged: true,
            ..Self::default()
        }
    }

    /// What an outcome on `deal` comes to: the one reading a model's replay and an outside
    /// engine's run share, so that both are counted alike.
    pub fn of(deal: &PreparedDeal, outcome: &Outcome) -> Self {
        Self {
            unjudged: outcome_unjudged(outcome),
            result: outcome
                .profit_metric(&deal.deal)
                .map(|value| (value, deal.deal.spent)),
            left_open: outcome.left_open(),
            at_tape_end: outcome.open_metric_at_tape_end(&deal.deal, &deal.ticks),
            exit_ms: outcome.exit.map(|exit| exit.t_ms),
        }
    }

    /// Whether there is no answer for the deal.
    pub(in crate::ticks) fn is_failed(&self) -> bool {
        self.unjudged
    }

    /// Whether the deal was bought and left open.
    pub(in crate::ticks) fn is_open(&self) -> bool {
        self.left_open
    }

    /// Whether the deal was bought and closed.
    pub(in crate::ticks) fn is_closed(&self) -> bool {
        self.result.is_some()
    }

    /// Whether the deal was bought and has no result: left open, or without an answer.
    pub(in crate::ticks) fn is_unknown(&self) -> bool {
        self.unjudged || self.left_open
    }

    /// The closed result in the scope's metric; zero where the variant made no trade.
    pub(in crate::ticks) fn made(&self) -> f64 {
        self.result.map_or(0.0, |(profit, _)| profit)
    }
}

/// Every deal's result under one point, in order — `(result, spent)`, the result in the scope's
/// metric as the "Fact" column holds it ([`crate::ticks::Outcome::profit_metric`]), `None` where the
/// point makes no trade of the deal — whether it bought the deal and left it open, and what
/// such a deal would make at the tape's end ([`crate::ticks::Outcome::open_metric_at_tape_end`]).
///
/// Args:
///     deals: The deals.
///     of_deal: Each deal's index into `params` ([`Bases::of_deal`]), as long as `deals`.
///     params: The point's parameters per base ([`Bases::params`]).
///     training: Entry fills and optional EMA windows indexed by the training row;
///         `None` replays the entry too.
/// Deals with an unknown take are left unjudged without replaying entry or exit.
pub(super) fn results(
    deals: &[PreparedDeal],
    of_deal: &[usize],
    params: &[(EntryParams, ExitParams)],
    training: Option<(&[Option<Fill>], &[SeriesMemo])>,
) -> Vec<ReplayedDeal> {
    deals
        .par_iter()
        .enumerate()
        .zip(of_deal.par_iter())
        .map(|((i, d), &base)| {
            let (entry, exit) = &params[base];
            if take_unknown(&d.deal, exit) {
                return ReplayedDeal::failed();
            }
            let outcome = match training {
                Some((fills, series)) => {
                    simulate_prepared(&d.deal, &d.ticks, fills[i], exit, series.get(i))
                }
                None => simulate(&d.deal, &d.ticks, entry, exit, d.entry_line.as_deref()),
            };
            ReplayedDeal::of(d, &outcome)
        })
        .collect()
}

/// A filled position whose exit cannot be judged is neither open nor an untraded deal.
pub(super) fn outcome_unjudged(outcome: &Outcome) -> bool {
    outcome.fill.is_some() && outcome.exit.is_none()
}

/// One variant's score over a set of deals: the tally of the deals it traded, their spend, and
/// the deals that fell out of the tally — so a variant never reads better than the fact because
/// deals silently dropped out.
#[derive(Clone, Debug, Default)]
pub struct VariantScore {
    /// Deals whose take or SellLevel history is unknown: outside both traded and untraded tallies.
    pub unjudged: usize,
    /// The results of the deals the variant traded and closed, in order.
    pub tally: Tally,
    /// Sum of the entry sizes of the deals in `tally`.
    pub spent: f64,
    /// Deals the variant bought and left open inside the tape — no result on record.
    pub open: usize,
    /// What the `open` deals would make closed at the last print of their tapes, summed in the
    /// tally's metric ([`crate::ticks::Outcome::open_metric_at_tape_end`]). An estimate shown beside
    /// the tally, never part of it; NaN once an open deal has no estimate (no print, no price,
    /// nothing spent under the percent metric), so the sum never claims deals it did not value.
    pub open_profit: f64,
    /// Deals the variant has no result for: not bought (its entry did not fill on the tape), or
    /// bought and closed with no result in the scope's metric (nothing spent under the percent
    /// metric).
    pub untraded: usize,
}

impl VariantScore {
    /// Count one deal's replay: its `(metric, spent)` when it made a trade, whether the
    /// position was left open, and what an open one makes at the tape's end.
    pub(super) fn push(
        &mut self,
        result: Option<(f64, f64)>,
        left_open: bool,
        at_tape_end: Option<f64>,
    ) {
        match result {
            Some((value, size)) => {
                self.tally.push(value);
                self.spent += size;
            }
            None if left_open => {
                self.open += 1;
                self.open_profit += at_tape_end.unwrap_or(f64::NAN);
            }
            None => self.untraded += 1,
        }
    }
}

/// The share of a slice's deals the strategies' own replay must trade to stand as the base, per
/// cent. The Entry/Exit axis trusts a group the model reproduces on 80 % of its trades by
/// default (its group gate), and the base is held to the same share.
pub(super) const BASE_MIN_TRADED_PCT: i64 = 80;

/// The tally of the strategies' own replay over `deals` deals, when it is an account of them:
/// no deal left unjudged or open, and at least [`BASE_MIN_TRADED_PCT`] of them traded. Every
/// one of these deals was really traded under those strategies, so each one the replay does not
/// fill is the model failing to reproduce an entry — and the profit it leaves out of the base
/// would read as a gain of any answer that does fill it. The share bounds that error; it does
/// not remove it.
///
/// Args:
///     scored: The replay's score over the slice.
///     deals: How many deals the slice holds.
pub(super) fn whole_replay(scored: VariantScore, deals: usize) -> Option<Tally> {
    let traded = scored.tally.n;
    let enough = traded > 0 && traded * 100 >= deals as i64 * BASE_MIN_TRADED_PCT;
    (scored.unjudged == 0 && scored.open == 0 && enough).then_some(scored.tally)
}

/// The score of a point in simulated close order; arguments as for [`results`].
pub(super) fn score(
    deals: &[PreparedDeal],
    of_deal: &[usize],
    params: &[(EntryParams, ExitParams)],
) -> VariantScore {
    fold(results(deals, of_deal, params, None))
}

/// Per-deal results as one score, the trades in simulated close order.
pub fn fold(mut replayed: Vec<ReplayedDeal>) -> VariantScore {
    // Only the fold changes order: per-deal callers retain their input indices.
    let mut score = VariantScore::default();
    replayed.retain(|deal| {
        if deal.unjudged {
            score.unjudged += 1;
            false
        } else if deal.result.is_some() {
            true
        } else {
            score.push(None, deal.left_open, deal.at_tape_end);
            false
        }
    });
    replayed.sort_by_key(|deal| deal.exit_ms);
    for deal in replayed {
        score.push(deal.result, deal.left_open, deal.at_tape_end);
    }
    score
}

/// Each MoonShot deal's own corridor and the deltas its entry order lived through — what a
/// point's corridor is held against under [`SearchParams::keep_corridor`]. Read once per search:
/// the deltas along a track are the same for every point.
pub(super) struct CorridorGuard {
    /// `(deal index, own corridor, deltas)`; a deal without a MoonShot entry of its own holds
    /// no corridor to keep.
    pub(super) deals: Vec<(usize, MshotParams, Vec<Deltas>)>,
}

impl CorridorGuard {
    pub(super) fn of<D: SampleItem>(deals: &[D]) -> Self {
        Self {
            deals: (deals.iter().enumerate())
                .filter_map(|(i, d)| {
                    let (own, deltas) = d.own_corridor()?;
                    Some((i, own, deltas))
                })
                .collect(),
        }
    }

    /// Whether a point's parameters keep every deal's corridor.
    ///
    /// Args:
    ///     of_deal: Each deal's index into `params` ([`Bases::of_deal`]).
    ///     params: The point's parameters per base ([`Bases::params`]).
    pub(super) fn holds(&self, of_deal: &[usize], params: &[(EntryParams, ExitParams)]) -> bool {
        self.deals
            .iter()
            .all(|(i, own, deltas)| keeps_corridor(&params[of_deal[*i]].0, own, deltas))
    }
}

/// Whether an entry keeps a trade's own corridor ([`MshotParams::never_closer_than`]); an entry
/// of the fact's has none to move. The near bound is held only where the entry method reads it.
pub(super) fn keeps_corridor(entry: &EntryParams, own: &MshotParams, deltas: &[Deltas]) -> bool {
    match entry {
        EntryParams::MoonShot(variant) => {
            let near_too = variant.model.entry_method != EntryMethod::Shift;
            variant.never_closer_than(own, deltas, near_too)
        }
        EntryParams::Fact | EntryParams::Drops(_) => true,
    }
}

/// Whether an entry's corridor fields are in order ([`MshotParams::is_ordered`]); an entry of the
/// fact's has none.
pub(super) fn ordered(entry: &EntryParams) -> bool {
    match entry {
        EntryParams::MoonShot(params) => params.is_ordered(),
        EntryParams::Fact | EntryParams::Drops(_) => true,
    }
}

/// Whether a point's parameters invert the corridor fields of a base that started in order
/// (`start_ordered`, one flag per base, in the bases' order).
pub(super) fn inverts(start_ordered: &[bool], params: &[(EntryParams, ExitParams)]) -> bool {
    start_ordered
        .iter()
        .zip(params)
        .any(|(was, (entry, _))| *was && !ordered(entry))
}

/// Count fitted deals whose take the variant cannot place; refuse before any replay.
pub(super) fn unknown_takes(
    deals: &[PreparedDeal],
    of_deal: &[usize],
    params: &[(EntryParams, ExitParams)],
) -> usize {
    deals
        .iter()
        .zip(of_deal)
        .filter(|(d, base)| take_unknown(&d.deal, &params[**base].1))
        .count()
}

/// Whether the variant lacks a take rule for one fitted deal, shared by search and write checks.
pub(super) fn take_unknown(deal: &Deal, exit: &ExitParams) -> bool {
    !ExitModel::new(exit).take_known(deal)
}

/// What [`check_corridors`] finds of one variant over a sample.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CorridorCheck {
    /// Fitted deals whose take is unknown under the variant's exit parameters.
    pub take_unknown: usize,
    /// Deals whose corridor the variant brings nearer the price than their own.
    pub nearer: usize,
    /// Deals whose corridor fields the variant inverts (`MShotPriceMin ≥ MShotPrice`).
    pub inverted: usize,
    /// Deals with a MoonShot corridor of their own to hold.
    pub checked: usize,
}

/// The corridor rules the search keeps, asked of a variant the search did not make — one typed
/// into a column, before it is written: on how many deals it comes nearer the price than their
/// own corridor ([`SearchParams::keep_corridor`]), and on how many it inverts the corridor's two
/// fields ([`MshotParams::is_ordered`]), and how many fitted deals lack the variant's take inputs.
///
/// Args:
///     deals: Each deal with its strategy's current values ([`PreparedDeal::own`]).
///     defaults, values, model: As for [`variant_tally`]; the kind is each deal's own.
pub fn check_corridors<'a>(
    deals: impl IntoIterator<Item = (&'a Deal, &'a HashMap<String, String>)>,
    defaults: &HashMap<String, f64>,
    values: &[(String, String)],
    model: ModelSettings,
) -> CorridorCheck {
    let point = point_of(values);
    let model = model.sanitized();
    let held = HashMap::new();
    let mut out = CorridorCheck::default();
    for (deal, own_base) in deals {
        let (entry, exit) = params_of(own_base, &held, defaults, &point, &deal.kind, model);
        if take_unknown(deal, &exit) {
            out.take_unknown += 1;
        }
        let Some(EntryParams::MoonShot(own)) = &deal.own_entry else {
            continue;
        };
        out.checked += 1;
        if !keeps_corridor(&entry, own, &deal.entry_deltas()) {
            out.nearer += 1;
        }
        if !ordered(&entry) {
            out.inverted += 1;
        }
    }
    out
}

/// Whether `a` beats `b` where a point may be out of the search: `None` is a point the corridor
/// guard refused, below every point it let through.
pub(super) fn better_score(a: &Option<Tally>, b: &Option<Tally>, min_n: i64) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => better(a, b, min_n),
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// Whether `a` beats `b` under the objective, with the sample floor.
pub(super) fn better(a: &Tally, b: &Tally, min_n: i64) -> bool {
    let a_ok = a.n >= min_n;
    let b_ok = b.n >= min_n;
    if a_ok != b_ok {
        return a_ok;
    }
    if a.profit != b.profit {
        return a.profit > b.profit;
    }
    a.profit_factor() > b.profit_factor()
}

/// `point` less every field the answer does not need: each in turn, in name order, is put back to
/// what the strategies hold, and stays out when the point scores no worse without it.
///
/// A restart starts from the strategies moved a few steps on a few fields, and descent never
/// moves a field whose every step scores the same: such a field rides along to the answer at the
/// value the start drew, and Save would write it. A field the dependency rules see as in effect
/// can still move nothing — 2026-10-01, `SellLevelDelayNext` 1 answered on strategies whose
/// SellLevel was off — so the answer is held to the score, not to the rules alone.
///
/// A field held off its grid ([`pinned`]) is never put back: the strategy's value is one its
/// range leaves out, and the answer comes from the range. Nor is one that trades a different
/// number of deals for the same result: it changes which deals trade, and that is not nothing.
///
/// Args:
///     point: The best point.
///     score: Its score; a refused point (`None`) is returned as it is.
///     pinned: The fields the search holds on their grids.
///     evaluate: The search's scoring, refusals included.
///     min_n: The sample floor.
///     cancelled: Whether the search was stopped; a stopped search answers its point untrimmed.
pub(super) fn drop_passengers(
    point: Point,
    score: Option<Tally>,
    pinned: &Point,
    evaluate: &dyn Evaluate,
    min_n: i64,
    cancelled: &dyn Fn() -> bool,
) -> (Point, Option<Tally>) {
    if score.is_none() {
        return (point, score);
    }
    let mut keys: Vec<&'static str> = point
        .keys()
        .copied()
        .filter(|key| !pinned.contains_key(key))
        .collect();
    keys.sort_unstable();
    let (mut point, mut score) = (point, score);
    let less = |point: &Point, key: &str| {
        let mut without = point.clone();
        without.remove(key);
        without
    };
    for (at, key) in keys.iter().enumerate() {
        if cancelled() {
            break;
        }
        evaluate.ahead(&mut keys[at..].iter().map(|key| vec![less(&point, key)]));
        let without = less(&point, key);
        let trial = evaluate.score(&without);
        let same_trades = matches!((&score, &trial), (Some(a), Some(b)) if a.n == b.n);
        let drop = better_score(&trial, &score, min_n)
            || (same_trades && !better_score(&score, &trial, min_n));
        if drop {
            point = without;
            score = trial;
        }
    }
    (point, score)
}

/// xorshift64*, the same stream shape the threshold search draws its starts from.
pub(super) fn next_random(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    *state = x;
    x.wrapping_mul(0x2545_F491_4F6C_DD1D)
}

/// How many deals of a sample, oldest first, the search fits on under `train_frac` — the slice
/// its `min_n` floor is held on; the rest is the holdout. Taken on the close stamps alone, so a
/// caller can ask before it has the tapes at hand.
///
/// Args:
///     closes: The sample's close stamps, chronological.
///     train_frac: [`SearchParams::train_frac`].
pub fn train_len(closes: &[i64], train_frac: f64) -> usize {
    train_split(closes, train_frac)
}

/// Training indices retained by the purged walk-forward embargo: no replay reads holdout prices.
/// Without a holdout every chronological training deal stays; equality at the embargo is safe.
pub fn purged_train<D: SampleItem>(deals: &[D], train_n: usize) -> Vec<usize> {
    let embargo = deals[train_n..].iter().map(SampleItem::reads_from).min();
    (0..train_n)
        .filter(|&i| embargo.is_none_or(|start| deals[i].reads_to() <= start))
        .collect()
}
