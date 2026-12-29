//! `filter_candidates`: the filter tuner's own search over closed trades or over a backtest.

use anyhow::{Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};

use super::filter::{Reason, TradeFilter};
use super::run_sample::RunSample;
use super::trade::{self, Loaded, Want};
use super::{Scope, stats};
use crate::db::metrics::Tally;
use crate::db::tuner::threshold_search::{
    ComposeDecision, ComposeSkip, ComposedSet, EDGES_DEFAULT, EDGES_MIN, RESTARTS_DEFAULT,
    SearchHandle, SearchParams, SearchResult, edges_max, heavy_search_supported, suggest_from_rows,
};
use crate::db::tuner::{FIELDS, FieldClass, FieldSpec};

/// Arguments of `filter_candidates`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilterArgs {
    /// The trades to fit on; absent when a backtest is the sample.
    filter: Option<TradeFilter>,
    /// The report columns to search; every one a strategy can hold a bound for unless named.
    fields: Option<Vec<String>>,
    /// Choose which of the fields to use, not only their bounds.
    #[serde(default)]
    compose: bool,
    min_trades: Option<u32>,
    #[serde(default = "super::whatif::default_holdout")]
    holdout_pct: u32,
    restarts: Option<u32>,
    depth: Option<u32>,
    /// A `u64` as text: JSON numbers lose its last digits.
    seed: Option<String>,
}

/// A call checked before anything is read, so that a wrong one is refused at once and not by the
/// search that was started for it.
#[derive(Debug)]
pub struct FilterSearch {
    args: FilterArgs,
    /// Whether each of [`FIELDS`] is searched.
    searched: Vec<bool>,
    seed: Option<u64>,
}

impl FilterSearch {
    /// Check the arguments.
    ///
    /// Args:
    ///     run: The backtest to fit on; without one the filter of the arguments says which trades.
    pub fn new(args: FilterArgs, run: Option<&RunSample>) -> Result<Self> {
        ensure!(args.holdout_pct <= 90, "holdout_pct must be 0..90");
        ensure!(args.min_trades != Some(0), "min_trades must be at least 1");
        match (&args.filter, run) {
            (Some(filter), None) => {
                super::filter::window(filter)?;
                // Bounds fitted across a mix of strategies describe the mix and none of them.
                // The same id on another core is another strategy with settings of its own.
                ensure!(
                    filter.strategy_ids.len() == 1 && filter.cores.len() == 1,
                    "name one core in filter.cores and one strategy in filter.strategy_ids: filters are not fitted across strategies"
                );
            }
            (None, Some(run)) => {
                ensure!(
                    run.has_entries(),
                    "that backtest has no entry snapshot, so there is nothing to fit filters on; calculate it again with a newer MoonBacktest"
                );
            }
            (None, None) => bail!("supply filter, or backtest to fit on a finished run"),
            (Some(_), Some(_)) => bail!("supply either filter or backtest"),
        }
        let known = |spec: &FieldSpec| {
            spec.class != FieldClass::Detect && run.is_none_or(|run| run.tells(spec.col))
        };
        let searched = match &args.fields {
            None => (FIELDS.iter())
                .map(|spec| spec.mapped() && known(spec))
                .collect(),
            Some(names) => {
                ensure!(!names.is_empty(), "fields must name what to search");
                for name in names {
                    let Some(spec) = FIELDS.iter().find(|spec| spec.col == name) else {
                        bail!("{name} is not a tuner field");
                    };
                    ensure!(known(spec), "{name} is not known of these trades");
                }
                (FIELDS.iter())
                    .map(|spec| names.iter().any(|name| name == spec.col))
                    .collect()
            }
        };
        let seed = (args.seed.as_ref())
            .map(|text| text.parse::<u64>())
            .transpose()
            .map_err(|_| anyhow::anyhow!("seed must be a decimal unsigned integer"))?;
        Ok(Self {
            args,
            searched,
            seed,
        })
    }

