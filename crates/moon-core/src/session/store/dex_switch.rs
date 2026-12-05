//! One core's Hyperliquid deployer switch from the moment it leaves until the core answers.
//!
//! moonproto `settings().switch_dex()` has no receipt. The core answers in one of two ways: it
//! refuses (MoonBot 7.73 N13: orders or a position remain on the current deployer) with a log line
//! only, or it switches and closes every client's session. The wait therefore ends on a refusal
//! line (`FeedMsg::DexSwitchRejected`), on the link dropping after the send — the switch went
//! through, or the connection fell and the badge shows which after the reconnect — or, silently
//! for neither, after [`DEX_SWITCH_WAIT_MS`] with a toast saying nothing came back. That last
//! case is a core whose log does not reach the terminal (log delivery off) or a refusal whose
//! wording the tolerant match did not recognise.

/// How long a deployer switch is waited for before the user is told nothing came back.
///
/// A refusal is written the moment the core takes the command and an accepted switch closes the
/// sessions within a second or two, so either normally arrives well inside it; the wait only has
/// to outlast a slow link.
pub const DEX_SWITCH_WAIT_MS: i64 = 30 * 1000;

/// A deployer switch this terminal sent one core and has not yet seen answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DexSwitchWait {
    /// The deployer's wire name; empty for the main book.
    pub to: String,
    /// `CoreData::conn_epoch` when the switch left: a later value proves the link dropped since.
    pub conn_epoch: u64,
    /// Wall-clock milliseconds when the switch left, for [`DEX_SWITCH_WAIT_MS`].
    pub sent_ms: i64,
}

impl DexSwitchWait {
    /// Whether the link dropped since the switch left, which ends the wait without a toast.
    ///
    /// Args:
    ///     conn_epoch: The core's current connection-episode counter.
    pub fn link_dropped(&self, conn_epoch: u64) -> bool {
        conn_epoch != self.conn_epoch
    }

    /// Whether the wait has run past [`DEX_SWITCH_WAIT_MS`] with no answer.
    ///
    /// A clock stepped backwards reads as a shorter wait, never as an expired one.
    pub fn expired(&self, now_ms: i64) -> bool {
        now_ms.saturating_sub(self.sent_ms) >= DEX_SWITCH_WAIT_MS
    }
}

#[cfg(test)]
mod tests;
