//! The VPS Ubuntu maintenance over moonproto's `settings().linux_update`.
//!
//! Outbound: a Start or Cancel carries the state revision the user acted on; a successful call
//! means queued locally, and the core's verdict comes back as `SettingsEvent::LinuxUpdate` with
//! `reply_to` set to the request id. Inbound: the retained state is projected into moonproto-free
//! types. moonproto itself asks for the status on connect and on reconnect, so there is no
//! refresh command here.

use moonproto::MoonClient;

use crate::feed::{
    FeedMsg, LinuxUpdateAction, LinuxUpdateEvent, LinuxUpdatePhase, LinuxUpdateSeverity,
    LinuxUpdateState,
};
use crate::session::CoreId;

/// Send one maintenance action to the connected core.
///
/// Args:
///     client: Connected moonproto client.
///     core: Core whose command this is, for the log label.
///     action: Start or Cancel.
///     revision: The state revision the user saw when choosing it.
///
/// Returns:
///     The `LinuxUpdateSent` the store matches the core's answer by.
pub(super) fn handle(
    client: &MoonClient,
    core: CoreId,
    action: LinuxUpdateAction,
    revision: i64,
) -> FeedMsg {
    let wire = match action {
        LinuxUpdateAction::Start => moonproto::LinuxUpdateAction::Start,
        LinuxUpdateAction::Cancel => moonproto::LinuxUpdateAction::Cancel,
    };
    let sent = match client.settings().linux_update(wire, revision) {
        Ok(request_id) => {
            log::info!(
                "core {} linux update {action:?} at revision {revision} sent as request {request_id}",
                crate::feed::core_label(core)
            );
            Ok(request_id)
        }
        Err(error) => {
            log::warn!(
                "core {} linux update {action:?} failed: {error}",
                crate::feed::core_label(core)
            );
            Err(error.to_string())
        }
    };
    FeedMsg::LinuxUpdateSent(sent)
}

/// Project moonproto's retained host state.
///
/// A negative package count is the core's "not checked yet", and a zero check time is "never".
pub(super) fn state_from_proto(s: &moonproto::LinuxUpdateState) -> LinuxUpdateState {
    LinuxUpdateState {
        host_id: s.host_id.clone(),
        host: s.host.clone(),
        revision: s.revision,
        phase: LinuxUpdatePhase::parse(&s.phase),
        available: u32::try_from(s.count).ok(),
        severity: LinuxUpdateSeverity::parse(&s.severity),
        checked_utc: (s.checked > 0).then_some(s.checked),
        check_error: s.check_error.clone(),
        severity_error: s.severity_error.clone(),
        detail: s.detail.clone(),
        cores: s.cores.clone(),
        progress_percent: s.progress.percent.clone(),
        progress_message: s.progress.message.clone(),
        events: s
            .events
            .iter()
            .map(|e| LinuxUpdateEvent {
                utc: e.utc,
                text: e.text.clone(),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests;
