//! Account-currency, core-build and order publication decisions and retained-table throttle.

use super::*;

/// Publish a newly known or changed account currency without clearing a known base on empty input.
pub(super) fn base_to_publish(last: Option<&str>, now: Option<&str>) -> Option<String> {
    now.filter(|base| !base.is_empty() && last != Some(*base))
        .map(str::to_owned)
}

/// Publication period for the retained order table, about 4 Hz.
///
/// Held by the table's `CoalescedDeadline`, which answers both "may I publish" and "how long until
/// I may" from this one interval. The two answers used to be two expressions in two places, each
/// free to be edited without the other.
pub(super) const ORDERS_TABLE_PERIOD: Duration = Duration::from_millis(250);

/// Leading-edge cadence for chart order lines during bursts.
pub(super) const ORDER_LINES_PERIOD: Duration = Duration::from_millis(50);

/// What one orders turn publishes.
///
/// Only the two things a turn can actually send: "nothing" is the absence of one, spelled `None` by
/// [`Self::decide`], so no site downstream has to carry a branch for a case the decision excluded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OrdersPublish {
    /// The whole retained table, on the [`ORDERS_TABLE_PERIOD`] throttle.
    Table,
    /// Only the chart's order lines, on the leading-edge 50 ms throttle.
    Lines,
}

impl OrdersPublish {
    /// Decide what an orders turn owes, if anything.
    ///
    /// The table WINS over the lines when both are due: it carries the same rows, so sending both
    /// would put the identical set on the channel twice.
    ///
    /// Args:
    ///     table_due: Whether the table's throttle says it may publish now — see
    ///         `CoalescedDeadline::is_due`, which answers only for work actually queued.
    ///     lines_due: Whether queued line work has reached its leading-edge deadline.
    ///
    /// Returns:
    ///     The publication, or `None` when this turn owes nothing.
    pub(super) fn decide(table_due: bool, lines_due: bool) -> Option<Self> {
        if table_due {
            Some(Self::Table)
        } else if lines_due {
            Some(Self::Lines)
        } else {
            None
        }
    }

    /// The message this publication puts on the channel.
    pub(super) fn message(self, rows: crate::feed::OrderRows) -> FeedMsg {
        match self {
            Self::Table => FeedMsg::Orders(rows),
            Self::Lines => FeedMsg::OrderLines(rows),
        }
    }
}

/// What one orders turn's events put in debt: the table, the chart's line copies, or both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct OrderDebts {
    /// The retained table owes a publication.
    pub(super) table: bool,
    /// The chart's line copies owe a publication.
    pub(super) lines: bool,
}

impl OrderDebts {
    /// The debts a turn with these events creates.
    ///
    /// A station has no chart, so it publishes no line copies: a line event puts the table in
    /// debt instead, and the turns captured for the copies ride the next table, so an order
    /// removed between two tables still reaches the store. Its order-line store — the Mini App's
    /// Panic Sell state, the clock-skew estimator — then moves at the table's 250 ms instead of
    /// the copies' 50 ms. Measured on a 27-core station with the Mini App on (#1081): the copies
    /// were twice the tables' count, two thirds of the rows built, and 4 of its 13 CPU seconds a
    /// minute; the table count rose by 2 % without them.
    ///
    /// Args:
    ///     station: Whether this feed serves a headless station.
    ///     table_event: The turn holds an event the table shows.
    ///     line_event: The turn holds an event the chart's lines show — every table event, and
    ///         trace points besides.
    ///
    /// Returns:
    ///     Which publications the turn owes.
    pub(super) fn of_turn(station: bool, table_event: bool, line_event: bool) -> Self {
        Self {
            table: table_event || (station && line_event),
            lines: line_event && !station,
        }
    }
}

/// How long the loop may sleep on the table's and the line copies' deadlines.
///
/// A due publication the consumer has no room for is not a deadline. It waits for the wake that
/// taking the queued batch sends, and a zero wait for it would spin the feed thread for as long
/// as the consumer stalls, so both waits are left out. A deadline still in the future keeps its
/// place: by the time it fires the batch may be gone.
///
/// Args:
///     table: The order table's throttle.
///     lines: The line copies' throttle.
///     now: The moment both are asked about.
///     admitted: Whether the consumer has taken this core's previous order batch. Asked only
///         when a publication is due, because a refusal arms a wake.
///
/// Returns:
///     The table's and the line copies' waits; `None` for one the loop must not sleep on.
pub(super) fn order_waits(
    table: &CoalescedDeadline,
    lines: &CoalescedDeadline,
    now: Instant,
    admitted: impl FnOnce() -> bool,
) -> (Option<Duration>, Option<Duration>) {
    let held = (table.is_due(now) || lines.is_due(now)) && !admitted();
    if held {
        (None, None)
    } else {
        (table.wait(now), lines.wait(now))
    }
}

/// How long a restarted core may go without MoonProto confirming its new identity before the
/// feed gives up on the kept client and asks for a fresh one.
///
/// MoonProto retries a failed or malformed `BaseCheck`/`AuthCheck` refresh forever and keeps the
/// core's domain unrestored meanwhile (moonproto `docs/lifecycle.md`, "Fresh version and account
/// after restart"), while its first-time initialisation tolerates a malformed `AuthCheck`. A core
/// stuck there would otherwise stay without its build and its subscriptions for good; a fresh
/// client is what recovered it before the refresh existed. Two minutes is ten of the library's
/// 12-second retries, far past the seconds a healthy restarted core takes to answer both.
pub(super) const RESTART_CONFIRM_BOUND: Duration = Duration::from_secs(120);

