//! One authorized, independently correlated saved-chart ticket, completed off the session owner.
use std::time::Duration;

use anyhow::Result;
use moon_core::automation::{
    CoreRead, ReportChartTicket,
    report_chart::{Selection, failure, project, unsupported},
};
use moon_core::session::SessionManager;
use moon_core::station_api::mcp::Scope;
use serde_json::Value;

use super::{Shared, auth, bridge::authorize, tools::CoreReadsBusy};

/// The read-only tool that reads one saved report chart.
pub(super) const TOOL: &str = "report_chart";

/// One admitted chart request.
pub(super) struct Read {
    pub(super) core: u64,
    state: State,
}

/// Whether the chart was asked of the core, or answered without asking.
enum State {
    /// The core's build or mode does not serve saved charts: nothing was sent.
    Answered(Value),
    /// The ticket and the core-read slot it holds until completion.
    Waiting {
        selection: Selection,
        ticket: ReportChartTicket,
        slot: tokio::sync::OwnedSemaphorePermit,
    },
}

/// Authorize the caller on the core, answer at once for a core that cannot serve the chart, else
/// take a core-read slot and ask the core.
pub(super) fn request(
    session: &SessionManager,
    shared: &Shared,
    who: &auth::Principal,
    args: Value,
) -> Result<Read> {
    let selection: Selection = serde_json::from_value(args)?;
    let (core, uid, sections) = selection.keys()?;
    authorize(shared, who, Scope::Read, &[core])?;
    if let Some(status) = session.automation_core_read_unsupported(core, CoreRead::ReportChart) {
        return Ok(Read {
            core,
            state: State::Answered(unsupported(&selection, status)),
        });
    }
    let slot = shared
        .ticket_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| CoreReadsBusy)?;
    let ticket = session.automation_report_chart(core, uid, sections)?;
    Ok(Read {
        core,
        state: State::Waiting {
            selection,
            ticket,
            slot,
        },
    })
}

impl Read {
    /// Wait off the owner thread for the core's answer and project the selected part of it.
    pub(super) async fn finish(self) -> Result<Value> {
        let (selection, ticket, _slot) = match self.state {
            State::Answered(value) => return Ok(value),
            State::Waiting {
                selection,
                ticket,
                slot,
            } => (selection, ticket, slot),
        };
        loop {
            match ticket.try_result() {
                Ok(Some(chart)) => return project(&selection, &chart),
                Err(error) => return Ok(failure(&selection, error)),
                Ok(None) => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
    }
}
