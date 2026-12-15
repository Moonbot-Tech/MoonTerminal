//! What every service-settings action shares, whichever block it belongs to — the observers
//! (`feed::live::watchdog`) or the outgoing Telegram bot (`feed::live::telegram`): the
//! acknowledgement the core answers each one with, and the report that one was dropped unsent.

use moonproto::state::{ServiceSettingsResult, ServiceSettingsState};

use crate::feed::{CoreCmd, CoreServiceResult, FeedMsg, ServiceDomain};

/// The `ServiceRequest` reporting that a tracked service action was dropped unsent — the stale
/// gate's word for a command that waited out a lost link.
///
/// Args:
///     cmd: The dropped command.
///     reason: Why it was dropped, as the log states it.
///
/// Returns:
///     The message, or `None` for any command nobody waits on.
pub(super) fn dropped(cmd: &CoreCmd, reason: &str) -> Option<FeedMsg> {
    // A Linux maintenance request is not a service-settings action, but the person who pressed it
    // waits on its answer the same way, so a drop reports through its own message.
    if matches!(cmd, CoreCmd::LinuxUpdate { .. }) {
        return Some(FeedMsg::LinuxUpdateSent(Err(format!("dropped: {reason}"))));
    }
    // The update queue waits on an addressed request's UID the same way.
    if matches!(
        cmd,
        CoreCmd::UpdateVersion {
            addressed: true,
            ..
        }
    ) {
        return Some(FeedMsg::CoreUpdateSent(Err(format!("dropped: {reason}"))));
    }
    // So is a process restart: the Core Status row would otherwise show a restart that never left.
    if matches!(cmd, CoreCmd::RestartProcess) {
        return Some(FeedMsg::CoreRestartSent(Err(format!("dropped: {reason}"))));
    }
    // The Strategies window shows the refresh as running until an answer comes.
    if matches!(cmd, CoreCmd::RefreshStrategies) {
        return Some(FeedMsg::EngineActions(vec![
            crate::feed::EngineActionResult::not_sent(
                crate::feed::EngineActionKind::RequestStrategiesSnapshot,
                format!("dropped: {reason}"),
            ),
        ]));
    }
    // A Compact switch is answered by an Engine action toast; a dropped one gets that toast too.
    if let CoreCmd::SetExtremeMemoryMode(on) = cmd {
        return Some(FeedMsg::EngineActions(vec![
            crate::feed::EngineActionResult::not_sent(
                crate::feed::EngineActionKind::ExtremeMemoryMode { on: *on },
                format!("dropped: {reason}"),
            ),
        ]));
    }
    // A Moon Streamer switch answers through an Engine action toast too; a dropped refresh has no
    // reader to tell.
    if let CoreCmd::MoonStreamer(stream) = cmd {
        let action = stream.action();
        if action.is_silent() {
            return None;
        }
        return Some(FeedMsg::EngineActions(vec![
            crate::feed::EngineActionResult::not_sent(
                crate::feed::EngineActionKind::MoonStreamer(action),
                format!("dropped: {reason}"),
            ),
        ]));
    }
    if let CoreCmd::SetSpotCurrency(currency) = cmd {
        return Some(FeedMsg::EngineActions(vec![
            crate::feed::EngineActionResult::not_sent(
                crate::feed::EngineActionKind::SpotCurrency {
                    currency: currency.clone(),
                },
                format!("dropped: {reason}"),
            ),
        ]));
    }
    if let CoreCmd::SwitchDex(deployer) = cmd {
        return Some(FeedMsg::EngineActions(vec![
            crate::feed::EngineActionResult::not_sent(
                crate::feed::EngineActionKind::DexSwitch {
                    deployer: deployer.clone(),
                },
                format!("dropped: {reason}"),
            ),
        ]));
    }
    // A trigger arm / clear closed its popup on "sent": a drop has to say that nothing left.
    if let CoreCmd::ManageTriggers { arm, keys, .. } = cmd {
        return Some(FeedMsg::EngineActions(vec![
            crate::feed::EngineActionResult::not_sent(
                crate::feed::EngineActionKind::TriggerKeys {
                    arm: *arm,
                    keys: keys.clone(),
                },
                format!("dropped: {reason}"),
            ),
        ]));
    }
    let action = match cmd {
        CoreCmd::Watchdog(cmd) => cmd.tracked_action(),
        CoreCmd::Telegram(cmd) => cmd.tracked_action(),
        _ => None,
    }?;
    Some(FeedMsg::ServiceRequest {
        action,
        sent: Err(format!("dropped: {reason}")),
    })
}

/// Project one acknowledgement, for any service block.
///
/// The request id travels as a decimal string (moonproto compares it with the id's string form);
/// one this build cannot read answers nothing this terminal waits on.
pub(super) fn result_from_proto(result: &ServiceSettingsResult) -> CoreServiceResult {
    CoreServiceResult {
        domain: match result.state {
            ServiceSettingsState::Watchdog(_) => ServiceDomain::Watchdog,
            ServiceSettingsState::Telegram(_) => ServiceDomain::Telegram,
        },
        request_id: result.request_id.trim().parse().ok(),
        applied: result.applied,
        error: result.error.clone(),
    }
}

#[cfg(test)]
mod tests;
