//! Connect the extracted catch-up state machine to the host queue and filesystem.

use std::sync::mpsc::{self, Sender};

use super::executor;
use crate::market::trade_replay::gate;
use moon_market_record::tape::catchup::state::{Host, Pass};

pub(in crate::market::tape_recorder) type RecorderCatchup =
    moon_market_record::tape::catchup::state::RecorderCatchup;

/// Bind host resources without starting the serial catch-up worker.
pub(in crate::market::tape_recorder) fn new_recorder_catchup() -> RecorderCatchup {
    RecorderCatchup::new(Host {
        window: crate::market::trade_replay::live_window().clone(),
        control: super::super::INSTANCE.control.clone(),
        line: super::super::line,
        memory_now: crate::metrics::memory_now,
        apply_price_keep: crate::market::price_recorder::apply_keep,
        db_path: crate::config::paths::tape_recorder_db_path,
        start_worker,
    })
}

/// Start the serial fetcher without giving it a database handle or another writer path.
fn start_worker() -> Option<Sender<Pass>> {
    let (sender, receiver) = mpsc::channel::<Pass>();
    std::thread::Builder::new()
        .name("tape-catchup".into())
        .spawn(move || {
            while let Ok(pass) = receiver.recv() {
                let jobs = pass.jobs.len();
                let result = executor::run_pass_with(
                    pass.jobs,
                    crate::util::now_unix_ms_i64,
                    gate::shared(),
                    (executor::fetch_rest, executor::fetch_archive),
                    pass.archive_bytes,
                    |job, _, _, rest, archive| super::run_job(job, rest, archive),
                    |job, outcome| {
                        if !outcome.file.is_empty() {
                            super::control().pacing.wait(crate::metrics::system_cpu_pct);
                            super::super::notify(super::super::Cmd::Backfilled {
                                exchange: job.trade.exchange.clone(),
                                market: job.trade.market.clone(),
                                file: outcome.file.clone(),
                                core: outcome.core.clone(),
                                ticks: outcome.ticks.clone(),
                            });
                        }
                    },
                );
                for finished in &result.finished {
                    super::super::line(&format!(
                        "catch-up job core={} rec={} {} {} missing={} outcome={:?} attempted={}",
                        finished.job.trade.id.core,
                        finished.job.trade.id.rec_id,
                        finished.job.trade.exchange,
                        finished.job.trade.market,
                        finished.job.missing,
                        finished.failure,
                        finished.attempted
                    ));
                }
                super::super::line(&format!(
                    "catch-up pass jobs={jobs} archive_bytes={}",
                    result.archive_bytes
                ));
                super::super::notify(super::super::Cmd::CatchupDone(result));
            }
        })
        .map_err(|error| super::super::line(&format!("catch-up thread not started: {error}")))
        .ok()?;
    Some(sender)
}
