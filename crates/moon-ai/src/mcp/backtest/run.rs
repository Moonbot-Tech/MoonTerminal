//! One backtest under way, and what it has found so far.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, TryLockError, Weak};

use anyhow::Result;
use moon_backtest::library::Library;
use moon_backtest::pool::{Answers, Job};
use moon_backtest::remote;
use moon_backtest::reply::{EntrySnapshot, ExitReason, Report, RunDeal};
use moon_backtest::session::{History, RunError, Session};
use moon_backtest::tuner::tapes::trade_of;
use moon_core::automation::backtest::{Calculator, Fault, Scope};
use moon_core::station_api::mcp::Scope as Right;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::super::{ActionIdentity, Caller, Shared, auth};
use super::inputs::{Ground, Inputs, Made};
use super::plan::Plan;

/// What calculates.
pub(super) enum Engine {
    /// The library in this process.
    Here(Library),
    /// The connected core of this ID.
    Core(u64, Calculator),
}

/// Why a tape has no answer.
#[derive(Debug, PartialEq)]
pub(super) enum Stopped {
    /// The tape alone: the next may be calculated.
    Tape(String),
    /// Nothing more can be.
    All(String),
    /// The library there does not know something the run asks of it.
    Unknown(String),
    Cancelled,
}

impl Engine {
    /// Calculate one job. Blocks.
    pub(super) fn calculate(
        &self,
        job: &Job,
        go_on: &mut dyn FnMut() -> bool,
    ) -> Result<Answers, Stopped> {
        match self {
            Self::Here(library) => {
                let variants: Vec<_> = job.variants.iter().collect();
                let rows = History::Sources(&job.sources);
                let mut library = Session::new(*library);
                let answers = library.run_batch(rows, &job.setup, &variants, &mut |_| go_on());
                answers.map_err(|cause| match cause {
                    RunError::Cancelled => Stopped::Cancelled,
                    cause => refused(cause.to_string()),
                })
            }
            Self::Core(_, calculator) => {
                let unwritten = |cause: &dyn std::fmt::Display| Stopped::Tape(cause.to_string());
                let conditions = remote::conditions(job).map_err(|cause| unwritten(&cause))?;
                let sources: Vec<_> = job.sources.iter().map(|source| source.wire()).collect();
                let answer = calculator.run(&sources, &conditions, go_on);
                let answer = answer.map_err(|fault| match fault {
                    Fault::Refused(text) => refused(text),
                    Fault::Unavailable(text) => Stopped::All(text),
                    Fault::Cancelled => Stopped::Cancelled,
                })?;
                remote::answers(job, &answer).map_err(|cause| unwritten(&cause))
            }
        }
    }
}

/// The library's refusal of a tape. One that does not know what every run asks of it refuses them
/// all.
fn refused(text: String) -> Stopped {
    if text.contains("Unsupported run flags") {
        Stopped::Unknown(text)
    } else {
        Stopped::Tape(text)
    }
}

/// Why nothing can be calculated by a library that lacks even what no run goes without.
pub(super) fn too_old(text: &str) -> String {
    format!(
        "MoonBacktest there is older than build 20261224191211, which this needs; it is \
         replaced by itself after a restart of the program that holds it. {text}"
    )
}

/// Told of every tape calculated without the market at the entries.
pub(super) const NO_SNAPSHOTS: &str = "MoonBacktest there is too old to tell the market at the \
     entries: these deals have no entry snapshot";

/// A deal of a run as it is kept, counted as a real one is in the reports.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Deal {
    /// The strategy, by its place in the plan.
    pub(super) strategy: usize,
    pub(super) short: bool,
    pub(super) closed: bool,
    pub(super) entry_ms: f64,
    pub(super) entry_price: f64,
    pub(super) exit: Option<(f64, f64)>,
    pub(super) reason: Option<ExitReason>,
    pub(super) qty: f64,
    pub(super) fees: f64,
    /// The result after fees; of one left open, with its rest at the last price.
    pub(super) net: f64,
    /// The same in per cent of what the core books as spent on the position.
    pub(super) percent: f64,
    /// The market at the entry; `None` from a library that cannot tell it.
    pub(super) snapshot: Option<EntrySnapshot>,
}

impl Deal {
    /// The deals of a report in the order they were entered, each counted as the Backtest page
    /// counts it ([`trade_of`]).
    fn all(report: &Report, made: &Made) -> Vec<Self> {
        let one = |deal: &RunDeal| {
            let trade = trade_of(&made.terms, report, deal, made.contract)?;
            let worth = deal.entered_qty * made.contract.unwrap_or(deal.entry_price);
            Some(Self {
                // The library numbers the strategies of a text from one.
                strategy: usize::try_from(deal.strategy_id).ok()?.checked_sub(1)?,
                short: deal.short,
                closed: deal.closed,
                entry_ms: deal.entry_at.ms(),
                entry_price: deal.entry_price,
                exit: deal.exit.map(|exit| (exit.at.ms(), exit.price)),
                reason: trade.reason,
                qty: deal.entered_qty,
                fees: made.terms.cost * worth,
                net: trade.money,
                percent: trade.percent,
                snapshot: deal.snapshot.clone(),
            })
        };
        let mut deals: Vec<Self> = report.deals.iter().filter_map(one).collect();
        deals.sort_by(|a, b| a.entry_ms.total_cmp(&b.entry_ms));
        deals
    }
}

