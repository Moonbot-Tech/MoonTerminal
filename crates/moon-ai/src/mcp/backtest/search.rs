//! `backtest_search`: the Backtest page's search for better values of one strategy's fields, over
//! the tapes and by the calculator of a run.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use moon_backtest::pool::Runner;
use moon_backtest::reply::Refusal;
use moon_backtest::session::RunError;
use moon_backtest::tuner::tapes::{TapeKey, Tested, search_over};
use moon_backtest::tuner::{Backtest, Missing, TapeBacktest, TapeRun, TapeTask, Trust};
use moon_core::automation::backtest::{self, Scope};
use moon_core::automation::ids;
use moon_core::db::tuner::StrategyValuesReader;
use moon_core::db::tuner::threshold_search::SearchHandle;
use moon_core::db::tuner::ticks::batch_search::{Checks, suggest_batched};
use moon_core::db::tuner::ticks::params::schema::{FieldUse, field_use};
use moon_core::db::tuner::ticks::params::{ParamGroup, TickParam};
use moon_core::db::tuner::ticks::search::{
    DEFAULT_MAX_PASSES, DEFAULT_RESTARTS, RiskLimits, SampleItem as _, SearchMiss, SearchParams,
    Suggested, sample_floor, train_len,
};
use moon_core::db::tuner::ticks::{Deal, ModelSettings};
use moon_core::feed::types::{SchemaField, StrategySchemaModel};
use moon_core::station_api::mcp::Scope as Right;
use serde::Deserialize;
use serde_json::{Value, json};

use super::super::searches::fields::{
    Field, Metric, candidate, changed, common_schema, counted_in, default_holdout, fields_of,
    grid_of, missed, seed_of, tally,
};
use super::super::{Caller, Shared};
use super::inputs::{Ground, Inputs};
use super::plan::{self, Plan, Stretch};
use super::run::{Engine, Stopped, too_old};
use super::set;

/// How long a core may calculate one tape: its variants take seconds.
const RUN_MOST: Duration = Duration::from_secs(300);

/// The arguments of `backtest_search`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Ask {
    #[serde(rename = "core")]
    _core: Value,
    strategy_id: Value,
    pub(super) select: Option<Vec<Stretch>>,
    pub(super) set: Option<i64>,
    pub(super) same_tapes_as: Option<String>,
    fields: Vec<Field>,
    #[serde(default)]
    metric: Metric,
    #[serde(default = "default_holdout")]
    holdout_pct: u32,
    min_trades: Option<u32>,
    restarts: Option<usize>,
    passes: Option<usize>,
    steps: Option<u32>,
    seed: Option<String>,
    pub(super) calculate_on: Option<Value>,
}

/// Everything a search takes with it off the owner's thread.
pub(super) struct Search {
    pub(super) asked: Ask,
    pub(super) file: PathBuf,
    pub(super) scope: Scope,
    /// The cores whose trades may be read, all of one exchange.
    pub(super) peers: Vec<u64>,
    pub(super) before: Option<Arc<super::run::Run>>,
    pub(super) schema: StrategySchemaModel,
    pub(super) engine: Engine,
    pub(super) who: Caller,
    pub(super) cores: Vec<u64>,
    pub(super) shared: Weak<Shared>,
}

impl Search {
    /// Tells whether the caller may still read what is searched in.
    fn allowed(&self) -> Arc<dyn Fn() -> bool + Send + Sync> {
        let (shared, who, cores) = (self.shared.clone(), self.who.clone(), self.cores.clone());
        Arc::new(move || {
            let shared = shared.upgrade();
            shared.is_some_and(|shared| who.still(&shared, Right::Read, &cores).is_ok())
        })
    }

