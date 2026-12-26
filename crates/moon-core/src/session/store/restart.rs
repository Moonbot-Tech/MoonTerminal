//! One core's process restart from the moment the request leaves until the core is back.
//!
//! moonproto `settings().request_core_restart()` (MoonBot 7.73 N10+) answers with a receipt the
//! core can fail to deliver — it is leaving — so the receipt only ever ENDS a wait early, on a
//! refusal. Completion is read from the connection itself, the way the core-update queue verifies
//! an install (`session::core_update`, phase `Waiting`): the link dropped after the request
//! left, and the core is operational again with its startup finished.
//!
//! The replacement-process signal (`FeedMsg::CoreProcessRestarted`) is deliberately NOT required:
//! moonproto warns that a full reconnect can discard the old process token before it sees the new
//! one, so a restarted core does not always announce itself as a different process.

use crate::feed::{ConnStatus, CoreStartupState};

/// Longest a restart is waited for before the row stops calling the core restarting.
///
/// A normal MoonBot shutdown can take minutes when external services do not answer, so the wait
/// is generous; it exists because an accepted request can still leave a process that never goes
/// away, and an endless wait would hide the core's real state and keep the restart entry
/// disabled. Past it the row shows the connection as it is and a new press is allowed again.
pub const RESTART_WAIT_MS: i64 = 10 * 60 * 1000;
pub(super) const RESTART_WAIT: std::time::Duration =
    std::time::Duration::from_millis(RESTART_WAIT_MS as u64);

/// A restart this terminal asked one core for and has not yet seen through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreRestart {
    /// UID of the request, which the core's receipt carries.
    pub request: u64,
    /// `CoreData::conn_epoch` when the request left: a later value proves the link dropped since.
    pub conn_epoch: u64,
    /// Wall-clock milliseconds when the request left, for [`RESTART_WAIT_MS`].
    pub sent_ms: i64,
}

impl CoreRestart {
    /// Whether the wait has run past [`RESTART_WAIT_MS`] without the core coming back.
    ///
    /// A clock stepped backwards reads as a shorter wait, never as an expired one.
    pub fn expired(&self, now_ms: i64) -> bool {
        now_ms.saturating_sub(self.sent_ms) >= RESTART_WAIT_MS
    }

    /// Whether the core is back from this restart.
    ///
    /// Args:
    ///     conn_epoch: The core's current connection-episode counter, which advances once per
    ///         Ready -> not-Ready edge.
    ///     status: The core's current connection status.
    ///     startup: The core's current startup state.
    ///
    /// Returns:
    ///     `true` once the link has dropped after the request and the core is operational again.
    pub fn finished(
        &self,
        conn_epoch: u64,
        status: &ConnStatus,
        startup: CoreStartupState,
    ) -> bool {
        conn_epoch != self.conn_epoch
            && matches!(status, ConnStatus::Ready)
            && startup == CoreStartupState::Ready
    }

    /// Whether a receipt refuses this restart: the core named this request and gave a reason.
    ///
    /// A receipt for another request — an earlier press, or one from another terminal that the
    /// core broadcast — says nothing about this one.
    pub fn refused_by(&self, request_uid: u64, error: &str) -> bool {
        request_uid == self.request && !error.trim().is_empty()
    }
}

#[cfg(test)]
mod tests;
