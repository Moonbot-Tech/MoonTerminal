//! `entry_exit_search`: the Entry/Exit page's search for AI clients. The strategy's own closed
//! trades are replayed on the prints the host keeps around them, by the terminal's model of an
//! order; MoonBacktest is not asked.
//!
//! It is followed as every search is ([`super::searches`]) and shares the place of the searches over
//! trades: one of them goes at a time.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use moon_core::automation::backtest::{Scope, strategies};
use moon_core::automation::entry_exit::{Rules, Sample, Wanted, sample};
use moon_core::automation::ids;
use moon_core::config::AppConfig;
use moon_core::db::tuner::threshold_search::SearchHandle;
use moon_core::db::tuner::ticks::params::{ParamGroup, params_for};
use moon_core::db::tuner::ticks::search::{
    DEFAULT_MAX_PASSES, DEFAULT_RESTARTS, DEFAULT_WORSE_PCT, RiskLimits, SearchMiss, SearchParams,
    SearchResult, Suggested, sample_floor, suggest_with_candidate, train_len,
};
use moon_core::db::tuner::ticks::{TICK_PARAMS, TickParam, entry_model_for};
use moon_core::feed::types::{SchemaField, StrategySchemaModel};
use moon_core::market::kline_cache::KlineCache;
use moon_core::market::trade_replay::trade_cache::TapeFile;
use moon_core::session::SessionManager;
use moon_core::station_api::mcp::Scope as Right;
use serde::Deserialize;
use serde_json::{Value, json};

use super::searches::fields::{
    Field, Fields, Metric, candidate, changed, common_schema, counted_in, default_holdout,
    fields_of, grid_of, missed, seed_of, tally,
};
use super::{Caller, OwnerReply, Shared, searches};

pub(super) const SEARCH: &str = "entry_exit_search";

/// The arguments.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    core: Value,
    strategy_id: Value,
    from_ms: i64,
    to_ms: i64,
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
    #[serde(default)]
    allow_closer: bool,
    drawdown_worse_pct: Option<f64>,
    winrate_worse_pct: Option<f64>,
    #[serde(default)]
    include_emulator: bool,
}

/// Everything a search takes with it off the owner's thread.
struct Search {
    asked: Ask,
    strategy: u64,
    seed: Option<u64>,
    file: PathBuf,
    scope: Scope,
    /// The core's quote setting, for the names of its markets.
    quote: String,
    schema: StrategySchemaModel,
    rules: Rules,
}

/// Whether this module answers a tool.
pub(super) fn answers(name: &str) -> bool {
    name == SEARCH
}

/// Take what the search needs of the sessions, on the thread that owns them, and begin it.
pub(super) fn request(
    session: &SessionManager,
    cfg: &AppConfig,
    shared: &Arc<Shared>,
    who: &Caller,
    args: Value,
) -> Result<OwnerReply> {
    let asked: Ask = serde_json::from_value(args)?;
    let core = ids::parse(&asked.core)?;
    who.check(shared, Right::Read, &[core])?;
    let server = (cfg.servers.iter())
        .find(|server| server.id == core)
        .context("unknown configured core")?;
    ensure!(asked.from_ms < asked.to_ms, "from_ms must be before to_ms");
    let search = Search {
        strategy: ids::parse(&asked.strategy_id)?,
        seed: seed_of(asked.seed.as_deref())?,
        file: shared.host.tape.clone(),
        scope: session.automation_backtest_scope(core, &server.market)?,
        quote: server.market.clone(),
        schema: (session.store().core(core))
            .and_then(|core| core.schema.clone())
            .context("the core has not sent its strategy schema yet; retry shortly")?,
        rules: (shared.host.replay)(),
        asked,
    };
    let leave = shared.searches.over_trades()?;
    let cores = vec![core];
    let host = Arc::downgrade(shared);
    let work = move |handle: &SearchHandle| {
        // The candle store is a file: it is opened on the search's own thread.
        let klines = (host
            .upgrade()
            .context("the service is closing")?
            .host
            .candles)();
        search.run(klines.as_ref(), handle)
    };
    let value = searches::start(shared, who, SEARCH, cores.clone(), leave, work)?;
    Ok(OwnerReply::ScopedValue { cores, value })
}