    /// Read the trades and search. Blocks for as long as the search takes.
    ///
    /// Errors:
    ///     A read failure or a time-out.
    pub fn run(
        &self,
        scope: &Scope,
        run: Option<&RunSample>,
        handle: &SearchHandle,
    ) -> Result<Value> {
        // A Detect column is not a column of the report: its place stays empty.
        let entry: Vec<&'static str> = (FIELDS.iter())
            .filter(|spec| spec.class != FieldClass::Detect)
            .map(|spec| spec.col)
            .collect();
        let loaded = match (run, &self.args.filter) {
            (Some(run), _) => run.loaded(&entry),
            (None, Some(filter)) => {
                let want = Want {
                    entry: entry.clone(),
                    ..Want::default()
                };
                trade::load(scope, filter, &want, |_, _| Ok(()))?.0
            }
            (None, None) => bail!("nothing to fit on"),
        };
        let (sample, left_out) = sample_of(&loaded, &entry);
        let locked: Vec<_> = (self.searched.iter())
            .map(|searched| (!searched).then_some((None, None)))
            .collect();
        let params = SearchParams {
            restarts: self.args.restarts.map_or(RESTARTS_DEFAULT, |n| n as usize),
            min_n: self.args.min_trades.map(i64::from),
            locked: &locked,
            edges: (self.args.depth)
                .map_or(EDGES_DEFAULT, |n| n as usize)
                .clamp(EDGES_MIN, edges_max()),
            round: true,
            seed: self.seed,
            train_frac: 1.0 - f64::from(self.args.holdout_pct) / 100.0,
            compose: self.args.compose,
        };
        let trades = sample.0.len();
        let found = suggest_from_rows(sample, params, handle);
        let mut answer = told(found.as_ref(), self.args.compose, handle);
        answer["trades"] = json!(trades);
        answer["left_out"] = left_out;
        answer["searched_fields"] = (FIELDS.iter().zip(&self.searched))
            .filter_map(|(spec, searched)| searched.then_some(spec.col))
            .collect();
        answer["cores_on_own_clock"] = (loaded.cores_without_clock_offset.iter())
            .map(u64::to_string)
            .collect();
        if let Some(run) = run {
            answer["sample"] = run.told();
            let searched = FIELDS.iter().zip(&self.searched);
            answer["may_be_unknown"] = json!({
                "fields": run.may_be_unknown(searched.filter(|(_, on)| **on).map(|(spec, _)| spec.col)),
                "reading": "So many deals have zero there, which can mean the run was not given the figure. A figure no deal has is not searched.",
            });
            answer["short_of_tape"] = json!({
                "fields": run.short_of_tape(),
                "reading": "These figures are counted from the tape alone, and so many deals entered before it held enough of it. A bound on such a field is not one for live trading.",
            });
        }
        Ok(answer)
    }
}

/// Profits, one value column per tuner field and closes, in the order of the rows.
type Rows = (Vec<f64>, Vec<Vec<Option<f64>>>, Vec<i64>);