/// What a variant did on a tape, or why that is not known.
pub(super) type Cell = Result<Vec<Deal>, String>;

/// Where a run stands.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Stage {
    /// Candles are asked of the exchange, and the trades are read.
    Preparing,
    Calculating,
    Finished,
    Stopped,
    Failed(String),
}

/// What a run has found.
pub(super) struct Found {
    pub(super) stage: Stage,
    /// Of the tapes done, in the plan's order, a cell for each variant.
    pub(super) tapes: Vec<Vec<Cell>>,
    /// What there is to know of the runs, by how many tapes it was said of.
    pub(super) notes: BTreeMap<String, usize>,
}

/// One tape and variant calculated again with its events.
pub(super) struct Picture {
    of: (usize, usize),
    pub(super) report: Report,
    pub(super) deals: Vec<Deal>,
}

/// One backtest.
pub(super) struct Run {
    pub(super) id: String,
    pub(super) who: ActionIdentity,
    /// The cores a reader needs: the strategies' own first.
    pub(super) cores: Vec<u64>,
    pub(super) plan: Plan,
    pub(super) scope: Scope,
    pub(super) engine: Engine,
    /// There from the moment the tapes are calculated.
    pub(super) inputs: OnceLock<Inputs>,
    /// The one asked for last.
    pictured: Mutex<Option<Arc<Picture>>>,
    stop: AtomicBool,
    /// Whether the library there tells the market at the entries, as far as is known.
    tells_snapshots: AtomicBool,
    found: Mutex<Found>,
}

impl Run {
    pub(super) fn new(
        who: ActionIdentity,
        cores: Vec<u64>,
        plan: Plan,
        scope: Scope,
        engine: Engine,
    ) -> Result<Self> {
        Ok(Self {
            id: auth::random()?.chars().take(16).collect(),
            who,
            cores,
            plan,
            scope,
            engine,
            inputs: OnceLock::new(),
            pictured: Mutex::default(),
            stop: AtomicBool::new(false),
            tells_snapshots: AtomicBool::new(true),
            found: Mutex::new(Found {
                stage: Stage::Preparing,
                tapes: Vec::new(),
                notes: BTreeMap::new(),
            }),
        })
    }

    /// Ask it to end.
    pub(super) fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub(super) fn found(&self) -> MutexGuard<'_, Found> {
        self.found.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Calculate every tape, one after another.
    fn calculate(&self, ground: Ground, allowed: &dyn Fn() -> bool) -> Stage {
        let wanted = || !self.stop.load(Ordering::Relaxed);
        ground.fetch_candles(&self.scope, &self.plan, &wanted);
        let inputs = match ground.read(&self.scope, &self.plan) {
            Ok(inputs) => self.inputs.get_or_init(|| inputs),
            Err(cause) => return Stage::Failed(format!("{cause:#}")),
        };
        self.found().stage = Stage::Calculating;
        for at in 0..self.plan.pieces.len() {
            if !wanted() || !allowed() {
                return Stage::Stopped;
            }
            let (cells, notes) = match self.tape(inputs, at, &mut || wanted()) {
                Ok(done) => done,
                Err(Stopped::Tape(why)) => (vec![Err(why); self.plan.names.len()], Vec::new()),
                Err(Stopped::All(why)) => return Stage::Failed(why),
                Err(Stopped::Unknown(why)) => return Stage::Failed(too_old(&why)),
                Err(Stopped::Cancelled) => return Stage::Stopped,
            };
            let mut found = self.found();
            found.tapes.push(cells);
            for note in notes {
                *found.notes.entry(note).or_default() += 1;
            }
        }
        Stage::Finished
    }

    /// The whole of [`start`] on the calling thread, for a caller nobody can take access from.
    #[cfg(test)]
    pub(super) fn calculate_here(&self, ground: Ground) {
        let stage = self.calculate(ground, &|| true);
        self.found().stage = stage;
    }

