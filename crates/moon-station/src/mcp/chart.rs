//! One authorized, independently correlated saved-chart ticket, completed off the session owner.
use std::time::Duration;

use anyhow::Result;
use moon_core::automation::{
    ReportChartTicket,
    report_chart::{Selection, failure, project},
};
use moon_core::session::SessionManager;
use moon_core::station_api::mcp::Scope;
use serde_json::Value;

use super::{Shared, auth, bridge::authorize, tools::ReportReadersBusy};

/// The read-only tool that reads one saved report chart.
pub(super) const TOOL: &str = "report_chart";

/// One admitted chart request: its ticket and the report-reader slot it holds until completion.
pub(super) struct Read {
    pub(super) core: u64,
    selection: Selection,
    ticket: ReportChartTicket,
    _slot: tokio::sync::OwnedSemaphorePermit,
}

/// Authorize the caller on the core, take a reader slot and ask the core for the chart.
pub(super) fn request(
    session: &SessionManager,
    shared: &Shared,
    who: &auth::Principal,
    args: Value,
) -> Result<Read> {
    let selection: Selection = serde_json::from_value(args)?;
    let (core, uid, sections) = selection.keys()?;
    authorize(shared, who, Scope::Read, &[core])?;
    let slot = shared
        .report_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| ReportReadersBusy)?;
    let ticket = session.automation_report_chart(core, uid, sections)?;
    Ok(Read {
        core,
        selection,
        ticket,
        _slot: slot,
    })
}

impl Read {
    /// Wait off the owner thread for the core's answer and project the selected part of it.
    pub(super) async fn finish(self) -> Result<Value> {
        loop {
            match self.ticket.try_result() {
                Ok(Some(chart)) => return project(&self.selection, &chart),
                Err(error) => return Ok(failure(&self.selection, error)),
                Ok(None) => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
    }
}
