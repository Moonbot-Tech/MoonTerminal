//! `working_time_candidates`: the time tuner's own search for one strategy, answered in the spelling
//! of the strategy's fields.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};

use super::filter::{self, TradeFilter};
use super::run_sample::RunSample;
use super::{Scope, read_error, stats};
use crate::db::analytics::Query;
use crate::db::metrics::Tally;
use crate::db::tuner::{
    self, Money, TimeAxes, TimeEvaluation, TimeWindow, format_week_span, format_working_time,
    is_full_week, parse_week_span, parse_working_time,
};
use crate::db::{ReportAxis, ReportAxisLoad as _};
use crate::util::display_time;

/// What is searched. The last two are the formats of one field and compete for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Axis {
    Week,
    Day,
    Hour,
}

/// Arguments of `working_time_candidates`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleArgs {
    /// Whose trades and of when; all four absent when a backtest is the sample.
    core: Option<String>,
    strategy_id: Option<String>,
    from_ms: Option<i64>,
    to_ms: Option<i64>,
    /// All of them unless named, as on the page.
    #[serde(default = "all_axes")]
    axes: Vec<Axis>,
    /// The windows to stay inside, for a field that is not searched.
    working_week_time: Option<String>,
    working_time: Option<String>,
    /// Trades a schedule has to keep; a tenth of the fitting part unless given.
    min_trades: Option<u32>,
    #[serde(default = "super::whatif::default_holdout")]
    holdout_pct: u32,
    #[serde(default)]
    include_emulator: bool,
}

fn all_axes() -> Vec<Axis> {
    vec![Axis::Week, Axis::Day, Axis::Hour]
}

/// What to search and what to stay inside.
fn axes_of(args: &ScheduleArgs) -> Result<TimeAxes> {
    let has = |axis| args.axes.contains(&axis);
    let (week, day, hour) = (has(Axis::Week), has(Axis::Day), has(Axis::Hour));
    ensure!(week || day || hour, "axes must name what to search");
    // An empty field is no restriction, as in a strategy.
    let given = |text: &Option<String>| text.clone().filter(|text| !text.trim().is_empty());
    let (week_time, time) = (given(&args.working_week_time), given(&args.working_time));
    ensure!(
        !(week && week_time.is_some()),
        "working_week_time is kept only while week is not searched"
    );
    ensure!(
        !((day || hour) && time.is_some()),
        "working_time is kept only while neither day nor hour is searched"
    );
    let week_time = week_time
        .map(|text| parse_week_span(&text).context("working_week_time must be one span, as 1-5"))
        .transpose()?;
    let time = time
        .map(|text| {
            parse_working_time(&text)
                .context("working_time must be one window, as 09:00-18:30 or 5-40")
        })
        .transpose()?;
    Ok(TimeAxes {
        week,
        day,
        hour,
        fixed_week: week_time.filter(|&span| !is_full_week(span)),
        fixed_tod: time.filter(|window| !window.is_full()),
    })
}

/// Run `working_time_candidates`: the time tuner's search on the oldest part of the period, checked
/// on the rest.
///
/// Errors:
///     A bad argument, a read failure or a time-out.
pub fn run(scope: &Scope, sample: Option<&RunSample>, args: ScheduleArgs) -> Result<Value> {
    ensure!(args.holdout_pct <= 90, "holdout_pct must be 0..90");
    ensure!(args.min_trades != Some(0), "min_trades must be at least 1");
    let axes = axes_of(&args)?;
    let min_n = args.min_trades.map(i64::from);
    let train_frac = 1.0 - f64::from(args.holdout_pct) / 100.0;
    if let Some(sample) = sample {
        let of_report = [&args.core, &args.strategy_id].iter().any(|v| v.is_some())
            || args.from_ms.or(args.to_ms).is_some()
            || args.include_emulator;
        ensure!(
            !of_report,
            "with backtest leave out core, strategy_id, from_ms, to_ms and include_emulator: the run says them"
        );
        return over_run(sample, min_n, axes, train_frac);
    }
    let (Some(core), Some(strategy_id)) = (&args.core, &args.strategy_id) else {
        bail!(
            "supply core, strategy_id, from_ms and to_ms, or backtest to search in a finished run"
        );
    };
    let period = TradeFilter {
        from_ms: args.from_ms,
        to_ms: args.to_ms,
        strategy_ids: vec![strategy_id.clone()],
        ..Default::default()
    };
    let (from_ms, to_ms) = filter::window(&period)?;
    let core: u64 = core.parse().context("core must be an exact id")?;
    ensure!(
        scope.cores.contains(&core),
        "core is outside the read scope"
    );
    let strategies = filter::strategy_ids(&period)?;
    let mut conn = crate::db::open_reader().map_err(read_error)?;
    let deadline = Instant::now() + Duration::from_secs(20);
    conn.progress_handler(10_000, Some(move || Instant::now() >= deadline))?;
    let axis = ReportAxis::load(&conn, &jiff::tz::TimeZone::UTC).map_err(read_error)?;
    let own_clock = axis.offset_secs(core, to_ms / 1000).is_none();
    let q = Query {
        axis,
        // Closes are whole seconds there: those inside the half-open window of milliseconds.
        from: ceil_secs(from_ms),
        to: ceil_secs(to_ms),
        cores: vec![core],
        emulator: (!args.include_emulator).then_some(false),
        strategies: strategies.into_iter().map(|id| (id, Some(core))).collect(),
        prefer_usdt: true,
        ..Query::default()
    };
    let (found, money) =
        tuner::suggest_time_usdt_on(&conn, &q, min_n, axes, train_frac).map_err(read_error)?;
    let mut answer = told(&found, money, axes);
    answer["core"] = json!(core.to_string());
    answer["strategy_id"] = json!(strategy_id);
    answer["core_clock_measured"] = json!(!own_clock);
    Ok(answer)
}