/// The trades a filter is fitted on, and those that are not.
fn sample_of(loaded: &Loaded, entry: &[&'static str]) -> (Rows, Value) {
    let (mut funding, mut unvalued) = (0, 0);
    let places: Vec<Option<usize>> = (FIELDS.iter())
        .map(|spec| entry.iter().position(|name| *name == spec.col))
        .collect();
    let (mut profits, mut closes) = (Vec::new(), Vec::new());
    let mut values = vec![Vec::new(); FIELDS.len()];
    for trade in &loaded.trades {
        if trade.reason == Reason::Funding {
            funding += 1;
            continue;
        }
        let Some(profit) = trade.profit_usdt else {
            unvalued += 1;
            continue;
        };
        profits.push(profit);
        closes.push(trade.close_ms);
        for (column, place) in values.iter_mut().zip(&places) {
            column.push(place.and_then(|at| trade.entry.get(at).copied().flatten()));
        }
    }
    (
        (profits, values, closes),
        json!({"funding_rows":funding,"unvalued_trades":unvalued}),
    )
}

/// The answer to a search that is over.
fn told(found: Option<&SearchResult>, compose: bool, handle: &SearchHandle) -> Value {
    let cut_short = handle.abandoned();
    let Some(found) = found else {
        let state = if handle.is_cancelled() {
            "stopped_before_an_answer"
        } else {
            "too_few_trades"
        };
        return json!({"state":state});
    };
    let tally = |tally: &Tally| {
        json!({"trades":tally.n,"profit_usdt":stats::round(tally.profit,2),
            "winrate_pct":stats::round(tally.winrate(),2),"max_drawdown_usdt":stats::round(tally.max_dd,2)})
    };
    let ranges: Vec<Value> = (found.fields.iter())
        .map(|range| {
            let spec = FIELDS.iter().find(|spec| spec.col == range.field);
            json!({"field":range.field,"from":range.from,"to":range.to,"in_strategy":spec.map(kept_in)})
        })
        .collect();
    // A period closed within one moment is not split, whatever was asked.
    let below = (found.holdout.as_ref().zip(found.fact_holdout.as_ref()))
        .map(|(holdout, fact)| holdout.profit < fact.profit);
    json!({
        "state": if ranges.is_empty() { "nothing_better" } else { "found" },
        "stopped_early": cut_short,
        "ranges": ranges,
        "train": tally(&found.train),
        "holdout": found.holdout.as_ref().map(tally),
        "fact_holdout": found.fact_holdout.as_ref().map(tally),
        "holdout_below_fact": below,
        "seed": found.seed.to_string(),
        "composition": composition(found, compose),
        "reading": "train is the result of the ranges on the oldest part, which the search maximized. holdout is the same ranges on the later part it did not see; compare it with fact_holdout, that part unfiltered. Removing trades cannot tell what would have been entered instead.",
        "to_apply": "Nothing was changed. A bound works only while its Ignore flag and IgnoreFilters are NO; at most two fields fit the Delta2 and Delta3 slots.",
    })
}

/// Where a strategy holds the bounds of a field.
fn kept_in(spec: &FieldSpec) -> Value {
    match spec.slot_type {
        Some(kind) => json!({"slot":"Delta2 or Delta3","type":kind}),
        None => json!({"min":spec.p_min,"max":spec.p_max}),
    }
}

/// What choosing the fields came to, where it was asked for.
fn composition(found: &SearchResult, asked: bool) -> Value {
    if !asked {
        return Value::Null;
    }
    if let Some(set) = &found.composed {
        return chosen(set);
    }
    let why = match found.compose_skipped {
        Some(ComposeSkip::TooFewFolds) => "too few trades or closing moments to compare sets",
        Some(ComposeSkip::NoStrategyScope) => "no single strategy was named",
        None if !heavy_search_supported() => {
            "this host has too few processors for it; the bounds are of all the fields together"
        }
        None => "stopped before the sets were compared",
    };
    json!({"decision":"not_compared","why":why})
}

/// A set of fields that was chosen.
fn chosen(set: &ComposedSet) -> Value {
    let decision = match set.decision {
        ComposeDecision::ReducedSet => "reduced_set",
        ComposeDecision::AllAllowedFields => "all_searched_fields",
        ComposeDecision::NoAdditionalFilters => "no_filter",
    };
    let fields: Vec<_> = (set.fields.iter())
        .map(|(field, folds)| json!({"field":field,"folds":folds}))
        .collect();
    json!({
        "decision": decision,
        "fields": fields,
        "of_folds": set.folds,
        "dropped_at_refit": set.dropped_at_refit,
        "gate_robust": set.gate_robust,
        "declined_set": set.rejected.as_ref().map(|set| json!({"fields":set.fields,
            "lift_where_fitted":stats::round(set.inner_lift,4),"lift_unseen":stats::round(set.gate_lift,4)})),
        "reading": "folds is in how many parts of the period the field kept its bound. gate_robust=false means the parts held back did not separate the choices: the decision is then a ranking, not a confirmed win.",
    })
}

#[cfg(test)]
mod tests;
