//! The trades an AI client's Entry/Exit search learns on: one strategy's closed trades with the
//! prints the host keeps around them, judged as the Entry/Exit page judges its table.
//!
//! The prints are read off the FILE the host names, as [`super::backtest`] reads them: the station
//! has no store of the terminal's kind. Nothing is fetched here: a trade whose tape is not held is
//! counted, not waited for.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use anyhow::{Result, ensure};
use serde::Serialize;

use super::backtest::Scope;
use super::candles::venue_of_key;
use super::reports::read_error;
use crate::db::analytics::Query;
use crate::db::tuner::StrategyValuesReader;
use crate::db::tuner::ticks::record::{fit_for_search, fit_on_fact_stop};
use crate::db::tuner::ticks::replay::{self, Clocks};
use crate::db::tuner::ticks::search::PreparedDeal;
use crate::db::tuner::ticks::{
    Deal, DealKey, DealsRead, ModelSettings, ParamGroup, TickParam, model_window, params, tail,
};
use crate::db::{ProfitMetric, ReportAxis, ReportAxisLoad as _};
use crate::feed::types::Tick;
use crate::market::kline_cache::KlineCache;
use crate::market::trade_replay::trade_cache::TapeFile;
use crate::market::trade_replay::{long_position_ms, margin_ms};

/// How a host judges trades: the settings its own page has in force.
#[derive(Clone, Debug)]
pub struct Rules {
    pub model: ModelSettings,
    /// The shortest tape past a trade's close, seconds.
    pub min_tail_s: u32,
    /// The trades whose station said it has no more of their tape.
    pub refused: Arc<HashSet<DealKey>>,
    /// The prints one search may hold in memory.
    pub max_prints: usize,
}

/// Whose trades, and what will be changed of them.
#[derive(Clone, Debug)]
pub struct Wanted<'a> {
    pub strategy: u64,
    /// The first moment of the closes and the first one after them, UTC seconds.
    pub period: (i64, i64),
    /// Results in per cent of what is spent, not in money.
    pub percent: bool,
    pub include_emulator: bool,
    /// The fields the search moves.
    pub fields: &'a [&'static TickParam],
    /// Every field the strategy holds, as it is saved.
    pub own: Arc<HashMap<String, String>>,
    /// The defaults of the core's schema.
    pub defaults: &'a HashMap<String, f64>,
}

/// The trades that are not searched on, by why.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct LeftOut {
    /// Reports with no millisecond stamps.
    pub without_ms: usize,
    /// Funding, liquidations and joined sells.
    pub service_rows: usize,
    /// Closed by hand or by a panic sell, or of a kind that cannot be replayed.
    pub not_tunable: usize,
    /// The core's catalogue and the tape file know no market of that coin.
    pub no_market: usize,
    /// The host does not hold the prints the replay needs.
    pub no_tape: usize,
    /// The tape ends too soon after the close, and more of it can still be had.
    pub short_tail: usize,
    /// The tape has a hole between the buy and the close.
    pub hole_in_tape: usize,
    /// The model does not repeat the trade under the settings of its day.
    pub not_repeated: usize,
    /// Repeated only by the trade's own stop, which this search moves.
    pub stop_only_by_fact: usize,
    /// Older trades past what one search may hold in memory.
    pub over_memory: usize,
}

/// How many of the judged trades the model repeats.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Repeated {
    pub entries: usize,
    pub of_entries: usize,
    pub exits: usize,
    pub of_exits: usize,
}

/// What a search runs over.
pub struct Sample {
    /// Chronological by close.
    pub deals: Vec<PreparedDeal>,
    /// The closed trades of the period, those left out among them.
    pub trades: usize,
    pub left_out: LeftOut,
    pub repeated: Repeated,
    /// The searched trades the order archive holds no lines of: the model then knows less of how
    /// their orders stood.
    pub without_order_lines: usize,
}