/// Whether the core's build may be published, across a MoonBot process restart.
///
/// After a restart MoonProto keeps the existing client, re-reads `BaseCheck` and `AuthCheck` from
/// the new process, and publishes the pair together; `Event::IdentityUpdated` then reports it with
/// `identity_is_current()` true (moonproto `docs/lifecycle.md`, "Fresh version and account after
/// restart"). Until that confirmation the retained `ServerInfo` describes the process that went
/// away, so its number and letter must not reach the store: an updated core would read as its old
/// build — and the update queue judges the install by it — and a 7.73 letter decides whether a
/// saved trade chart is asked for at all.
///
/// Every confirmation republishes the build, whatever the gate's state, so a confirmation that
/// arrives after the gate was released early still replaces what went out.
///
/// The restart and the confirmation travel on two queues, lifecycle and domain, which the feed
/// drains at different points of one pass. A confirmation can therefore be drained before the
/// `ServerRestart` it answers, when the restart landed just after the lifecycle drain; the gate
/// remembers a confirmation seen since the last lifecycle drain so that restart does not wait for a
/// second confirmation that never comes.
///
/// Not armed by anything but a restart: a core whose first `AuthCheck` payload was malformed has no
/// current identity for its whole connection, and its build is still published as before.
#[derive(Debug, Default)]
pub(super) struct RestartIdentity {
    /// When a restart armed the gate, while the new process's identity is unconfirmed.
    pending_since: Option<Instant>,
    /// A confirmed identity was drained after the last lifecycle drain.
    confirmed_since_lifecycle: bool,
    /// The armed restart already ran past [`RESTART_CONFIRM_BOUND`] and was reported.
    overdue_reported: bool,
    /// A restart was confirmed and not yet taken by [`Self::take_restart_confirmed`].
    restart_confirmed: bool,
}

impl RestartIdentity {
    /// Note `LifecycleEvent::ServerRestart`: withhold the build until the new identity is confirmed,
    /// unless that confirmation was already drained.
    ///
    /// Args:
    ///     now: When the restart was drained; [`RESTART_CONFIRM_BOUND`] counts from here.
    pub(super) fn server_restarted(&mut self, now: Instant) {
        self.pending_since = (!self.confirmed_since_lifecycle).then_some(now);
        self.overdue_reported = false;
        // Its confirmation was drained first: this restart is confirmed already.
        self.restart_confirmed |= self.confirmed_since_lifecycle;
    }

    /// Note the end of one lifecycle drain: a confirmation drained after it can only answer a
    /// restart drained in the next one.
    pub(super) fn lifecycle_drained(&mut self) {
        self.confirmed_since_lifecycle = false;
    }

    /// Note `Event::IdentityUpdated`.
    ///
    /// Args:
    ///     current: `identity_is_current()` of the client's snapshot at the drain. MoonProto
    ///         publishes the snapshot before the event, so a current one already holds the newest
    ///         confirmed pair, even when this event was the invalidation that preceded it.
    ///
    /// Returns:
    ///     `true` when the build must be published again: on every confirmation.
    pub(super) fn identity_updated(&mut self, current: bool) -> bool {
        if current {
            self.confirmed_since_lifecycle = true;
            self.restart_confirmed |= self.pending_since.take().is_some();
        }
        current
    }

    /// Whether a restart has been confirmed since the last call: the kept client now talks to a
    /// new core process on the same market, which is a new session for whatever this terminal
    /// asked of the previous process once per client. A first connection's confirmation is not
    /// one, and neither is a restart that is never confirmed (the respawn handles that).
    ///
    /// Returns:
    ///     `true` once per confirmed restart, in either drain order.
    pub(super) fn take_restart_confirmed(&mut self) -> bool {
        std::mem::take(&mut self.restart_confirmed)
    }

    /// Whether the build is withheld.
    pub(super) fn withholds(&self) -> bool {
        self.pending_since.is_some()
    }

    /// Whether the armed restart has just run past [`RESTART_CONFIRM_BOUND`] unconfirmed.
    ///
    /// Args:
    ///     now: Current time.
    ///
    /// Returns:
    ///     `true` once per restart, the first time it is asked past the bound.
    pub(super) fn take_overdue(&mut self, now: Instant) -> bool {
        let overdue = !self.overdue_reported
            && self
                .pending_since
                .is_some_and(|since| now.saturating_duration_since(since) >= RESTART_CONFIRM_BOUND);
        self.overdue_reported |= overdue;
        overdue
    }

    /// How long the feed may sleep before [`Self::take_overdue`] must be asked again.
    ///
    /// Args:
    ///     now: Current time.
    ///
    /// Returns:
    ///     The time left to the bound while a restart is unconfirmed and unreported, else `None`.
    pub(super) fn wait(&self, now: Instant) -> Option<Duration> {
        let since = self.pending_since.filter(|_| !self.overdue_reported)?;
        Some(RESTART_CONFIRM_BOUND.saturating_sub(now.saturating_duration_since(since)))
    }
}

#[cfg(test)]
mod tests;
