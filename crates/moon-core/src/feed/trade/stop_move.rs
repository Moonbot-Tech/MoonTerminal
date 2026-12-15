//! The confirmed move of one position's stop-loss: which moves take it, and the answers awaited.
//!
//! `orders().update_stops` writes the WHOLE stop set from this terminal's snapshot, so a trailing or
//! take-profit changed meanwhile by the core or another client is written back over, and the core
//! answers nothing. `orders().set_stop_loss` changes only the stop and returns a ticket that ends in
//! one of four outcomes. Nothing here sends twice: after a refusal the stop stands where it stood,
//! and after an unknown outcome a second write could land on top of the first.
//!
//! A refusal and an unknown outcome reach the trader as a toast
//! (`EngineActionKind::MoveStopLoss`); a confirmation is the stop line at its new price.

use std::time::{Duration, Instant};

use moonproto::{
    MoonClient, MoonClientError, OrderWorkerStatus, StopLossOutcome, StopLossTicket, StopSettings,
};

use crate::feed::{
    EngineActionKind, EngineActionResult, FeedMsg, FeedTx, OrderLinePriceKind, core_label,
};

/// How often an open ticket is read. MoonProto completes it without an event, so nothing wakes the
/// feed loop for the answer; the line it belongs to is on screen, so a tenth of a second is prompt.
const POLL: Duration = Duration::from_millis(100);

/// How long a confirmed move is still put into whole-set writes while the snapshot lags behind it.
/// The core's order update follows its receipt by a worker turn; past this bound the snapshot is
/// believed, since by then a different stop in it is somebody's newer one.
const ECHO_WAIT: Duration = Duration::from_secs(2);

/// Whether this move goes out as a confirmed stop-loss rather than inside the whole stop set.
///
/// The order states are the ones MoonProto and the core accept: an open position, its exit placed or
/// about to be, not finished and not being cancelled. An entry that has not filled keeps the old
/// write, which the core applies before the fill too.
///
/// Args:
///     kind: The dragged line. Trailing and take profit have no confirmed command.
///     supported: `feed::stop_loss_confirm_supported` for this core's build.
///     status: The order's worker phase.
///     done: The order is finished (`job_is_done`).
///     cancelling: A cancellation of the order is on its way.
pub(super) fn confirmed_path(
    kind: OrderLinePriceKind,
    supported: bool,
    status: OrderWorkerStatus,
    done: bool,
    cancelling: bool,
) -> bool {
    kind == OrderLinePriceKind::StopLoss
        && supported
        && !done
        && !cancelling
        && matches!(
            status,
            OrderWorkerStatus::BuyDone | OrderWorkerStatus::SellSet
        )
}

/// One stop move waiting for the core's receipt, then for the order update that shows it.
struct PendingMove {
    market: String,
    price: f64,
    ticket: StopLossTicket,
    /// When the core confirmed the move; its ticket is spent from then on.
    confirmed: Option<Instant>,
}

impl PendingMove {
    /// Read the ticket once: `None` while the core has not answered.
    fn outcome(&self) -> Option<StopLossOutcome> {
        match self.ticket.try_result() {
            Ok(result) => result.map(|result| result.outcome),
            // The runtime stopped holding the request: it may have reached the core.
            Err(_) => Some(StopLossOutcome::Unknown("the client runtime stopped")),
        }
    }
}

/// The stop moves of one connection that the core has not answered, or not shown, yet.
///
/// Dropped with the connection attempt that issued the tickets, reporting what is still open then.
pub(in crate::feed) struct StopMoves {
    tx: FeedTx,
    pending: Vec<PendingMove>,
    /// Moves that could not be handed to the runtime at all, reported by the next [`Self::poll`].
    unsent: Vec<EngineActionResult>,
}

impl StopMoves {
    /// An empty set reporting through `tx`, the feed channel of the connection's core.
    pub(in crate::feed) fn new(tx: FeedTx) -> Self {
        Self {
            tx,
            pending: Vec::new(),
            unsent: Vec::new(),
        }
    }

    /// The order's stop set with a stop-loss the snapshot does not show yet put in.
    ///
    /// MoonProto changes its own copy only when the core's order update arrives, so a whole-set
    /// write built from the snapshot before that — the trailing line dragged right after the stop —
    /// would put the old stop back. Every writer of the whole set starts from this and ends in
    /// [`Self::write_set`].
    ///
    /// Args:
    ///     stops: The order's stops in the current snapshot.
    pub(in crate::feed) fn latest(&self, uid: u64, stops: StopSettings) -> StopSettings {
        let requested = self
            .pending
            .iter()
            .find(|open| open.ticket.order_uid == uid)
            .map(|open| open.price);
        with_requested(stops, requested)
    }

    /// Write an order's whole stop set through `orders().update_stops`.
    ///
    /// The set carries the stop of a move still open ([`Self::latest`]), and MoonProto ends that
    /// move's ticket as superseded: an unknown outcome nobody waits for any more, so it is
    /// forgotten here. A set equal to MoonProto's own copy is not sent and supersedes nothing.
    ///
    /// Args:
    ///     current: The order's stops as the snapshot holds them, without [`Self::latest`].
    ///     next: The set to write.
    pub(in crate::feed) fn write_set(
        &mut self,
        client: &MoonClient,
        uid: u64,
        current: StopSettings,
        next: StopSettings,
    ) -> Result<(), MoonClientError> {
        if next != current {
            self.forget(uid);
        }
        client.orders().update_stops(uid, next)
    }