/// Read the closed trades of a strategy with their tapes and judge each. Blocks.
///
/// Args:
///     file: The host's tape file; none is created.
///     market_of: The market a coin's prints are filed under ([`Scope::market_of`]).
///     go_on: Asked between trades; `false` ends the read with an error.
pub fn sample(
    file: &Path,
    scope: &Scope,
    klines: Option<&KlineCache>,
    rules: &Rules,
    wanted: &Wanted<'_>,
    market_of: &dyn Fn(&TapeFile, &str) -> Option<String>,
    go_on: &dyn Fn() -> bool,
) -> Result<Sample> {
    let read = trades(scope, wanted)?;
    let mut left_out = LeftOut {
        without_ms: read.without_ms,
        service_rows: read.service,
        not_tunable: read.untunable,
        ..LeftOut::default()
    };
    let trades = read.deals.len() + read.without_ms + read.service + read.untunable;
    let tapes = file
        .try_exists()?
        .then(|| TapeFile::open(file))
        .transpose()?;
    let reader = StrategyValuesReader::new();
    let keys = params::param_keys();
    let values = |deal: &Deal| {
        let core = Some(deal.core_uid);
        reader.values_at(deal.strategy_id, core, deal.buy_ms, &keys)
    };
    let lines = replay::archived_lines(&read.deals);
    let clocks = replay::calibrate_clocks(
        (read.deals.iter()).filter_map(|deal| Some((deal, lines.get(&deal.key())?))),
        values,
        wanted.defaults,
        rules.model,
    );
    let judging = Judging {
        scope,
        klines,
        rules,
        wanted,
        tapes: tapes.as_ref(),
        clocks: clocks.get(&scope.core).copied().unwrap_or_default(),
        now_ms: crate::util::now_unix_ms_i64(),
        entry_owed: (wanted.fields.iter()).any(|field| field.group == ParamGroup::Entry),
        keeps_fact_stop: !(wanted.fields.iter()).any(|field| params::moves_fact_stop(field.key)),
    };
    let mut markets: HashMap<String, Option<String>> = HashMap::new();
    let mut repeated = Repeated::default();
    let (mut deals, mut held, mut without_order_lines) = (Vec::new(), 0, 0);
    // Latest first: they are the ones worth keeping where not all of them fit.
    let mut waiting = read.deals.into_iter().rev();
    for deal in waiting.by_ref() {
        ensure!(go_on(), "the search was stopped while the trades were read");
        let market = (markets.entry(deal.coin.clone()))
            .or_insert_with(|| market_of(tapes.as_ref()?, &deal.coin))
            .clone();
        let lines = lines.get(&deal.key()).cloned().unwrap_or_default();
        let values = values(&deal).unwrap_or_default();
        let answered = lines.answered;
        let judged = judging.judge(deal, market.as_deref(), &values, lines, &mut repeated)?;
        match judged {
            Err(why) => *why.of(&mut left_out) += 1,
            Ok(deal) => {
                // A bar takes the room of two prints.
                held += deal.ticks.len() + 2 * deal.deal.bars.as_ref().map_or(0, |bars| bars.len());
                if held > rules.max_prints && !deals.is_empty() {
                    left_out.over_memory = 1 + waiting.len();
                    break;
                }
                without_order_lines += usize::from(!answered);
                deals.push(deal);
            }
        }
    }
    deals.reverse();
    Ok(Sample {
        deals,
        trades,
        left_out,
        repeated,
        without_order_lines,
    })
}

/// The closed trades of the strategy, as the tuner's page reads them.
fn trades(scope: &Scope, wanted: &Wanted<'_>) -> Result<DealsRead> {
    let axis = {
        let reader = crate::db::open_reader().map_err(read_error)?;
        let snapshot = crate::db::read_snapshot(&reader).map_err(read_error)?;
        ReportAxis::load(&snapshot, &jiff::tz::TimeZone::UTC).map_err(read_error)?
    };
    let query = Query {
        axis,
        from: wanted.period.0,
        to: wanted.period.1,
        cores: vec![scope.core],
        strategies: vec![(wanted.strategy as i64, Some(scope.core))],
        emulator: (!wanted.include_emulator).then_some(false),
        metric: if wanted.percent {
            ProfitMetric::Percent
        } else {
            ProfitMetric::Quote
        },
        ..Query::default()
    };
    crate::db::tuner::ticks::read_deals(&query).map_err(read_error)
}

/// Why a trade is not searched on.
#[derive(Clone, Copy, Debug)]
enum Out {
    Market,
    Tape,
    ShortTail,
    Hole,
    NotRepeated,
    FactStop,
}

