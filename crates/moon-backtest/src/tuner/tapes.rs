//! A strategy over stretches of tape, with no trade of the report to hold it against.
//!
//! The strategy is given a market and trades it as it would: not at all, once or many times. Every
//! trade of the run is in the answer, and nothing of the report decides which. That is the whole
//! difference from [`super::Backtest`], which looks for one real trade in the run: the run itself is
//! put together by the same [`TapeRun::new`].
//!
//! # Still open where the tape ends
//!
//! Such a trade is no closed one, and is told apart with what it would make at the last price
//! ([`TapeColumn::closed`], [`TapeColumn::marked`]). The search counts it as closed there, at that
//! price and for the full cost: a point is neither refused for it, as one is on a real trade's
//! tape, nor given it for free. Tapes are minutes long and strategies hold for as long, so that some
//! trade is open at some tape's end under nearly every point; and leaving such trades out would
//! reward the point that never closes a loser, whose losses would then be on no record.
//!
//! # Where a strategy starts to trade
//!
//! With the tape, and it does not watch the market first. The recorder keeps ten minutes before an
//! entry, and they are worth more traded than watched (measured 2026-12-23): a hook's signal comes
//! up to one life of its order (`AutoCancelBuy`) before the fill, and a run that may not act on it
//! loses the trade; what a shot and a spread make depends on their start no more than on the seed of
//! the delays. What is entered in a tape's first minute is the least sure: the
//! short windows a strategy reads are still filling.
//!
//! Every variant of a task starts at one moment, whatever it changes ([`TapeTask::trade`]).
//!
//! # Where the inputs come from when there is no trade to take them from
//!
//! | input | from |
//! |---|---|
//! | exchange-wide deltas | the report rows of the same exchange, any market, filed while the tape ran |
//! | ticker on Gate, Hyperliquid, OKX | the terminal's recording of the market |
//! | way to the exchange and back, zone | the strategy's core |
//! | price step, least lot | the tape, as for a real trade |
//! | order size | the strategy's own setting, through the library |
//! | cost, booked margin | the real trades of the strategy's core ([`CoreTerms`]) |
//!
//! What of these is not known is a [`Remark`] on the answer.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use moon_market_record::venue::{MarketKind, Venue};
use moon_tape_model::coin_key::{CoinMask, coin_match_key, split_coin_list};
use moon_tape_model::metrics::Tally;
use moon_tape_model::threshold_search::SearchHandle;
use moon_tape_model::ticks::batch_search::{
    BatchScorer, BatchSearch, Changes, Results, batch_search_size,
};
use moon_tape_model::ticks::params::TickParam;
use moon_tape_model::ticks::search::{
    MIN_SEARCH_DEALS, ReplayedDeal, SampleItem, SearchParams, VariantScore, default_min_n, fold,
};
use moon_tape_model::ticks::{Deal, Exit, ExitKind, Fill, Sizing, move_pct};

use super::answer;
use super::engine::Engine;
use super::input::{Missing, Note, Remark, TapeRun, usual_fee};
use super::{Refused, strategy};
use crate::library::Library;
use crate::pool::Runner;
use crate::reply::{ExitReason, Report, RunDeal};

/// One tape: a market of an exchange, as the tape store spells them, and the stretch it is held
/// over, both ends included.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TapeKey {
    pub exchange_key: Arc<str>,
    pub market: Arc<str>,
    pub from_ms: i64,
    pub to_ms: i64,
}

/// The strategy that is run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tested {
    /// Its kind, as `strategies.sqlite` spells it.
    pub kind: String,
    /// EVERY field it holds, in strategy spelling: a field left out runs at the library's default.
    pub own: Arc<HashMap<String, String>>,
}

/// What a trade costs and how its per cent is counted: the way the report counts the real trades of
/// a core.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Terms {
    /// What both sides of a trade cost, as a fraction of the position.
    pub cost: f64,
    /// How many times the position is what the core books as spent: the leverage where it books the
    /// margin, one where it books the whole.
    pub booked: f64,
    /// Whether they are read off real trades.
    pub known: bool,
}