/// The same search over the deals of a finished backtest.
fn over_run(run: &RunSample, min_n: Option<i64>, axes: TimeAxes, train_frac: f64) -> Result<Value> {
    let conn = crate::db::open_reader().map_err(read_error)?;
    let axis = ReportAxis::load(&conn, &jiff::tz::TimeZone::UTC).map_err(read_error)?;
    let utc = jiff::tz::TimeZone::UTC;
    let mut measured = true;
    let rows = (run.deals.iter())
        .map(|deal| {
            let at = deal.entry_ms.div_euclid(1000);
            let offset = axis.offset_secs(run.core, at);
            measured &= offset.is_some();
            // The core's own clock read as if it were UTC, as the report's schedule rows are.
            let local = at + i64::from(offset.unwrap_or(0));
            let minute = display_time::minute_of_week(local, &utc).unwrap_or(0);
            (minute / 1440, minute % 1440, deal.profit, deal.close_ms)
        })
        .collect();
    let found = tuner::suggest_time_from_rows(rows, min_n, axes, train_frac);
    let mut answer = told(&found, Money::Quote, axes);
    answer["sample"] = run.told();
    answer["profit_in"] = answer["sample"]["profit_in"].clone();
    answer["core"] = json!(run.core.to_string());
    answer["strategy_id"] = json!(run.strategy_id.to_string());
    answer["core_clock_measured"] = json!(measured);
    answer["clock"] = json!(
        "The run's deals are placed by the moment their entry was filled: it does not tell when the order was placed."
    );
    Ok(answer)
}

/// The first whole second at or after a moment.
fn ceil_secs(ms: i64) -> i64 {
    -(-ms).div_euclid(1000)
}

/// The answer to a finished search.
fn told(found: &TimeEvaluation, money: Money, axes: TimeAxes) -> Value {
    // Rounding outward can widen a window to all there is, which a strategy does not spell.
    let week = found.suggestion.week_span.filter(|&s| !is_full_week(s));
    let time = found.suggestion.tod.filter(|window| !window.is_full());
    let state = match &found.train {
        None => "too_few_trades",
        Some(_) if week.is_none() && time.is_none() => "nothing_better",
        Some(_) => "found",
    };
    let tally = |tally: &Tally| {
        json!({"trades":tally.n,"profit":stats::round(tally.profit,2),
            "winrate_pct":stats::round(tally.winrate(),2),"max_drawdown":stats::round(tally.max_dd,2)})
    };
    let kept = |window: Option<TimeWindow>| window.map(format_working_time);
    json!({
        "state": state,
        "suggestion": {"WorkingWeekTime": week.map(format_week_span), "WorkingTime": kept(time)},
        "searched": {"WorkingWeekTime": axes.week, "WorkingTime": axes.day || axes.hour},
        "kept_inside": {"WorkingWeekTime": axes.fixed_week.map(format_week_span),
            "WorkingTime": kept(axes.fixed_tod)},
        "trades": found.sample_n,
        "profit_in": match money { Money::Usdt => "USDT", Money::Quote => "the core's quote currency: not every trade has a USDT rate" },
        "train": found.train.as_ref().map(tally),
        "holdout": found.holdout.as_ref().map(tally),
        "fact_holdout": found.fact_holdout.as_ref().map(tally),
        "holdout_below_fact": found.holdout.is_some().then(|| found.below_fact()),
        "reading": "train is the suggestion on the oldest part, which the search maximized. holdout is the same suggestion on the later part it did not see; compare it with fact_holdout, that part with no schedule. A null field in suggestion means the search found nothing better than leaving it as it is. Windows are on the core's own clock, by the moment the entry order was placed, and are rounded outward. Funding rows count as in the time tuner.",
        "to_apply": "A schedule works only while the strategy's IgnoreTime and IgnoreFilters are NO. Nothing was changed.",
    })
}

#[cfg(test)]
mod tests;