    /// Search to the end or to a stop. Blocks.
    pub(super) fn run(self, handle: &SearchHandle) -> Result<Value> {
        let id = ids::parse(&self.asked.strategy_id)?;
        let seed = seed_of(self.asked.seed.as_deref())?;
        let ask = plan::Ask::alone(
            id,
            self.asked.select.clone(),
            self.asked.same_tapes_as.clone(),
        );
        let before = self.before.as_deref().map(|run| &run.plan);
        let shared = self.shared.upgrade().context("the service is closing")?;
        let klines = (shared.host.candles)();
        drop(shared);
        let laid = (self.asked.set)
            .map(|set| set::lay(&self.file, &self.scope, set, &self.peers, klines.as_ref()))
            .transpose()?;
        let plan = plan::make(&self.file, &self.scope, &ask, before, laid)?;
        let asked = &plan.strategies[0];
        let fields = fields_of(
            &self.asked.fields,
            self.asked.steps,
            &self.schema,
            &asked.kind,
            &asked.own,
            knob_of,
        )?;
        sample_floor(plan.pieces.len()).map_err(|miss| anyhow::anyhow!(missed(&miss, "tapes")))?;

        let ground = Ground::new(self.file.clone(), self.peers.clone(), klines);
        ground.fetch_candles(&self.scope, &plan, &|| !handle.is_cancelled());
        let inputs = ground.read(&self.scope, &plan)?;

        let tested = Arc::new(Tested {
            kind: asked.kind.clone(),
            own: asked.own.clone(),
        });
        let mut tasks = self.tasks(&plan, &inputs, &tested)?;
        TapeTask::sort(&mut tasks);
        // What a core cannot do for one tape it can do for none: the search ends with its words.
        let failed: Arc<Mutex<Option<String>>> = Arc::default();
        let allowed = self.allowed();
        let runner = self.engine.runner(handle, &failed, &allowed);
        let load = |task: &TapeTask| {
            if !allowed() {
                handle.cancel();
                return Err(Missing::WholeTape);
            }
            inputs.run_of(
                &self.scope,
                &task.key,
                task.trade,
                &tested.kind,
                &task.terms,
            )
        };
        let backtest = self.backtest(&runner, load);
        let over: Vec<i64> = tasks.iter().map(TapeTask::over_ms).collect();
        let train_frac = 1.0 - f64::from(self.asked.holdout_pct) / 100.0;
        let held = HashMap::new();
        let searched = |group| fields.knobs.iter().any(|knob| knob.group == group);
        let params = SearchParams {
            held: &held,
            defaults: &fields.defaults,
            kind: &tested.kind,
            vary_entry: searched(ParamGroup::Entry),
            vary_exit: searched(ParamGroup::Exit),
            locked: &fields.locked,
            grids: &fields.grids,
            restarts: self.asked.restarts.unwrap_or(DEFAULT_RESTARTS),
            min_n: self.asked.min_trades.map(i64::from),
            seed,
            train_frac,
            max_passes: self.asked.passes.unwrap_or(DEFAULT_MAX_PASSES),
            model: ModelSettings::default(),
            keep_corridor: false,
            risk: RiskLimits::default(),
            screen_entry: true,
        };
        let search = search_over(
            &fields.all,
            &params,
            train_len(&over, train_frac),
            &backtest,
        );
        let found = suggest_batched(&tasks, &search, handle);
        let failure = || failed.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(why) = failure() {
            bail!(why);
        }
        ensure!(allowed(), "the access to the core was withdrawn");
        let too_few = matches!(found.suggested.result, Err(SearchMiss::TooFew { .. }));
        if too_few && found.work.failed_deals > 0 && !handle.is_cancelled() {
            // The search keeps no reasons: the first tape without an answer tells its own again.
            let why = tasks.iter().find_map(|task| {
                let one = std::slice::from_ref(task);
                let answers =
                    backtest.answer_columns(one, &[Vec::new()], &|| handle.is_cancelled());
                answers?.into_iter().flatten().find_map(Result::err)
            });
            bail!(
                "{} of {} tapes could not be calculated: {}",
                found.work.failed_deals,
                tasks.len(),
                failure()
                    .or(why.map(|why| why.to_string()))
                    .unwrap_or_else(|| "no reason was given".to_owned())
            );
        }
        let stopped_early = handle.abandoned();
        // A stop is a wish to have the answer now: the check of the library is left out then.
        let trust = (!handle.is_cancelled())
            .then(|| self.trust(&runner, &plan, &inputs, handle, &*allowed));
        ensure!(allowed(), "the access to the core was withdrawn");
        let trust = match (failure(), trust) {
            (Some(why), _) => json!({"not_counted":why}),
            (None, Some(trust)) if !handle.is_cancelled() => trusted(&trust),
            _ => json!({"not_counted":"the search was stopped"}),
        };
        let mut answer = told(&found.suggested, found.checks.as_ref(), &tested.own);
        answer["tapes"] = json!(tasks.len());
        answer["set_note"] = json!(plan.set_note);
        answer["tapes_without_an_answer"] = json!(found.work.failed_deals);
        answer["variants_calculated"] = json!(found.work.variants);
        answer["stopped_early"] = json!(stopped_early);
        answer["counted_in"] = json!(counted_in(self.asked.metric, &self.scope));
        answer["grids"] = (fields.knobs.iter())
            .map(|knob| grid_of(knob, &fields.grids))
            .collect();
        answer["trust"] = trust;
        Ok(answer)
    }