/// The terms of a core on its exchange, coin by coin.
#[derive(Clone, Debug, PartialEq)]
pub struct CoreTerms {
    common: Terms,
    /// What was booked for the last trade of each coin, by the coin's match key: the leverage is
    /// set coin by coin.
    booked: HashMap<String, f64>,
}

impl CoreTerms {
    /// The terms of a core by its own trades: the middle one of what they cost and of what was
    /// booked for them. Funding is in the cost of a few and moves the middle by nothing.
    ///
    /// Args:
    ///     venue: The exchange, for [`Terms::usual`] when no trade tells.
    ///     deals: Real trades of the core on that exchange, in the order they closed.
    pub fn of<'a>(venue: Venue, deals: impl IntoIterator<Item = &'a Deal>) -> Self {
        let mut booked = HashMap::new();
        // A coin-settled trade is filed in its coin, and its quantity in contracts: the report's row
        // does not tell the position, so neither the cost nor the margin under it.
        // Neither does one sized on its spend for want of a quantity ([`Sizing::on_spend`]).
        let told = |deal: &&Deal| {
            let sized = deal.sizing.map(|sizing| sizing.notional);
            venue.kind != MarketKind::Quarterly && deal.spent > 0.0 && sized != Some(deal.spent)
        };
        let (mut costs, mut all): (Vec<f64>, Vec<f64>) = (deals.into_iter())
            .filter(told)
            .filter_map(|deal| {
                let sizing = deal.sizing?;
                let (cost, times) = (sizing.cost / sizing.notional, sizing.notional / deal.spent);
                (cost.is_finite() && times.is_finite() && times > 0.0).then(|| {
                    booked.insert(coin_match_key(&deal.coin), times);
                    (cost, times)
                })
            })
            .unzip();
        let middle = |values: &mut Vec<f64>| {
            values.sort_by(f64::total_cmp);
            values.get(values.len() / 2).copied()
        };
        let common = match (middle(&mut costs), middle(&mut all)) {
            (Some(cost), Some(booked)) if cost >= 0.0 => Terms {
                cost,
                booked,
                known: true,
            },
            _ => {
                booked.clear();
                Terms::usual(venue)
            }
        };
        Self { common, booked }
    }

    /// The terms on one coin.
    pub fn on(&self, coin: &str) -> Terms {
        let booked = self.booked.get(&coin_match_key(coin)).copied();
        Terms {
            booked: booked.unwrap_or(self.common.booked),
            ..self.common
        }
    }
}

impl Terms {
    /// The usual terms of an exchange, for a core nothing is known of there.
    pub fn usual(venue: Venue) -> Self {
        Self {
            cost: 2.0 * usual_fee(venue),
            booked: 1.0,
            known: false,
        }
    }

    /// The fee of one side the library is told.
    pub fn side_fee(&self) -> f64 {
        self.cost / 2.0
    }
}

/// One tape with the strategy to run on it.
#[derive(Clone, Debug)]
pub struct TapeTask {
    pub key: TapeKey,
    /// The market's coin.
    pub coin: Arc<str>,
    /// The part of the tape the strategy trades in, both ends included; the whole of it by default.
    pub trade: (i64, i64),
    pub strategy: Arc<Tested>,
    /// What its trades cost there.
    pub terms: Terms,
    /// Whether results are told in per cent of what is spent, and not in money: the scope's metric,
    /// as [`Deal::pnl_pct`].
    pub percent: bool,
}

impl TapeTask {
    /// Put tasks in the order a search takes them in: as they were over.
    pub fn sort(tasks: &mut [Self]) {
        tasks.sort_by(|a, b| {
            let place = |task: &Self| (task.over_ms(), task.key.from_ms);
            (place(a).cmp(&place(b)))
                .then_with(|| a.key.exchange_key.cmp(&b.key.exchange_key))
                .then_with(|| a.key.market.cmp(&b.key.market))
        });
    }

