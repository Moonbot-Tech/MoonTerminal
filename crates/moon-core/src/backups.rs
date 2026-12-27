//! Shared daily scheduling for the settings, strategy and execution archive backup domains.
//!
//! One wall-clock coordinator owns the 12:00 UTC deadline and wakes independent domain jobs.
//! Each job decides from its own files whether it has data to publish.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::util::now_unix_ms_i64;

/// Milliseconds in one UTC day.
pub(crate) const DAY_MS: i64 = 86_400_000;
/// Number of UTC-noon periods retained by every daily backup domain.
pub(crate) const RETAIN_PERIODS: i64 = 7;
/// Delay before retrying a source or I/O failure inside one domain job.
const RETRY_DELAY: Duration = Duration::from_secs(5 * 60);
/// UTC wall-clock offset of the daily backup deadline.
pub(crate) const NOON_MS: i64 = 12 * 60 * 60 * 1_000;

/// Result of bringing one domain's latest due slot current.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum DueOutcome {
    /// The canonical slot already held a completed domain snapshot.
    Current(PathBuf),
    /// This attempt published the canonical slot.
    Created(PathBuf),
    /// The domain has no source yet and should retry later.
    SourceMissing,
    /// No strategy rows at the deadline. Try again next noon.
    Empty,
}

/// Prevent overlapping jobs if the previous day's work is still in progress.
static SETTINGS_JOB_ACTIVE: AtomicBool = AtomicBool::new(false);
/// Prevent overlapping strategy jobs while a large SQLite copy is still running.
static STRATEGY_JOB_ACTIVE: AtomicBool = AtomicBool::new(false);
/// Prevent overlapping order-trace jobs while one archive copy is still running.
static ORDER_TRACES_JOB_ACTIVE: AtomicBool = AtomicBool::new(false);
static EXIT_FILLS_JOB_ACTIVE: AtomicBool = AtomicBool::new(false);
static BACKTEST_SETS_JOB_ACTIVE: AtomicBool = AtomicBool::new(false);
/// Prevent overlapping daily compaction attempts.
static COMPACTION_JOB_ACTIVE: AtomicBool = AtomicBool::new(false);
/// Exclude strategy snapshot assembly from database compaction in either launch order.
pub(crate) static STRATEGY_MAINTENANCE: Mutex<()> = Mutex::new(());

/// Return whether a strategy backup job currently owns its retry lifecycle.
pub(crate) fn strategy_job_active() -> bool {
    STRATEGY_JOB_ACTIVE.load(Ordering::Acquire)
}

/// Return the most recent 12:00 UTC slot at or before `now_ms`.
pub(crate) fn due_slot_ms(now_ms: i64) -> i64 {
    let day = now_ms.div_euclid(DAY_MS) * DAY_MS;
    let noon = day + NOON_MS;
    if now_ms >= noon { noon } else { noon - DAY_MS }
}

/// Compute the wall-clock delay from `now_ms` to the next 12:00 UTC occurrence.
fn delay_to_next_noon(now_ms: i64) -> Duration {
    let day = now_ms.div_euclid(DAY_MS) * DAY_MS;
    let today_noon = day + NOON_MS;
    let next = if now_ms < today_noon {
        today_noon
    } else {
        today_noon + DAY_MS
    };
    Duration::from_millis(next.saturating_sub(now_ms) as u64)
}

/// Return whether work crossed into a newer canonical daily slot.
fn daily_slot_advanced(started_ms: i64, finished_ms: i64) -> bool {
    due_slot_ms(started_ms) != due_slot_ms(finished_ms)
}

/// Start the daily scheduler only for normal, persistence-enabled runs.
pub fn start_daily() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    if let Err(error) = std::thread::Builder::new()
        .name("backup-schedule".into())
        .spawn(schedule_loop)
    {
        STARTED.store(false, Ordering::Release);
        log::error!("failed to start daily backup scheduler: {error}");
    }
}

/// Catch up immediately, then wake for the next UTC noon.
fn schedule_loop() {
    loop {
        let started = now_unix_ms_i64();
        launch_due_jobs();
        let now = now_unix_ms_i64();
        if !daily_slot_advanced(started, now) {
            std::thread::sleep(delay_to_next_noon(now));
        }
    }
}