    /// The library, here or on the core, over the runs `load` makes.
    fn backtest<L>(&self, runner: &Option<Arc<Runner>>, load: L) -> TapeBacktest<L>
    where
        L: Fn(&TapeTask) -> Result<TapeRun, Missing> + Sync,
    {
        match (&self.engine, runner) {
            (Engine::Here(library), _) => TapeBacktest::new(*library, load),
            (Engine::Core(..), Some(runner)) => TapeBacktest::by(runner.clone(), load),
            (Engine::Core(..), None) => unreachable!("a core is reached by its runner"),
        }
    }

    /// A task for every piece of the plan.
    fn tasks(&self, plan: &Plan, inputs: &Inputs, tested: &Arc<Tested>) -> Result<Vec<TapeTask>> {
        (plan.pieces.iter())
            .map(|piece| {
                let tape = inputs.tape_of(&piece.tape);
                Ok(TapeTask {
                    key: TapeKey {
                        exchange_key: tape.exchange_key.clone(),
                        market: tape.market.clone(),
                        from_ms: tape.from_ms,
                        to_ms: tape.to_ms,
                    },
                    coin: tape.coin.clone(),
                    trade: piece.trade,
                    strategy: tested.clone(),
                    terms: inputs.terms_on(&tape.coin)?,
                    percent: self.asked.metric == Metric::Percent,
                })
            })
            .collect()
    }

    /// How many of the strategy's own trades on the searched tapes the library repeats under the
    /// settings of their day. A stop of the search ends it, and then it is no count.
    fn trust(
        &self,
        runner: &Option<Arc<Runner>>,
        plan: &Plan,
        inputs: &Inputs,
        handle: &SearchHandle,
        allowed: &(dyn Fn() -> bool + Send + Sync),
    ) -> Trust {
        let id = plan.strategies[0].id as i64;
        let mut seen = HashSet::new();
        let own: Vec<(usize, &Deal)> = (plan.pieces.iter().enumerate())
            .flat_map(|(at, piece)| {
                let tape = inputs.tape_of(&piece.tape);
                (inputs.list.deals_on(tape))
                    .filter(|deal| (deal.strategy_id, deal.core_uid) == (id, self.scope.core))
                    .filter(|deal| piece.trade.0 <= deal.buy_ms && deal.close_ms <= piece.trade.1)
                    .map(move |deal| (at, deal))
                    .collect::<Vec<_>>()
            })
            .filter(|(_, deal)| seen.insert(deal.key()))
            .collect();
        let reader = StrategyValuesReader::new();
        let names: Vec<String> = backtest::field_names_of(self.scope.core, plan.strategies[0].id);
        let values: Vec<HashMap<String, String>> = (own.iter())
            .map(|(_, deal)| {
                let at = reader.values_at(id, Some(deal.core_uid), deal.buy_ms, &names);
                at.unwrap_or_default()
            })
            .collect();
        let on: HashMap<_, _> = own.iter().map(|(at, deal)| (deal.key(), *at)).collect();
        let control = SearchHandle::new();
        let load = |deal: &Deal| {
            let at = on.get(&deal.key()).ok_or(Missing::WholeTape)?;
            if handle.is_cancelled() || !allowed() {
                control.cancel();
                return Err(Missing::WholeTape);
            }
            inputs.deal_run(&self.scope, &plan.pieces[*at], deal)
        };
        let rows: Vec<_> = own.iter().map(|(_, deal)| *deal).zip(&values).collect();
        let all = &inputs.list.deals.deals;
        match (&self.engine, runner) {
            (Engine::Here(library), _) => Backtest::new(*library, all, load).trust(&rows, &control),
            (_, Some(runner)) => Backtest::by(runner.clone(), all, load).trust(&rows, &control),
            (_, None) => Trust::default(),
        }
    }
}

