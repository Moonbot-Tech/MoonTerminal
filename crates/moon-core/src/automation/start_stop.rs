//! The core's receipt for a Start/Stop that automation submitted (MoonBot 7.74 F6+).
//!
//! `StrategyWire::start()`/`stop()` return a request UID, and the core answers the client that
//! sent it with `StratEvent::StartStopAck { request_uid }` once it has processed the command.
//! MoonProto's contract (docs/strats.md, "Start/stop"): keep the latest pending UID of the
//! connection, clear it on the first match or on disconnect, ignore any other receipt. A receipt
//! confirms that the request was executed, never which strategies run: that stays
//! `active_strategy_ids()`. A missing receipt leaves execution unknown, and nothing repeats it.

use std::sync::mpsc::SyncSender;

use serde_json::json;

use super::Receipt;

/// The operation's reply channel; the first answer is the queue admission, the second the
/// receipt's outcome.
type Reply = SyncSender<std::result::Result<Receipt, String>>;

/// The one automation Start/Stop of this connection still waiting for the core's receipt.
///
/// Whoever discards the wait answers the operation, so the Station never reads a request that
/// can no longer be confirmed as still pending: a newer request in [`Self::sent`], and a
/// connection change or the feed's exit in `Drop` (the owner is reset or dropped then). A core
/// older than 7.74 F6 never answers; the Station ends that wait on its operation deadline.
#[derive(Default)]
pub(crate) struct AwaitedStartStop(Option<(u64, Reply)>);

impl AwaitedStartStop {
    /// Await the receipt of a Start/Stop that just left, replacing an earlier one still awaited.
    ///
    /// Args:
    ///     request_uid: The UID `start()`/`stop()` returned for this request.
    ///     reply: The operation's reply channel, answered once more when the wait ends.
    ///
    /// Returns:
    ///     The admission answer: submitted, with its confirmation still pending.
    pub(crate) fn sent(&mut self, request_uid: u64, reply: Reply) -> Receipt {
        if let Some((_, earlier)) = self.0.replace((request_uid, reply)) {
            let _ = earlier.try_send(Ok(json!({"status":"submitted","execution_confirmed":false,
                "reason":"A later automation Start/Stop on this connection replaced this request before the core's receipt for it; its execution is unknown. Read strategy_list; never retry automatically."}).into()));
        }
        json!({"status":"submitted","pending":true,"execution_confirmed":false,
            "confirmation":"Awaiting the core's receipt for this Start/Stop request on this connection (MoonBot 7.74 F6+). An older core sends none, and the result then stays submitted and unconfirmed. Read strategy_list for what is running."})
        .into()
    }

    /// Confirm the awaited request when the core's receipt carries its UID.
    ///
    /// Args:
    ///     request_uid: The UID the receipt carries; a manual press or an automatic reapply
    ///         carries another one and leaves the wait as it is.
    ///
    /// Returns:
    ///     Whether the receipt was this wait's.
    pub(crate) fn acknowledged(&mut self, request_uid: u64) -> bool {
        if self.0.as_ref().is_none_or(|(uid, _)| *uid != request_uid) {
            return false;
        }
        if let Some((_, reply)) = self.0.take() {
            let _ = reply.try_send(Ok(json!({"status":"confirmed","execution_confirmed":true,
                "confirmation":"The core acknowledged executing this Start/Stop request on the same connection. The receipt does not say which strategies run: read strategy_list."}).into()));
        }
        true
    }
}

impl Drop for AwaitedStartStop {
    /// A receipt from the next connection can never be this request's, and a stopped feed reads
    /// none, so the wait ends unknown.
    fn drop(&mut self) {
        if let Some((_, reply)) = self.0.take() {
            let _ = reply.try_send(Ok(json!({"status":"unknown","execution_confirmed":false,
                "reason":"The core connection changed or its feed stopped before the receipt for this Start/Stop; execution is unknown. Read strategy_list; never retry automatically."}).into()));
        }
    }
}

#[cfg(test)]
mod tests;