impl Search {
    /// Search to the end or to a stop. Blocks.
    fn run(self, klines: Option<&KlineCache>, handle: &SearchHandle) -> Result<Value> {
        let market_of = |file: &TapeFile, coin: &str| self.scope.market_of(file, &self.quote, coin);
        self.run_with(klines, &market_of, handle)
    }

    /// The search, the market of a coin told by `market_of`.
    fn run_with(
        &self,
        klines: Option<&KlineCache>,
        market_of: &dyn Fn(&TapeFile, &str) -> Option<String>,
        handle: &SearchHandle,
    ) -> Result<Value> {
        let asked = &self.asked;
        let (head, own) = (strategies(self.scope.core, &[self.strategy])?.into_iter())
            .next()
            .context("the strategy is not known")?;
        let kind = head.kind;
        let fields = self.fields(&kind, &own)?;
        let own = Arc::new(own);
        let read = sample(
            &self.file,
            &self.scope,
            klines,
            &self.rules,
            &Wanted {
                strategy: self.strategy,
                period: (asked.from_ms.div_euclid(1000), asked.to_ms.div_euclid(1000)),
                percent: asked.metric == Metric::Percent,
                include_emulator: asked.include_emulator,
                fields: &fields.knobs,
                own: own.clone(),
                defaults: &fields.defaults,
            },
            market_of,
            &|| !handle.is_cancelled(),
        );
        if handle.is_cancelled() {
            return Ok(json!({"state":"stopped_before_an_answer"}));
        }
        let read = read?;
        let mut answer = match self.search(&read, &fields, &kind, handle)? {
            Ok(found) => told(&found, &own, read.deals.len(), handle),
            Err(why) => json!({"state":"nothing_found","why":why}),
        };
        answer["counted_in"] = json!(counted_in(asked.metric, &self.scope));
        answer["trades"] = json!({
            "closed":read.trades,"searched":read.deals.len(),"left_out":read.left_out,
            "without_order_lines":read.without_order_lines,
        });
        answer["model_repeats"] = json!(read.repeated);
        answer["entry_from_the_model"] = json!(entry_model_for(&kind));
        answer["grids"] = (fields.knobs.iter())
            .map(|knob| grid_of(knob, &fields.grids))
            .collect();
        answer["stopped_early"] = json!(handle.abandoned());
        Ok(answer)
    }

    /// Run the page's search over the sample; `Err` inside for a sample there is nothing to learn on.
    fn search(
        &self,
        read: &Sample,
        fields: &Fields,
        kind: &str,
        handle: &SearchHandle,
    ) -> Result<std::result::Result<Suggested, String>> {
        let asked = &self.asked;
        if let Err(miss) = sample_floor(read.deals.len()) {
            return Ok(Err(missed(&miss, "trades with a usable tape")));
        }
        let closes: Vec<i64> = read.deals.iter().map(|deal| deal.deal.close_ms).collect();
        let train_frac = 1.0 - f64::from(asked.holdout_pct) / 100.0;
        let train = train_len(&closes, train_frac);
        ensure!(
            asked.min_trades.is_none_or(|n| n as usize <= train),
            "min_trades is above the {train} trades the search learns on"
        );
        let held = HashMap::new();
        let moves = |group| fields.knobs.iter().any(|knob| knob.group == group);
        let params = SearchParams {
            held: &held,
            defaults: &fields.defaults,
            kind,
            vary_entry: moves(ParamGroup::Entry),
            vary_exit: moves(ParamGroup::Exit),
            locked: &fields.locked,
            grids: &fields.grids,
            restarts: asked.restarts.unwrap_or(DEFAULT_RESTARTS),
            min_n: asked.min_trades.map(i64::from),
            seed: self.seed,
            train_frac,
            max_passes: asked.passes.unwrap_or(DEFAULT_MAX_PASSES),
            model: self.rules.model,
            keep_corridor: !asked.allow_closer,
            risk: RiskLimits {
                drawdown_pct: Some(asked.drawdown_worse_pct.unwrap_or(DEFAULT_WORSE_PCT)),
                winrate_pct: Some(asked.winrate_worse_pct.unwrap_or(DEFAULT_WORSE_PCT)),
            },
            screen_entry: true,
        };
        let found = suggest_with_candidate(&read.deals, &params, handle);
        Ok(Ok(found.over_floor(read.deals.len())))
    }

