//! Preserve the host archive, sampling and session registrations for the tape executor.

use super::CatchupJob;
use crate::market::trade_replay::venue_caps::{ArchiveRoute, TradeRoute};
use crate::market::trade_replay::{Coverage, archive, gate, rest};
use moon_market_record::tape::catchup::executor;

#[cfg(test)]
pub(crate) use executor::needs_archive;
#[cfg(test)]
pub(crate) use executor::run_pass_with_core;
#[cfg(test)]
pub(crate) use executor::{Failure, Fault, archive_fault, rest_fault};
pub(crate) use executor::{FetchArchive, FetchRest, JobOutcome};

#[cfg(test)]
pub(crate) use executor::CoreSpanFetch;
pub(crate) use executor::PassResult;

/// Execute with the archive reader carried by the job.
pub(super) fn run_job_at(
    job: &CatchupJob,
    now_ms: i64,
    gate: &gate::ReplayGate,
    fetch_rest: FetchRest,
    fetch_archive: FetchArchive,
) -> JobOutcome {
    executor::run_job_at(job, now_ms, gate, fetch_rest, fetch_archive, None)
}

/// Walk all REST portions before grouped archive downloads, refreshing the clock for each job.
pub(super) fn run_pass_with(
    jobs: Vec<CatchupJob>,
    now: impl Fn() -> i64,
    gate: &gate::ReplayGate,
    transports: (FetchRest, FetchArchive),
    already_downloaded: u64,
    run: impl Fn(&CatchupJob, i64, &gate::ReplayGate, FetchRest, FetchArchive) -> JobOutcome,
    file: impl FnMut(&CatchupJob, &JobOutcome),
) -> PassResult {
    executor::run_pass_with_core(
        jobs,
        now,
        gate,
        (transports.0, transports.1, None),
        already_downloaded,
        run,
        file,
    )
}

/// Use the replay client's REST protocol without starting any replay worker or cache.
pub(super) fn fetch_rest(
    route: TradeRoute,
    market: &str,
    from: i64,
    to: i64,
    cursor: Option<rest::TradeCursor>,
) -> Result<rest::TradePage, rest::FetchError> {
    super::control().pacing.wait(crate::metrics::system_cpu_pct);
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    rest::fetch_trades(
        AGENT.get_or_init(rest::agent),
        route,
        market,
        from,
        to,
        cursor,
    )
}

/// Read daily tape through the shared process-wide gate and the installed station disk guard.
pub(super) fn fetch_archive(
    route: ArchiveRoute,
    market: &str,
    spans: &Coverage,
    budget: u64,
) -> (Result<archive::ArchiveFill, archive::ArchiveError>, u64) {
    archive::with_pacing(
        || super::control().pacing.wait(crate::metrics::system_cpu_pct),
        || archive::fill_counted(route, market, spans, gate::shared(), budget),
    )
}