    /// Whether the strategy's coin lists let it trade here under a variant.
    fn is_listed(&self, changes: &Changes) -> bool {
        let list = |key: &str| {
            let changed = (changes.iter()).find(|(name, _)| name.eq_ignore_ascii_case(key));
            let text = match changed {
                Some((_, text)) => Some(text),
                None => self.strategy.own.get(key),
            };
            CoinMask::new(split_coin_list(text.map_or("", String::as_str)))
        };
        let (white, black) = (list("CoinsWhiteList"), list("CoinsBlackList"));
        (white.is_empty() || white.matches(&self.coin)) && !black.matches(&self.coin)
    }
}

/// One trade of a run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TapeTrade {
    pub is_short: bool,
    /// The entry's last fill and its average price.
    pub entry: Fill,
    /// The exit; [`ExitKind::OpenAtWindowEnd`] for one the tape ended before, at the last price for
    /// what was not sold.
    pub exit: Exit,
    /// What closed it; `None` for the price its exit was placed at, while open, and in a search.
    pub reason: Option<ExitReason>,
    /// What was spent, as the report counts it.
    pub spent: f64,
    /// The result, net of cost, in the currency the strategy's orders are in; on a coin-settled
    /// market in the dollars of its contracts.
    pub money: f64,
    /// The same in per cent of what was spent.
    pub percent: f64,
}

impl TapeTrade {
    /// Whether it was still open where the tape ended.
    pub fn is_open(&self) -> bool {
        self.exit.kind == ExitKind::OpenAtWindowEnd
    }
}

/// What a strategy did on one tape.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TapeAnswer {
    /// Its trades, in the order it entered them.
    pub trades: Vec<TapeTrade>,
    /// The strategy's coin lists keep it off this coin, so that it did nothing.
    pub unlisted: bool,
    /// What is to be known of the run; empty in a search.
    pub remarks: Vec<Remark>,
}

impl TapeAnswer {
    /// The answer as the search and the columns count it.
    ///
    /// Args:
    ///     percent: The metric ([`TapeTask::percent`]).
    ///     marked: Whether a trade left open counts as closed at the tape's end, or apart.
    fn counted(&self, percent: bool, marked: bool) -> Results {
        if self.trades.is_empty() {
            return vec![ReplayedDeal::not_entered()];
        }
        let one = |trade: &TapeTrade| {
            let value = if percent { trade.percent } else { trade.money };
            if trade.is_open() && !marked {
                ReplayedDeal::open(Some(value))
            } else {
                ReplayedDeal::closed(value, trade.spent, trade.exit.t_ms)
            }
        };
        self.trades.iter().map(one).collect()
    }
}

/// One variant over a set of tapes.
#[derive(Clone, Debug, Default)]
pub struct TapeColumn {
    /// The closed trades, in the order they closed. `open` and `open_profit` are the trades left
    /// open at the end of their tapes; `untraded` the tapes the strategy did not enter on, those its
    /// lists keep it off among them; `unjudged` the tapes without an answer.
    pub closed: VariantScore,
    /// All the trades, one left open closed at its tape's end: what a search counts
    /// ([`self`](mod@self)).
    pub marked: Tally,
    /// Each tape's answer, in their order.
    pub answers: Vec<Result<TapeAnswer, Refused>>,
}

impl TapeColumn {
    /// Count the answers of `tasks`, one each and in their order. A page that runs its tapes piece
    /// by piece counts what it has with this.
    pub fn of(tasks: &[TapeTask], answers: Vec<Result<TapeAnswer, Refused>>) -> Self {
        let runs = tasks.iter().zip(&answers);
        Self {
            closed: Self::score(runs.clone(), false),
            marked: Self::score(runs, true).tally,
            answers,
        }
    }

    /// Score borrowed runs in task order. A search marks open trades at the end of the tape,
    /// while a displayed column keeps them apart.
    pub fn score<'a>(
        runs: impl Iterator<Item = (&'a TapeTask, &'a Result<TapeAnswer, Refused>)>,
        marked: bool,
    ) -> VariantScore {
        let results = runs.flat_map(|(task, answer)| match answer {
            Ok(answer) => answer.counted(task.percent, marked),
            Err(_) => vec![ReplayedDeal::failed()],
        });
        fold(results.collect())
    }
}

/// One variant on one tape with everything it did, for the chart.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TapePicture {
    pub answer: TapeAnswer,
    /// The path of each trade's entry order and of its exit order, `(Unix ms, price)`, the
    /// placement first; in the trades' order.
    pub orders: Vec<[Vec<(i64, f64)>; 2]>,
}

