//! The backtest for AI clients: saved strategies and variants of them over the host's own recorded
//! tapes, on an account of its own.
//!
//! `backtest_tapes` lists what is recorded, `backtest_run` starts a calculation and
//! answers its handle at once, `backtest_read` tells how far it is and what it found, and
//! `backtest_stop` ends it. `backtest_search` looks for better values of a strategy over the same
//! tapes and is followed as every search is ([`super::searches`]). Nothing of it reaches the market: no order, no strategy and no setting
//! of a core is touched, so read access is what it asks for.
//!
//! Where it is calculated is the host's ([`Calculated`]): the terminal loads Moonbot's library
//! itself, and the station, a static musl binary that cannot, asks a connected core. The request
//! and the reading of the answer are the same bytes either way (`moon_backtest`).
//!
//! One calculation at a time for the whole host, and its runs one after another: the library works
//! on one thread, and what it takes of the machine or of a core stays bounded. The last few runs
//! are kept in memory, for the caller that started them alone.

mod inputs;
mod plan;
mod run;
pub(super) mod sample;
mod search;
mod set;
mod view;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context, Result, ensure};
use moon_backtest::library::{InstallError, Library};
use moon_core::automation::ids;
use moon_core::config::AppConfig;
use moon_core::db::tuner::threshold_search::SearchHandle;
use moon_core::session::SessionManager;
use moon_core::station_api::mcp::Scope;
use serde_json::{Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::{Caller, OwnerReply, Shared, searches, sets, tools::report_read};
use plan::{Ask, Listing};
use run::{Engine, Run};
use search::Search;

pub(super) const TAPES: &str = "backtest_tapes";
pub(super) const RUN: &str = "backtest_run";
pub(super) const READ: &str = "backtest_read";
pub(super) const STOP: &str = "backtest_stop";
pub(super) const SEARCH: &str = "backtest_search";

/// Runs kept to be read, the one under way among them.
const KEPT: usize = 4;

/// Opens the calculator's library, on a worker thread.
pub type OpenLibrary = dyn Fn() -> Result<Library, InstallError> + Send + Sync;

/// Where a host's backtests are calculated.
pub enum Calculated {
    /// In this process, by the installed library.
    Here(Box<OpenLibrary>),
    /// By a connected core.
    ByCore,
}

/// The host's runs.
pub(super) struct Backtests {
    runs: Mutex<VecDeque<Arc<Run>>>,
    /// Held by whatever calculates.
    calculator: Arc<Semaphore>,
}

impl Default for Backtests {
    fn default() -> Self {
        Self {
            runs: Mutex::default(),
            calculator: Arc::new(Semaphore::new(1)),
        }
    }
}

impl Backtests {
    /// The caller's own run by its handle; another's is not told apart from none.
    fn find(&self, who: &Caller, id: &str) -> Result<Arc<Run>> {
        let runs = self.runs.lock().unwrap_or_else(PoisonError::into_inner);
        (runs.iter())
            .find(|run| run.id == id && run.who == who.identity())
            .cloned()
            .context("no such backtest; the last few are kept until the host restarts")
    }

    fn keep(&self, run: Arc<Run>) {
        let mut runs = self.runs.lock().unwrap_or_else(PoisonError::into_inner);
        runs.push_back(run);
        while runs.len() > KEPT {
            runs.pop_front();
        }
    }
}

/// Whether this module answers a tool.
pub(super) fn answers(name: &str) -> bool {
    [TAPES, RUN, READ, STOP, SEARCH].contains(&name)
}

/// Take what a call needs of the sessions, on the thread that owns them, and answer it off that
/// thread.
pub(super) fn request(
    session: &SessionManager,
    cfg: &AppConfig,
    shared: &Arc<Shared>,
    who: &Caller,
    name: &str,
    args: Value,
    runtime: &tokio::runtime::Handle,
) -> Result<OwnerReply> {
    if name == READ || name == STOP {
        let id = args["run"].as_str().context("run must be a string")?;
        let run = shared.backtests.find(who, id)?;
        who.check(shared, Scope::Read, &run.cores)?;
        if name == STOP {
            run.stop();
        }
        let asked: view::Ask = serde_json::from_value(args)?;
        let calculator = shared.backtests.calculator.clone();
        let cores = run.cores.clone();
        let events = asked.is_events();
        let work = move || view::read(&run, &asked, &calculator);
        if events {
            return Ok(report(shared, who, cores, work));
        }
        // Polling and stopping an in-memory run never wait for disk readers.
        let result = runtime.spawn_blocking(work);
        return Ok(OwnerReply::ScopedRead { cores, result });
    }
    let core = ids::parse(&args["core"])?;
    who.check(shared, Scope::Read, &[core])?;
    let server = (cfg.servers.iter())
        .find(|server| server.id == core)
        .context("unknown configured core")?;
    let scope = session.automation_backtest_scope(core, &server.market)?;
    let file = shared.host.tape.clone();
    if name == TAPES {
        let asked: Listing = serde_json::from_value(args)?;
        return Ok(report(shared, who, vec![core], move || {
            plan::list(&file, &scope, &asked)
        }));
    }
    if !args["set"].is_null() {
        sets::shelf(shared)?;
    }
    if name == SEARCH {
        let asked: search::Ask = serde_json::from_value(args)?;
        let schema = (session.store().core(core))
            .and_then(|core| core.schema.clone())
            .context("the core has not sent its strategy schema yet; retry shortly")?;
        let means = Means::of(
            session,
            shared,
            who,
            &scope,
            &asked.calculate_on,
            &asked.same_tapes_as,
        )?;
        let Means {
            engine,
            before,
            peers,
            calculator,
            cores,
        } = means;
        let (weak, reader, needed) = (Arc::downgrade(shared), who.clone(), cores.clone());
        let work = move |handle: &SearchHandle| {
            // The library is a file: it is opened on the search's own thread.
            let host = weak.upgrade().context("the service is closing")?;
            let engine = engine.open(&host)?;
            drop(host);
            let search = Search {
                asked,
                file,
                scope,
                peers,
                before,
                schema,
                engine,
                who: reader,
                cores: needed,
                shared: weak,
            };
            search.run(handle)
        };
        let begun = searches::start(shared, who, SEARCH, cores.clone(), calculator, work)?;
        return Ok(OwnerReply::ScopedValue {
            cores,
            value: begun,
        });
    }
    let asked: Ask = serde_json::from_value(args)?;
    let means = Means::of(
        session,
        shared,
        who,
        &scope,
        &asked.calculate_on,
        &asked.same_tapes_as,
    )?;
    let Means {
        engine,
        before,
        peers,
        calculator,
        cores,
    } = means;
    let (runner, shared_by_run) = (who.clone(), Arc::downgrade(shared));
    let host = shared.clone();
    Ok(report(shared, who, cores.clone(), move || {
        let klines = (host.host.candles)();
        let laid = (asked.set)
            .map(|set| set::lay(&file, &scope, set, &peers, klines.as_ref()))
            .transpose()?;
        let before = before.as_deref().map(|run| &run.plan);
        let plan = plan::make(&file, &scope, &asked, before, laid)?;
        let engine = engine.open(&host)?;
        let run = Arc::new(Run::new(runner.identity(), cores, plan, scope, engine)?);
        let ground = inputs::Ground::new(file, peers, klines);
        host.backtests.keep(run.clone());
        run::start(run.clone(), ground, calculator, runner, shared_by_run)?;
        Ok(view::started(&run))
    }))
}

/// Who calculates, before the library is opened: that reads a file.
enum Chosen {
    Here,
    Core(u64, moon_core::automation::backtest::Calculator),
}

impl Chosen {
    fn open(self, shared: &Shared) -> Result<Engine> {
        match (self, &shared.host.backtest) {
            (Self::Core(on, core), _) => Ok(Engine::Core(on, core)),
            (Self::Here, Calculated::Here(open)) => {
                let library = open().map_err(|cause| no_library(&cause))?;
                Ok(Engine::Here(library))
            }
            (Self::Here, Calculated::ByCore) => unreachable!("a core was taken for it"),
        }
    }
}

/// What a calculation takes of the host and of the sessions, whatever it is of.
struct Means {
    engine: Chosen,
    /// The run whose tapes are asked for again.
    before: Option<Arc<Run>>,
    /// The cores whose trades may be read, all of one exchange.
    peers: Vec<u64>,
    /// Held for as long as it calculates.
    calculator: OwnedSemaphorePermit,
    /// The cores a reader of the answer needs: the strategies' own first.
    cores: Vec<u64>,
}

impl Means {
    /// Take them, on the thread that owns the sessions.
    fn of(
        session: &SessionManager,
        shared: &Shared,
        who: &Caller,
        scope: &moon_core::automation::backtest::Scope,
        calculate_on: &Option<Value>,
        same_tapes_as: &Option<String>,
    ) -> Result<Self> {
        let calculated_on = calculate_on.as_ref().map(ids::parse).transpose()?;
        let engine = match (&shared.host.backtest, calculated_on) {
            (Calculated::Here(_), None) => Chosen::Here,
            (Calculated::Here(_), Some(_)) => {
                anyhow::bail!("this host calculates by itself; omit calculate_on")
            }
            (Calculated::ByCore, on) => {
                let on = on.unwrap_or(scope.core);
                who.check(shared, Scope::Read, &[on])?;
                Chosen::Core(on, session.automation_calculator(on)?)
            }
        };
        let before = (same_tapes_as.as_deref())
            .map(|id| shared.backtests.find(who, id))
            .transpose()?;
        if let Some(before) = &before {
            let earlier = (&before.scope.exchange_key, &before.scope.currency);
            ensure!(
                earlier == (&scope.exchange_key, &scope.currency),
                "the tapes of that run are of another exchange or currency than this core's"
            );
        }
        let readable: Vec<u64> = (who.access(shared, Scope::Read, &[])?.iter())
            .map(|access| access.core)
            .collect();
        let peers = session.automation_backtest_peers(scope, &readable);
        let calculator = shared.backtests.calculator.clone().try_acquire_owned();
        let calculator = calculator.map_err(|_| {
            anyhow::anyhow!(
                "another backtest or backtest_search is being calculated; read or stop it, or retry later"
            )
        })?;
        let cores = match &engine {
            Chosen::Here => vec![scope.core],
            Chosen::Core(on, _) => vec![scope.core, *on],
        };
        Ok(Self {
            engine,
            before,
            peers,
            calculator,
            cores,
        })
    }
}

/// What to do about a library that is not there, in words for the user.
fn no_library(cause: &InstallError) -> anyhow::Error {
    match cause {
        InstallError::NotInstalled => anyhow::anyhow!(
            "the backtest library is not installed. MoonTerminal downloads it when the user opens \
             Analytics, the strategy tuner, page Backtest; if that download fails, the page has a \
             button to try again"
        ),
        cause => anyhow::anyhow!("the backtest library did not load: {cause}"),
    }
}

/// Defer admission to the same reader pool as ordinary reports.
fn report(
    shared: &Arc<Shared>,
    who: &Caller,
    cores: Vec<u64>,
    work: impl FnOnce() -> Result<Value> + Send + 'static,
) -> OwnerReply {
    let (shared, who) = (shared.clone(), who.clone());
    OwnerReply::Report(Box::pin(async move {
        report_read(&shared, &who, &cores, work).await
    }))
}

/// The tools' descriptions and argument schemas.
///
/// Args:
///     core: The schema of a core's identity.
///     offset: That of a page's start.
pub(super) fn schemas(
    core: &Value,
    offset: &Value,
) -> [(&'static str, &'static str, Value, &'static [&'static str]); 5] {
    let ms = json!({"type":"integer","minimum":0,"maximum":9007199254740991_i64});
    let market = json!({"type":"string","minLength":1,"maxLength":128});
    let run = json!({"type":"string","pattern":"^[A-Za-z0-9_-]{16}$"});
    let set = sets::id_schema();
    let place = json!({"type":"integer","minimum":0,"maximum":9999});
    let limit = json!({"type":"integer","minimum":1,"maximum":view::MAX_ROWS});
    let select = json!({"type":"array","minItems":1,"maxItems":100,"items":{"type":"object",
        "properties":{"market":market,"from_ms":ms,"to_ms":ms},
        "required":["from_ms","to_ms"],"additionalProperties":false}});
    let changes = json!({"type":"array","minItems":1,"maxItems":plan::MAX_STRATEGIES,"items":{"type":"object",
        "properties":{"strategy_id":core,"fields":{"type":"object","minProperties":1,"maxProperties":64,
            "additionalProperties":{"type":["string","number","boolean"]}}},
        "required":["strategy_id","fields"],"additionalProperties":false}});
    let variants = json!({"type":"array","maxItems":plan::MAX_VARIANTS,"items":{"type":"object",
        "properties":{"name":{"type":"string","minLength":1,"maxLength":64},"changes":changes},
        "required":["name","changes"],"additionalProperties":false}});
    [
        (
            TAPES,
            "List the recorded market tapes a backtest can run over: unbroken stretches of the exchange's trades this host keeps for the core's exchange, latest first, with inclusive UTC bounds. The host records around the user's own trades, about ten minutes on each side, so this is not a continuous history. Markets quoted in another currency than the core trades in are left out. Narrow by market and period, and follow next_offset. total_minutes covers every match.",
            json!({"core":core,"market":market,"from_ms":ms,"to_ms":ms,"offset":offset,"limit":limit}),
            &["core"],
        ),
        (
            RUN,
            "Calculate saved strategies over recorded tapes with Moonbot's own MoonBacktest on a virtual account. Sends no orders and changes no strategy or core. Choose 1-20 strategies of one core: they share the account and trigger keys on each tape, so test one alone by naming it alone. Choose tapes by select (each entry takes every recorded stretch of its market, or of all markets, inside inclusive UTC bounds, up to 1000 in all), by set, a saved set of MoonTerminal's Backtest page (see backtest_sets; select then narrows it), or by same_tapes_as, the run whose tapes to repeat on. The strategies as saved are always variant 0; variants add changed fields by exact strategy_schema names, booleans as true/false. Each tape starts a fresh account with balance (default 1000000, more than strategies ask for). Missing five-minute candles are fetched from the exchange first. Returns a run handle at once; poll backtest_read. One calculation runs at a time. On MoonStation a connected core with MoonBacktest calculates, by default the strategies' own; calculate_on names another, for example one that does not trade. Elsewhere omit calculate_on.",
            json!({"core":core,"strategies":{"type":"array","minItems":1,"maxItems":plan::MAX_STRATEGIES,"uniqueItems":true,"items":core},
                "select":select,"set":set,"same_tapes_as":run,"variants":variants,
                "balance":{"type":"number","exclusiveMinimum":0,"maximum":1e12},"calculate_on":core}),
            &["core", "strategies"],
        ),
        (
            READ,
            "Read a backtest. view=summary (default) gives state, progress and, per variant, closed deals, wins, net result after fees, drawdown and positions left open, with the library's notes and the reasons tapes failed; it can be read while the run goes on, and figures then cover the tapes done. view=tapes gives each tape's result per variant. view=deals lists a variant's deals; qty is in coins, or in contracts on coin-settled markets. entry_snapshot=true adds to each deal the market its entry filters saw, at most 100 rows a page: the columns are named as the entry fields of the report tools. Figures over the last hours and day rest on candles and agree with the reports; those over minutes and seconds (d15m, d5m, d1m, da1m, d5s, vd1m, bvsvratio) are counted from the tape alone and are not comparable for an entry soon after its start. Zero can also mean the run had no such data, as with the mark price or what the notes name; lag_tp_ms is from the last entry fill to the first take on the exchange, 0 when not measured. Null means an older MoonBacktest that cannot tell it. view=events recalculates one tape and variant and lists its signals, orders, moves, fills and stops in time order. Read the notes: a skipped field name or missing data changes the result. Compare variants on many tapes and on a later period before recommending one: settings fitted to few deals rarely hold, and a result says nothing certain about future trading. The order book is modelled from trades and liquidation is not modelled.",
            json!({"run":run,"view":{"enum":["summary","tapes","deals","events"]},"variant":place,"tape":place,"offset":offset,"limit":limit,"entry_snapshot":{"type":"boolean"}}),
            &["run"],
        ),
        (
            STOP,
            "Stop a backtest under way. What it has calculated can still be read.",
            json!({"run":run}),
            &["run"],
        ),
        (
            SEARCH,
            "Search better values for up to 24 fields of one saved strategy over recorded tapes, as the terminal's Backtest page does with Pick. It calculates hundreds to thousands of variants with MoonBacktest and answers a handle at once: poll search_read, end it with search_stop. Choose the tapes as for backtest_run, by select, set or same_tapes_as; at least twenty are needed. Name fields by exact strategy_schema names. A number is searched over the range the live strategies of its kind hold unless from, to and step say another; switches and choices take no range. steps (default 20) is how many values a range is cut into. The later tapes, holdout_pct of them (default 30), are held back to check the answer. metric counts results in money (default) or percent. restarts (default 20) and passes (default 16) set how hard it looks. The answer has the values beside the saved ones, train and holdout against the strategy as saved, and trust: how many of the strategy's own trades on these tapes the library repeats. It changes no strategy. It takes the calculator of backtest_run, so neither starts while the other goes. On MoonStation a core calculates one tape at a time and gets each tape sent again for every batch: start with few fields and tapes.",
            search::schema(core, &select, &set, &run),
            &["core", "strategy_id", "fields"],
        ),
    ]
}

/// Refuse an argument that is not there, where the schema cannot say it.
fn needed<T>(value: Option<T>, what: &str) -> Result<T> {
    value.with_context(|| format!("supply {what}"))
}

/// Ordered inclusive bounds.
fn ordered(from_ms: i64, to_ms: i64) -> Result<()> {
    ensure!(from_ms < to_ms, "from_ms must be before to_ms");
    Ok(())
}

#[cfg(test)]
mod tests;