    /// Drop the open move of one order without a word.
    fn forget(&mut self, uid: u64) {
        self.pending.retain(|open| open.ticket.order_uid != uid);
    }

    /// Send one confirmed move and keep its ticket.
    ///
    /// A move still open for the same order is dropped without a word: MoonProto ends it as
    /// superseded, and the line the trader is looking at is the newer one's.
    ///
    /// Args:
    ///     market: The order's market as the trader reads it, for the toast.
    ///     price: Absolute stop price, finite and positive.
    pub(super) fn send(
        &mut self,
        client: &MoonClient,
        server_id: u64,
        uid: u64,
        market: String,
        price: f64,
    ) {
        match client.orders().set_stop_loss(uid, price) {
            Ok(ticket) => {
                log::info!(
                    "core {} stop-loss move {uid} {market} -> {price}: sent, awaiting the core",
                    core_label(server_id)
                );
                self.forget(uid);
                self.pending.push(PendingMove {
                    market,
                    price,
                    ticket,
                    confirmed: None,
                });
            }
            Err(error) => {
                log::warn!(
                    "core {} stop-loss move {uid} {market} -> {price} not sent: {error}",
                    core_label(server_id)
                );
                self.unsent
                    .push(failure(market, price, false, &error.to_string()));
            }
        }
    }

    /// Read every open ticket once and return the failures the trader has to be told about.
    ///
    /// Run before the command queue is drained, so a refusal that has already arrived is never put
    /// into the next whole-set write.
    pub(in crate::feed) fn poll(
        &mut self,
        client: &MoonClient,
        server_id: u64,
    ) -> Vec<EngineActionResult> {
        let mut failures = std::mem::take(&mut self.unsent);
        if self.pending.is_empty() {
            return failures;
        }
        let snap = client.snapshot();
        // An order the snapshot no longer holds has nothing left to wait for.
        let shown = |uid: u64, price: f64| {
            snap.as_ref()
                .and_then(|snap| snap.orders().iter().find(|order| order.uid == uid))
                .is_none_or(|order| {
                    order.stops.stop_loss_enabled()
                        && order.stops.stop_loss_fixed()
                        && order.stops.stop_loss_level() == price
                })
        };
        self.pending.retain_mut(|open| {
            let uid = open.ticket.order_uid;
            if let Some(at) = open.confirmed {
                return at.elapsed() < ECHO_WAIT && !shown(uid, open.price);
            }
            let Some(outcome) = open.outcome() else {
                return true;
            };
            log::info!(
                "core {} stop-loss move {uid} {} -> {}: {outcome:?}",
                core_label(server_id),
                open.market,
                open.price
            );
            let failed = outcome_failure(&open.market, open.price, &outcome);
            open.confirmed = failed.is_none().then(Instant::now);
            failures.extend(failed);
            open.confirmed.is_some()
        });
        failures
    }

    /// How long the feed loop may sleep before the next [`Self::poll`], `None` with nothing open.
    pub(in crate::feed) fn wait(&self) -> Option<Duration> {
        if !self.unsent.is_empty() {
            return Some(Duration::ZERO);
        }
        (!self.pending.is_empty()).then_some(POLL)
    }
}

impl Drop for StopMoves {
    /// Report what the ended connection attempt leaves unanswered. The feed's next attempt shares
    /// the channel and the toast arrives; where the session replaced or closed the whole feed, its
    /// channel goes with it and this says nothing.
    fn drop(&mut self) {
        let mut failures = std::mem::take(&mut self.unsent);
        for open in self.pending.drain(..) {
            if open.confirmed.is_some() {
                continue;
            }
            let outcome = open
                .outcome()
                .unwrap_or(StopLossOutcome::Unknown("the connection ended"));
            log::info!(
                "stop-loss move {} {} -> {} at the end of the connection: {outcome:?}",
                open.ticket.order_uid,
                open.market,
                open.price
            );
            failures.extend(outcome_failure(&open.market, open.price, &outcome));
        }
        if !failures.is_empty() {
            let _ = self.tx.send(FeedMsg::EngineActions(failures));
        }
    }
}

/// `stops` with its stop-loss at `requested` as a fixed price, every other group and the stop's own
/// spread as they were; `stops` itself when nothing was requested.
fn with_requested(stops: StopSettings, requested: Option<f64>) -> StopSettings {
    match requested {
        Some(price) => stops.with_stop_loss_fixed(price, stops.stop_loss_spread()),
        None => stops,
    }
}

/// The failure one finished move reports, or `None` when the core holds the requested stop.
fn outcome_failure(
    market: &str,
    price: f64,
    outcome: &StopLossOutcome,
) -> Option<EngineActionResult> {
    let (unknown, reason) = match outcome {
        StopLossOutcome::Applied | StopLossOutcome::Unchanged => return None,
        StopLossOutcome::Rejected(reason) => (false, *reason),
        StopLossOutcome::Unknown(reason) => (true, *reason),
    };
    Some(failure(market.to_string(), price, unknown, reason))
}

/// Build the toast's message. `reason` is English and meant for the log.
fn failure(market: String, price: f64, unknown: bool, reason: &str) -> EngineActionResult {
    EngineActionResult::not_sent(
        EngineActionKind::MoveStopLoss {
            market,
            price,
            unknown,
        },
        reason.to_string(),
    )
}

#[cfg(test)]
mod tests;