    /// Calculate one tape for every variant, and say what there is to know of it, each thing once.
    fn tape(
        &self,
        inputs: &Inputs,
        at: usize,
        go_on: &mut dyn FnMut() -> bool,
    ) -> Result<(Vec<Cell>, Vec<String>), Stopped> {
        let made = inputs.make(&self.scope, &self.plan, at);
        let mut made = made.map_err(|missing| Stopped::Tape(missing.to_string()))?;
        let answers = with_snapshots(&self.tells_snapshots, &mut made.job, |job| {
            self.engine.calculate(job, go_on)
        })?;
        // The library says a thing of the tape's market by its name; of many tapes it is one thing.
        let market = format!("{}: ", made.job.setup.markets[0].symbol);
        let mut notes = made.remarks.clone();
        if !made.job.setup.entry_snapshots {
            notes.push(NO_SNAPSHOTS.to_owned());
        }
        for (answer, name) in answers.iter().zip(&self.plan.names) {
            for note in answer.iter().flat_map(|report| &report.summary.notes) {
                let note = match note.strip_prefix(&market) {
                    Some(said) => format!("the tape's market: {said}"),
                    None => note.clone(),
                };
                // What is said of the saved settings is said of every variant of them.
                if !notes.contains(&note) {
                    let own = name != &self.plan.names[0];
                    notes.push(if own { format!("{name}: {note}") } else { note });
                }
            }
        }
        let cells = (answers.into_iter())
            .map(|answer| match answer {
                Ok(report) => Ok(Deal::all(&report, &made)),
                Err(refusal) => Err(refusal.to_string()),
            })
            .collect();
        Ok((cells, notes))
    }

    /// The events of one tape and variant, calculated unless they were asked for last.
    ///
    /// Args:
    ///     calculator: Taken for as long as it calculates.
    pub(super) fn picture(
        &self,
        of: (usize, usize),
        calculator: &Semaphore,
    ) -> Result<Arc<Picture>> {
        // Held for as long as one is calculated: another reader is told so and does not wait.
        let mut pictured = match self.pictured.try_lock() {
            Ok(pictured) => pictured,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => {
                anyhow::bail!("events of this backtest are being calculated; retry shortly")
            }
        };
        if let Some(picture) = pictured.as_ref().filter(|picture| picture.of == of) {
            return Ok(picture.clone());
        }
        let _calculator = calculator.try_acquire().map_err(|_| {
            anyhow::anyhow!(
                "a backtest or a backtest_search is being calculated; read events when it is over"
            )
        })?;
        let inputs = self.inputs.get();
        let inputs = inputs.ok_or_else(|| anyhow::anyhow!("nothing is calculated yet"))?;
        let mut made = inputs.make(&self.scope, &self.plan, of.0)?;
        made.job.setup.events = true;
        made.job.variants = vec![self.plan.variants[of.1].clone()].into();
        let answer = match self.engine.calculate(&made.job, &mut || true) {
            Ok(mut answers) => answers.pop(),
            Err(Stopped::Tape(why) | Stopped::All(why)) => anyhow::bail!(why),
            Err(Stopped::Unknown(why)) => anyhow::bail!(too_old(&why)),
            Err(Stopped::Cancelled) => None,
        };
        let report = answer.ok_or_else(|| anyhow::anyhow!("no answer"))??;
        let deals = Deal::all(&report, &made);
        let picture = Arc::new(Picture { of, report, deals });
        *pictured = Some(picture.clone());
        Ok(picture)
    }
}

/// Calculate a job with the market at its entries, or without it by a library that cannot tell it.
///
/// Args:
///     tells: Whether the library can, as far as is known: one that refused is not asked again.
///     job: Left as it was calculated.
///     calculate: Makes one calculation.
fn with_snapshots(
    tells: &AtomicBool,
    job: &mut Job,
    mut calculate: impl FnMut(&Job) -> Result<Answers, Stopped>,
) -> Result<Answers, Stopped> {
    job.setup.entry_snapshots = tells.load(Ordering::Relaxed);
    match calculate(job) {
        Err(Stopped::Unknown(_)) if job.setup.entry_snapshots => {
            tells.store(false, Ordering::Relaxed);
            job.setup.entry_snapshots = false;
            calculate(job)
        }
        done => done,
    }
}

/// Calculate a run on a thread of its own.
///
/// Args:
///     calculator: Held for as long as it calculates.
///     who: The caller, whose access is looked at before every tape: a run nobody may read any more
///         is not calculated either.
///     shared: The service; a run ends with it.
pub(super) fn start(
    run: Arc<Run>,
    ground: Ground,
    calculator: OwnedSemaphorePermit,
    who: Caller,
    shared: Weak<Shared>,
) -> Result<()> {
    std::thread::Builder::new()
        .name("ai-backtest".into())
        .spawn(move || {
            let _calculator = calculator;
            let allowed = || {
                let shared = shared.upgrade();
                shared.is_some_and(|shared| who.still(&shared, Right::Read, &run.cores).is_ok())
            };
            let stage = run.calculate(ground, &allowed);
            log::info!(
                "AI backtest {}: {} strategies, {} variants, {} of {} tapes, {stage:?}",
                run.id,
                run.plan.strategies.len(),
                run.plan.names.len(),
                run.found().tapes.len(),
                run.plan.pieces.len()
            );
            run.found().stage = stage;
        })?;
    Ok(())
}

#[cfg(test)]
mod tests;