/// Launch every daily domain from the existing wall-clock wake.
fn launch_due_jobs() {
    launch_due_jobs_with(|domain| match domain {
        DailyDomain::Settings => launch_settings_job(),
        DailyDomain::OrderTraces => launch_order_traces_job(),
        DailyDomain::ExitFills => launch_domain_job(
            "exit-fills-backup",
            "exit fills",
            &EXIT_FILLS_JOB_ACTIVE,
            crate::db::order_traces::backup::exit_fills_due_at,
        ),
        DailyDomain::BacktestSets => launch_domain_job(
            "backtest-sets-backup",
            "backtest sets",
            &BACKTEST_SETS_JOB_ACTIVE,
            crate::db::order_traces::backup::backtest_sets_due_at,
        ),
        DailyDomain::Strategy => launch_strategy_job(),
        DailyDomain::Compaction => launch_compaction_job(),
    });
}

/// A daily launch request.
#[derive(Debug, PartialEq, Eq)]
enum DailyDomain {
    Settings,
    OrderTraces,
    ExitFills,
    BacktestSets,
    Strategy,
    Compaction,
}

/// Drive the same per-wake launch sequence with production or fixture launchers.
fn launch_due_jobs_with(mut launch: impl FnMut(DailyDomain)) {
    launch(DailyDomain::Settings);
    launch(DailyDomain::OrderTraces);
    launch(DailyDomain::ExitFills);
    launch(DailyDomain::BacktestSets);
    launch(DailyDomain::Strategy);
    launch(DailyDomain::Compaction);
}

/// Reuse the domain retry lifecycle for daily database compaction.
fn launch_compaction_job() {
    launch_domain_job(
        "db-compaction",
        "compaction",
        &COMPACTION_JOB_ACTIVE,
        crate::db::maint::compact_due_at,
    );
}

/// Launch one settings job unless another deadline is still servicing that domain.
fn launch_settings_job() {
    launch_domain_job(
        "settings-backup",
        "settings",
        &SETTINGS_JOB_ACTIVE,
        crate::config::backup_due_at,
    );
}

/// Launch one order-trace job; the archive has no readiness gate, only a lazily created file.
fn launch_order_traces_job() {
    launch_domain_job(
        "order-traces-backup",
        "order-trace",
        &ORDER_TRACES_JOB_ACTIVE,
        crate::db::order_traces::backup::backup_due_at,
    );
}

/// Serialize scheduled and manual strategy backups with compaction.
fn launch_strategy_job() {
    launch_domain_job(
        "strategy-backup",
        "strategy",
        &STRATEGY_JOB_ACTIVE,
        move |now_ms| {
            let _guard = STRATEGY_MAINTENANCE
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            crate::strat_db::backup::backup_due_at(now_ms)
        },
    );
}

/// Spawn an independent domain job that retries source and I/O failures without blocking peers.
fn launch_domain_job(
    thread_name: &'static str,
    domain: &'static str,
    active: &'static AtomicBool,
    operation: impl Fn(i64) -> anyhow::Result<DueOutcome> + Send + 'static,
) {
    if active.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name(thread_name.into())
        .spawn(move || {
            loop {
                let attempt_ms = now_unix_ms_i64();
                match operation(attempt_ms) {
                    Ok(DueOutcome::Created(path)) => {
                        log::info!("{domain} done: {}", path.display())
                    }
                    Ok(DueOutcome::Current(_) | DueOutcome::Empty) => {}
                    result => {
                        if let Err(error) = result {
                            log::warn!("scheduled {domain} failed: {error:#}");
                        }
                        std::thread::sleep(RETRY_DELAY);
                        continue;
                    }
                }
                // The noon wake may have skipped this busy domain. Reclaim only its new slot.
                active.store(false, Ordering::Release);
                if !daily_slot_advanced(attempt_ms, now_unix_ms_i64())
                    || active.swap(true, Ordering::AcqRel)
                {
                    break;
                }
            }
        });
    if let Err(error) = spawned {
        active.store(false, Ordering::Release);
        log::error!("failed to start {domain} job: {error}");
    }
}

#[cfg(test)]
mod tests;
