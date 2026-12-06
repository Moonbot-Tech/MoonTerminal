//! Saved strategy edits from the core, including edits made between Station sessions.
use std::time::Duration;

use anyhow::{Result, ensure};
use moon_core::automation::{
    StrategyHistoryTicket,
    strategy_history::{CoreInterval, core_edits},
};
use moon_core::session::SessionManager;
use moon_core::station_api::mcp::Scope;
use serde_json::Value;

use super::{Shared, auth, bridge::authorize, tools::ReportReadersBusy};

/// The core-owned counterpart to the observer's strategy_versions archive.
pub(super) const TOOL: &str = "strategy_edit_history";

/// The read permit bounds the number of simultaneously assembled histories.
pub(super) struct Read {
    pub(super) core: u64,
    args: CoreInterval,
    ticket: StrategyHistoryTicket,
    _slot: tokio::sync::OwnedSemaphorePermit,
}

/// Check access to this core before ActiveLib requests any pages.
pub(super) fn request(
    session: &SessionManager,
    shared: &Shared,
    who: &auth::Principal,
    args: Value,
) -> Result<Read> {
    let args: CoreInterval = serde_json::from_value(args)?;
    let core = args.core.parse()?;
    authorize(shared, who, Scope::Read, &[core])?;
    ensure!(
        args.from_ms >= 0
            && args.to_ms > args.from_ms
            && args.to_ms - args.from_ms <= 31 * 86_400_000,
        "request an interval of up to 31 days"
    );
    ensure!(
        args.at_ms
            .is_none_or(|at| (args.from_ms..args.to_ms).contains(&at)),
        "at_ms must be inside the interval"
    );
    let slot = shared
        .report_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| ReportReadersBusy)?;
    let ticket = session.automation_strategy_history(
        core,
        args.strategy_id.parse()?,
        args.from_ms,
        args.to_ms,
    )?;
    Ok(Read {
        core,
        args,
        ticket,
        _slot: slot,
    })
}

impl Read {
    /// A missing reply, including from a legacy core, must never become an empty history.
    pub(super) async fn finish(self) -> Result<Value> {
        // ActiveLib times out each unanswered page. A long healthy interval can span many pages.
        loop {
            if let Some(history) = self.ticket.try_result()? {
                return Ok(core_edits(&self.args, &history));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}