impl Engine {
    /// The core as the calculator of a search; `None` for the library in this process.
    ///
    /// Args:
    ///     failed: Takes why the core can calculate nothing at all, with which `handle` is dropped.
    ///     allowed: Whether the caller may still read; asked while a run is awaited too.
    fn runner(
        &self,
        handle: &SearchHandle,
        failed: &Arc<Mutex<Option<String>>>,
        allowed: &Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> Option<Arc<Runner>> {
        let Self::Core(on, calculator) = self else {
            return None;
        };
        let core = Self::Core(*on, calculator.clone());
        let (handle, failed, allowed) = (handle.clone(), failed.clone(), allowed.clone());
        Some(Arc::new(move |job, go_on| {
            // A first stop leaves the run that is awaited alone: it is one tape, and one refused
            // while the answer is being finished would be counted as a tape without an answer.
            let until = Instant::now() + RUN_MOST;
            let mut wanted =
                || !handle.aborts_trim() && Instant::now() < until && go_on() && allowed();
            let stopped = match core.calculate(job, &mut wanted) {
                Ok(answers) => return Ok(answers),
                Err(stopped) => stopped,
            };
            let why = match stopped {
                Stopped::Tape(text) => {
                    return Err(RunError::Refused(Refusal { code: 0, text }));
                }
                Stopped::Cancelled if Instant::now() >= until => {
                    "the core did not finish one tape in five minutes".to_owned()
                }
                Stopped::Cancelled if !wanted() => return Err(RunError::Cancelled),
                Stopped::Cancelled => "the core ended the calculation by itself".to_owned(),
                Stopped::All(why) => why,
                Stopped::Unknown(why) => too_old(&why),
            };
            *failed.lock().unwrap_or_else(PoisonError::into_inner) = Some(why);
            handle.cancel();
            Err(RunError::Cancelled)
        }))
    }
}

/// The answer to a search that is over.
fn told(found: &Suggested, checks: Option<&Checks>, own: &HashMap<String, String>) -> Value {
    let beside = found
        .candidate
        .as_ref()
        .map(|other| candidate(other, own, "of_tapes"));
    let result = match &found.result {
        Ok(result) => result,
        Err(miss) => {
            return json!({"state":"nothing_found","why":missed(miss, "tapes"),"leaves_trades_open":beside});
        }
    };
    let edges: Vec<&str> = (checks.iter())
        .flat_map(|checks| &checks.neighbours)
        .filter(|field| field.at_edge())
        .map(|field| field.key.as_str())
        .collect();
    json!({
        "state": if result.values.is_empty() { "nothing_better" } else { "found" },
        "values": changed(&result.values, own),
        "train": tally(&result.train),
        "train_as_saved": result.base_train.as_ref().map(tally),
        "holdout": result.holdout.as_ref().map(tally),
        "holdout_as_saved": result.base_holdout.as_ref().map(tally),
        "holdout_loses": result.holdout.is_some().then_some(result.holdout_loses),
        "holdout_open_at_tape_end": result.holdout_open,
        "gain_of_the_best_tape": checks.map(best_share),
        "at_the_edge_of_the_range": edges,
        "seed": result.seed.to_string(),
        "restarts": result.stats.restarts,
        "leaves_trades_open": beside,
        "reading": "train is what the search maximized. holdout is the same values on the later tapes it did not see, beside the strategy as saved on them: holdout_loses true means they are not better there. A trade open at a tape's end is counted closed at its last price. A field at the edge of its range may have a better value past it. Compare on a later period before using the values. Nothing was changed.",
    })
}

/// How much of the gain comes from one tape: an answer that rests on one is luck.
fn best_share(checks: &Checks) -> Value {
    let whole = checks.whole();
    json!({"best":whole.best,"of_total":whole.total})
}

fn trusted(trust: &Trust) -> Value {
    json!({
        "own_trades_judged": trust.judged,
        "entered_alike": trust.entries,
        "closed_alike": trust.exits,
        "could_not_be_run": trust.refused,
        "reading": "How many of the strategy's own trades on these tapes the library repeats under the settings of their day. Few repeated, or none judged, means the figures above say little of live trading.",
    })
}

/// The tool's description and argument schema.
///
/// Args:
///     core: The schema of an identity.
///     select: That of the stretches to run over.
///     set: That of a saved set's id.
///     run: That of a run's handle.
pub(super) fn schema(core: &Value, select: &Value, set: &Value, run: &Value) -> Value {
    let mut all = common_schema();
    let own = json!({"core":core,"strategy_id":core,"select":select,"set":set,"same_tapes_as":run,
        "calculate_on":core});
    for (name, argument) in own.as_object().into_iter().flatten() {
        all[name] = argument.clone();
    }
    all
}

/// The knob of a schema field that a run reads.
fn knob_of(title: &str, field: &SchemaField) -> Option<&'static TickParam> {
    match field_use(title, field) {
        FieldUse::Searched(knob) => Some(knob),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
