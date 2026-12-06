//! Saved strategy edits from the core, including edits made between Station sessions.
use std::time::Duration;

use anyhow::{Result, ensure};
use moon_core::automation::{
    CoreRead, StrategyHistoryTicket,
    strategy_history::{CoreInterval, core_edits},
};
use moon_core::session::SessionManager;
use moon_core::station_api::mcp::Scope;
use serde_json::{Value, json};

use super::{Shared, auth, bridge::authorize, tools::CoreReadsBusy};

/// The core-owned counterpart to the observer's strategy_versions archive.
pub(super) const TOOL: &str = "strategy_edit_history";

/// One admitted history request.
pub(super) struct Read {
    pub(super) core: u64,
    state: State,
}

/// Whether the history was asked of the core, or answered without asking.
enum State {
    /// The core's build does not serve edit history: nothing was sent.
    Answered(Value),
    /// The ticket and the core-read slot that bounds simultaneously assembled histories.
    Waiting {
        args: CoreInterval,
        ticket: StrategyHistoryTicket,
        slot: tokio::sync::OwnedSemaphorePermit,
    },
}

/// Check access to this core before ActiveLib requests any pages; a core whose build cannot
/// answer is told so at once instead of waiting out moonproto's pending window.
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
    let strategy_id = args.strategy_id.parse()?;
    if let Some(status) = session.automation_core_read_unsupported(core, CoreRead::StrategyHistory)
    {
        return Ok(Read {
            core,
            state: State::Answered(unsupported(&args, status)),
        });
    }
    let slot = shared
        .ticket_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| CoreReadsBusy)?;
    let ticket =
        session.automation_strategy_history(core, strategy_id, args.from_ms, args.to_ms)?;
    Ok(Read {
        core,
        state: State::Waiting { args, ticket, slot },
    })
}

/// The answer for a core that was not asked: no history is claimed, empty or otherwise.
fn unsupported(args: &CoreInterval, status: &str) -> Value {
    json!({"core":args.core,"strategy_id":args.strategy_id,"source":"core_saved_edits",
        "from_ms":args.from_ms,"to_ms":args.to_ms,"status":status,"changes":null,
        "meaning":"Not requested: the core's saved edit history needs MoonBot 7.73 N11 or later. build_unknown passes once the core reports its build. Nothing here says the strategy was or was not edited."})
}

impl Read {
    /// A missing reply, including from a legacy core, must never become an empty history.
    pub(super) async fn finish(self) -> Result<Value> {
        let (args, ticket, _slot) = match self.state {
            State::Answered(value) => return Ok(value),
            State::Waiting { args, ticket, slot } => (args, ticket, slot),
        };
        // ActiveLib times out each unanswered page. A long healthy interval can span many pages.
        loop {
            if let Some(history) = ticket.try_result()? {
                return Ok(core_edits(&args, &history));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}