/// The library over tapes.
///
/// `L` makes a tape's run out of what the terminal holds ([`TapeRun::new`]), and says what it went
/// without. It is asked on the pool's threads, every time a tape is run, so that no more tapes are in
/// memory than runs are under way, and must answer the same every time. A store that is busy it
/// waits for.
pub struct TapeBacktest<L> {
    engine: Engine,
    load: L,
}

impl<L> TapeBacktest<L>
where
    L: Fn(&TapeTask) -> Result<TapeRun, Missing> + Sync,
{
    pub fn new(library: Library, load: L) -> Self {
        Self {
            engine: Engine::new(library),
            load,
        }
    }

    /// [`Self::new`] over whoever has the library elsewhere.
    pub fn by(runner: Arc<Runner>, load: L) -> Self {
        Self {
            engine: Engine::by(runner),
            load,
        }
    }

    /// Run every variant over every tape, laid over its strategy ([`Tested::own`]).
    ///
    /// The runs are repeatable: one seed and one clock phase, so two variants differ by their
    /// settings alone and a pair asked for again answers the same. A tape every variant's coin
    /// lists keep the strategy off is not run.
    ///
    /// Args:
    ///     told: Whether what closed each trade and what the run went without is wanted; a run
    ///         without them is cheaper.
    ///     cancelled: Asked before every run; the runs under way are finished first, up to a second
    ///         or two for a full batch.
    ///
    /// Returns:
    ///     Per tape, in their order, each variant's answer or reason; `None` when cancelled.
    fn answers(
        &self,
        tasks: &[TapeTask],
        variants: &[Changes],
        told: bool,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Option<Vec<Vec<Result<TapeAnswer, Refused>>>> {
        let listed: Vec<Vec<bool>> = (tasks.iter())
            .map(|task| {
                variants
                    .iter()
                    .map(|changes| task.is_listed(changes))
                    .collect()
            })
            .collect();
        let run: Vec<&TapeTask> = (tasks.iter().zip(&listed))
            .filter(|(_, listed)| listed.contains(&true))
            .map(|(task, _)| task)
            .collect();
        let answers = self.engine.priced(
            &run,
            |task| &task.strategy.kind,
            variants,
            cancelled,
            |task, variants| {
                let run = (self.load)(task)?;
                let own = &task.strategy.own;
                let variants = variants
                    .iter()
                    .map(|changes| strategy::variant(own, changes));
                let known = Known::of(task, &run, told);
                Ok((run.job(told, variants.collect::<Result<_, _>>()?), known))
            },
            |task, known, report| answer_of(task, report, known),
        )?;
        let mut answers = answers.into_iter();
        let nothing = |_: &bool| {
            Ok(TapeAnswer {
                unlisted: true,
                ..TapeAnswer::default()
            })
        };
        let of_task = |listed: Vec<bool>| -> Option<Vec<_>> {
            if !listed.contains(&true) {
                return Some(listed.iter().map(nothing).collect());
            }
            let mut of_task = answers.next()?;
            // Whatever became of the run it shared: what a variant answers is its own.
            for (answer, listed) in of_task.iter_mut().zip(listed) {
                if !listed {
                    *answer = nothing(&listed);
                }
            }
            Some(of_task)
        };
        listed.into_iter().map(of_task).collect()
    }

    /// Several variants over the same tapes, side by side: the strategy as it stands is the empty
    /// one. The variants of a tape are run together, which costs less than one by one.
    ///
    /// Returns:
    ///     A column per variant; `None` when cancelled.
    pub fn columns(
        &self,
        tasks: &[TapeTask],
        variants: &[Changes],
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Option<Vec<TapeColumn>> {
        let columns = self.answer_columns(tasks, variants, cancelled)?;
        Some(
            columns
                .into_iter()
                .map(|answers| TapeColumn::of(tasks, answers))
                .collect(),
        )
    }

    /// Answers in task order for each variant, without scoring an incomplete batch.
    /// Returns `None` when cancelled.
    pub fn answer_columns(
        &self,
        tasks: &[TapeTask],
        variants: &[Changes],
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Option<Vec<Vec<Result<TapeAnswer, Refused>>>> {
        let mut of_variant: Vec<Vec<_>> = variants.iter().map(|_| Vec::new()).collect();
        for of_task in self.answers(tasks, variants, true, cancelled)? {
            for (column, answer) in of_variant.iter_mut().zip(of_task) {
                column.push(answer);
            }
        }
        Some(of_variant)
    }

    /// One variant on one tape with the paths of its orders.
    pub fn picture(&self, task: &TapeTask, changes: &Changes) -> Result<TapePicture, Refused> {
        if !task.is_listed(changes) {
            return Ok(TapePicture {
                answer: TapeAnswer {
                    unlisted: true,
                    ..TapeAnswer::default()
                },
                orders: Vec::new(),
            });
        }
        let mut answers = self.engine.annotated(
            &[task],
            &SearchHandle::new(),
            |task| {
                let run = (self.load)(task)?;
                let variant = strategy::variant(&task.strategy.own, changes)?;
                let known = Known::of(task, &run, true);
                Ok((run.job(true, vec![variant]), known))
            },
            |task, known, report| TapePicture {
                answer: answer_of(task, report, &known),
                orders: (in_order(report).into_iter())
                    .map(|run| [true, false].map(|entry| answer::order_path(report, run, entry)))
                    .collect(),
            },
        );
        answers.pop().ok_or(Refused::Cancelled)?
    }

    /// How long [`Self::columns`] will take, from what runs of these kinds took on the reference
    /// machine and, once it has run something, on this one.
    ///
    /// Args:
    ///     kinds: The strategy kind of each tape's run.
    ///     variants: How many variants each is run for.
    pub fn estimate<'a>(
        &self,
        kinds: impl IntoIterator<Item = &'a str>,
        variants: usize,
    ) -> Duration {
        self.engine.estimate(kinds, variants)
    }
}

/// (Tape, variant) pairs up to which a search of both groups walks the exit under every entry it
/// tries: it reaches an entry that pays only with its own exit, at many times the price.
const NEST_EVALUATIONS: f64 = 60_000.0;

/// The search over `fields`, as it is run and as it is counted.
///
/// Args:
///     tapes: How many tapes its training slice holds.
pub fn search_over<'a>(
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

impl<L> BatchScorer<TapeTask> for TapeBacktest<L>
where
    L: Fn(&TapeTask) -> Result<TapeRun, Missing> + Sync,
{
    fn price(
        &self,
        tasks: &[TapeTask],
        variants: &[Changes],
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Option<Vec<Vec<Results>>> {
        let answers = self.answers(tasks, variants, false, cancelled)?;
        let counted = |(task, answers): (&TapeTask, Vec<Result<TapeAnswer, Refused>>)| {
            let one = |answer: Result<TapeAnswer, Refused>| match answer {
                Ok(answer) => answer.counted(task.percent, true),
                Err(cause) => {
                    log::debug!("backtest: no answer: {cause}");
                    vec![ReplayedDeal::failed()]
                }
            };
            answers.into_iter().map(one).collect()
        };
        Some(tasks.iter().zip(answers).map(counted).collect())
    }
}

/// A tape of a search's sample. Nobody traded it in life: the strategy as it stands is what an
/// answer is held to.
impl SampleItem for TapeTask {
    /// The tape, the part of it traded and the strategy: a sample may hold several strategies over
    /// one tape. A strategy is known by its place in memory, which the tasks of one sample share.
    type Key = (TapeKey, (i64, i64), usize);

    fn key(&self) -> Self::Key {
        let strategy = Arc::as_ptr(&self.strategy) as usize;
        (self.key.clone(), self.trade, strategy)
    }

    fn own(&self) -> &Arc<HashMap<String, String>> {
        &self.strategy.own
    }

    fn over_ms(&self) -> i64 {
        self.trade.1.min(self.key.to_ms)
    }

    fn reads_from(&self) -> i64 {
        self.trade.0.max(self.key.from_ms)
    }

    fn reads_to(&self) -> i64 {
        self.over_ms()
    }

    fn id(&self) -> i64 {
        self.key.from_ms
    }

    /// A tape without a trade is an answer like any other, so the whole of them is an account
    /// however few traded.
    fn account(scored: VariantScore, _items: usize) -> Option<Tally> {
        (scored.unjudged == 0 && scored.open == 0).then_some(scored.tally)
    }

    /// Half of the trades the strategy makes as it stands. Where it makes hardly any, half of the
    /// fewest a search is fitted on: an answer of three trades is luck.
    fn least_trades(_items: usize, base: Option<&Tally>) -> i64 {
        let made = base.map_or(0, |base| usize::try_from(base.n).unwrap_or(0));
        default_min_n(made.max(MIN_SEARCH_DEALS))
    }
}

/// The run's trades in the order it entered them.
fn in_order(report: &Report) -> Vec<&RunDeal> {
    let mut trades: Vec<&RunDeal> = report.deals.iter().collect();
    trades.sort_by_key(|run| (run.entry_at, run.entry_order));
    trades
}

/// What the reader of a run's reports is to know of the run.
struct Known {
    /// What the run goes without; `None` in a search, which reads no remarks.
    remarks: Option<Vec<Remark>>,
    /// What one contract is worth, on a market counted in contracts.
    contract: Option<f64>,
}

impl Known {
    fn of(task: &TapeTask, run: &TapeRun, told: bool) -> Self {
        let mut remarks = run.remarks().to_vec();
        if !task.terms.known {
            remarks.push(Remark::UsualTerms);
        }
        Self {
            remarks: told.then_some(remarks),
            contract: run.contract(),
        }
    }
}

/// Every trade of a run's report, as the report counts a real one.
fn answer_of(task: &TapeTask, report: &Report, known: &Known) -> TapeAnswer {
    let trades = in_order(report).into_iter();
    let remarks = known.remarks.as_ref().map(|remarks| {
        let said = report.summary.notes.iter().cloned();
        let said = said.map(|text| Remark::Run(Note::Library(text)));
        remarks.iter().cloned().chain(said).collect()
    });
    TapeAnswer {
        trades: trades
            .filter_map(|run| trade_of(&task.terms, report, run, known.contract))
            .collect(),
        unlisted: false,
        remarks: remarks.unwrap_or_default(),
    }
}

/// One trade of a run, sized as a real one ([`Sizing`]): its move on the position it had less what
/// both its sides cost. One left open pays for a sale it did not make yet, as closing it would.
///
/// Args:
///     contract: What one contract is worth, on a market counted in contracts ([`TapeRun::contract`]).
///
/// Returns:
///     `None` for a trade without a price, which the library does not make.
pub fn trade_of(
    terms: &Terms,
    report: &Report,
    run: &RunDeal,
    contract: Option<f64>,
) -> Option<TapeTrade> {
    let exit = match run.exit.filter(|_| run.closed) {
        Some(exit) => Exit {
            t_ms: answer::ms(exit.at),
            price: exit.price,
            kind: answer::kind(report.exit_reason(run)),
        },
        None => {
            // What was sold went at its price, and the rest is worth the last one.
            let sold = run.exit.map_or(0.0, |exit| exit.price * run.exited_qty);
            let left = (run.entered_qty - run.exited_qty).max(0.0);
            Exit {
                t_ms: answer::ms(report.summary.to),
                price: (sold + run.mark_price * left) / (run.exited_qty + left),
                kind: ExitKind::OpenAtWindowEnd,
            }
        }
    };
    let notional = run.entered_qty * contract.unwrap_or(run.entry_price);
    let sizing = Sizing {
        notional,
        cost: terms.cost * notional,
    };
    let money = sizing.money(move_pct(run.short, run.entry_price, exit.price)?);
    let spent = notional / terms.booked;
    (spent > 0.0 && money.is_finite()).then(|| TapeTrade {
        is_short: run.short,
        entry: Fill {
            t_ms: answer::ms(run.entry_at),
            price: run.entry_price,
        },
        exit,
        reason: report.exit_reason(run),
        spent,
        money,
        percent: money / spent * 100.0,
    })
}

#[cfg(test)]
mod tests;