impl Out {
    /// The count it belongs to.
    fn of(self, counts: &mut LeftOut) -> &mut usize {
        match self {
            Self::Market => &mut counts.no_market,
            Self::Tape => &mut counts.no_tape,
            Self::ShortTail => &mut counts.short_tail,
            Self::Hole => &mut counts.hole_in_tape,
            Self::NotRepeated => &mut counts.not_repeated,
            Self::FactStop => &mut counts.stop_only_by_fact,
        }
    }
}

/// What every trade of one sample is judged by.
struct Judging<'a> {
    scope: &'a Scope,
    klines: Option<&'a KlineCache>,
    rules: &'a Rules,
    wanted: &'a Wanted<'a>,
    /// `None` on a host that has recorded nothing yet.
    tapes: Option<&'a TapeFile>,
    clocks: Clocks,
    now_ms: i64,
    /// Whether the search moves the entry: a tape then owes the entry order's whole life.
    entry_owed: bool,
    /// Whether the search leaves the trades' own stops standing.
    keeps_fact_stop: bool,
}

impl Judging<'_> {
    /// Put one trade before the model, by the rules of the page's table.
    ///
    /// Errors:
    ///     A tape file that cannot be read.
    fn judge(
        &self,
        mut deal: Deal,
        market: Option<&str>,
        values: &HashMap<String, String>,
        lines: replay::ArchivedLines,
        repeated: &mut Repeated,
    ) -> Result<Result<PreparedDeal, Out>> {
        let Some(tapes) = self.tapes else {
            return Ok(Err(Out::Tape));
        };
        let Some(market) = market else {
            return Ok(Err(Out::Market));
        };
        let Some(window) = model_window(&deal, margin_ms(), long_position_ms()) else {
            return Ok(Err(Out::Tape));
        };
        let min_tail_s = self.rules.min_tail_s;
        let spans = tail::focus_with_tail(&window, tail::record_tail_ms(min_tail_s, margin_ms()));
        let answer = self.scope.held(tapes, market, &spans)?;
        let (ticks, covered): (Vec<Tick>, _) = (answer.ticks, answer.covered);
        let trail_ms = replay::held_around(&covered, &deal).map_or(0, |(_, trail)| trail);
        let long_enough = tail::reaches(trail_ms, tail::floor_ms(min_tail_s));
        let venue = venue_of_key(&self.scope.exchange_key);
        // A tail nobody can lengthen any more is judged as it is.
        let short_allowed = !long_enough
            && (self.rules.refused.contains(&deal.key())
                || !replay::tail_fillable(venue, market, deal.close_ms, trail_ms, self.now_ms));
        let (exit_held, entry_held) =
            replay::held_sides(&covered, &window, deal.buy_ms, short_allowed);
        if ticks.is_empty() || !exit_held {
            return Ok(Err(Out::Tape));
        }
        let beside = |deal: &Deal| {
            let Some(klines) = self.klines else {
                return replay::Beside::default();
            };
            let place = (&*self.scope.exchange_key, market);
            let btc = self.scope.btc.as_deref();
            replay::Beside::read(klines, place, btc, deal, &ticks, &covered)
        };
        let model = self.rules.model;
        let verdict = replay::judge(
            &mut deal,
            (&ticks, &covered),
            values,
            self.wanted.defaults,
            model,
            &lines,
            self.clocks,
            entry_held,
            self.entry_owed,
            beside,
        );
        let Some(verdict) = verdict else {
            return Ok(Err(Out::Tape));
        };
        repeated.of_entries += usize::from(verdict.entry.is_some());
        repeated.entries += usize::from(verdict.entry == Some(true));
        repeated.of_exits += usize::from(verdict.exit.is_some());
        repeated.exits += usize::from(verdict.exit == Some(true));
        let whole = fit_for_search(&verdict);
        Ok(if !whole && !fit_on_fact_stop(&verdict, &model) {
            Err(Out::NotRepeated)
        } else if !long_enough && !short_allowed {
            Err(Out::ShortTail)
        } else if deal.gap.is_some() {
            Err(Out::Hole)
        } else if !whole && !self.keeps_fact_stop {
            Err(Out::FactStop)
        } else {
            let mut deal = PreparedDeal {
                deal,
                ticks: ticks.into(),
                entry_line: lines.entry_points,
                trail_ms,
                own: self.wanted.own.clone(),
            };
            deal.clip_to_trail();
            Ok(deal)
        })
    }
}

#[cfg(test)]
mod tests;