    /// The fields asked for with their candidate values. A search holds every other field of the
    /// model, one the schema does not name too.
    fn fields(&self, kind: &str, own: &HashMap<String, String>) -> Result<Fields> {
        let method = self.rules.model.entry_method;
        let knob_of = |_: &str, field: &SchemaField| knob_of(kind, field);
        let asked = &self.asked;
        // Told apart from a field that moves nothing: the model leaves the entry of other kinds out.
        let of_entry = |field: &&Field| {
            let mut entry = TICK_PARAMS
                .iter()
                .filter(|knob| knob.group == ParamGroup::Entry);
            entry.any(|knob| knob.key.eq_ignore_ascii_case(&field.name))
        };
        if let Some(field) = (asked.fields.iter().find(of_entry)).filter(|_| !entry_model_for(kind))
        {
            bail!(
                "{}: the model has no entry of {kind}, only of MoonShot; name exit fields, or use backtest_search",
                field.name
            );
        }
        let mut fields = fields_of(&asked.fields, asked.steps, &self.schema, kind, own, knob_of)?;
        for knob in &fields.knobs {
            ensure!(
                method.reads(knob.key),
                "{} is not read by the entry method set on the Entry/Exit page",
                knob.key
            );
        }
        let searched: HashSet<&str> = fields.knobs.iter().map(|knob| knob.key).collect();
        fields.locked = (TICK_PARAMS.iter())
            .filter(|knob| !searched.contains(knob.key))
            .map(|knob| knob.key.to_owned())
            .collect();
        Ok(fields)
    }
}

/// The knob of the model a schema field of a kind is, where it has one.
fn knob_of(kind: &str, field: &SchemaField) -> Option<&'static TickParam> {
    [ParamGroup::Entry, ParamGroup::Exit]
        .into_iter()
        .flat_map(|group| params_for(group, kind))
        .find(|knob| knob.key.eq_ignore_ascii_case(&field.name))
}

/// The answer to a search that is over.
///
/// Args:
///     searched: The trades it was given.
fn told(
    found: &Suggested,
    own: &HashMap<String, String>,
    searched: usize,
    handle: &SearchHandle,
) -> Value {
    let beside = (found.candidate.as_ref()).map(|other| candidate(other, own, "of_trades"));
    let cut = |left: usize, why: String| {
        let cut = searched.saturating_sub(left);
        json!({"state":"nothing_found","why":format!(
            "{why}. {cut} of the {searched} were cut first: replayed under the saved settings they stay open at the end of their tape, or their entry stands closer to the price than the trade's own did"
        )})
    };
    match &found.result {
        Ok(result) => answered(result, own, beside),
        Err(miss @ SearchMiss::TooFew { n }) => cut(*n, missed(miss, "trades")),
        // Nobody stopped it: every trade was cut, and nothing was left to search.
        Err(SearchMiss::Nothing) if !handle.is_cancelled() => {
            cut(0, "no trade was left to search on".to_owned())
        }
        Err(miss) => json!({"state":"nothing_found","why":missed(miss, "trades"),
            "leaves_trades_open":beside}),
    }
}

/// The values found and what they are held against.
fn answered(result: &SearchResult, own: &HashMap<String, String>, beside: Option<Value>) -> Value {
    json!({
        "state": if result.values.is_empty() { "nothing_better" } else { "found" },
        "values": changed(&result.values, own),
        "train": tally(&result.train),
        "train_as_saved": result.base_train.as_ref().map(tally),
        "train_fact": tally(&result.fact_train),
        "holdout": result.holdout.as_ref().map(tally),
        "holdout_as_saved": result.base_holdout.as_ref().map(tally),
        "holdout_fact": result.fact_holdout.as_ref().map(tally),
        "holdout_loses": result.holdout.is_some().then_some(result.holdout_loses),
        "holdout_open_at_tape_end": result.holdout_open,
        "saved_settings_replayed": result.base_known(),
        "left_out_of_the_search": {"left_open_as_saved":result.stats.left_open,
            "closer_than_the_trade_as_saved":result.stats.nearer_corridor,
            "beside_the_holdout":result.purged},
        "seed": result.seed.to_string(),
        "restarts": result.stats.restarts,
        "leaves_trades_open": beside,
        "reading": "train is what the search maximized. holdout is the same values on the later trades it did not see. Compare each with its as_saved, the strategy's present settings replayed by the same model: the model's own error is then on both sides. fact is what the trades really made. When saved_settings_replayed is false, holdout_loses was judged against fact: it can speak against the values, not for them. An entry closer to the price than the trades had is underestimated, for the report holds no spike the real order never reached. Few trades repeated in model_repeats means the figures say little. without_order_lines is how many searched trades the archive has no order lines of: the model then guesses where their orders stood. Nothing was changed.",
    })
}

/// The tool's description and arguments.
///
/// Args:
///     core: The schema of an identity.
pub(super) fn schema(core: &Value) -> (&'static str, &'static str, Value, &'static [&'static str]) {
    let ms = json!({"type":"integer","minimum":0,"maximum":9007199254740991_i64});
    let worse = json!({"type":"number","minimum":0,"maximum":100_000});
    let mut arguments = common_schema();
    let own = json!({"core":core,"strategy_id":core,"from_ms":ms,"to_ms":ms,
        "allow_closer":{"type":"boolean"},"drawdown_worse_pct":worse,"winrate_worse_pct":worse,
        "include_emulator":{"type":"boolean"}});
    for (name, argument) in own.as_object().into_iter().flatten() {
        arguments[name] = argument.clone();
    }
    (
        SEARCH,
        "Search better entry and exit values for up to 24 fields of one saved strategy over its own closed trades, as MoonTerminal's Entry/Exit page does: each trade is replayed on the recorded prints around it with other settings. This is the terminal's model of an order, not MoonBacktest; backtest_search runs the whole strategy over tapes instead. Only MoonShot has an entry model; other kinds keep the entry of the report and take exit fields alone. Name core, strategy_id, a period of closes in UTC ms, and fields by exact strategy_schema names. A number is searched over the range the live strategies of its kind hold unless from, to and step say another; switches and choices take no range. The numbers inside SellByCustomEMA are not searched. Trades without recorded prints, or that the model does not repeat under the settings of their day, are not searched on: the answer counts them by reason. At least twenty must remain. Nothing is downloaded. The later trades, holdout_pct of them (default 30), are held back to check the answer. By default no entry nearer the price than a trade's own is proposed: a deeper order is judged by the tape, a closer one is underestimated, because spikes the real order never reached are not in the report. allow_closer=true lifts that. drawdown_worse_pct and winrate_worse_pct say how much worse than the real trades the answer may be there. metric counts results in money (default) or percent. restarts (default 20) and passes (default 16) set how hard it looks. Answers a handle at once: poll search_read, end it with search_stop. One search over trades goes at a time on this host. It changes no strategy.",
        arguments,
        &["core", "strategy_id", "from_ms", "to_ms", "fields"],
    )
}

#[cfg(test)]
mod tests;
