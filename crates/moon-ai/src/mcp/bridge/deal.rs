//! What `operation_get` answers about the trade an `order_place` became.
//!
//! Three sources, in this order: the live order, the report row, and the final order state the
//! Station recorded. A report row proves a fill, so it stands over a recorded cancel. Once an end
//! is recorded the live list is not asked. An order that ended or just left the list is
//! pending while its final state is on the way. An order that is merely absent proves nothing and
//! is answered as unknown.

use anyhow::Result;
use moon_core::automation::order_trace::Located;
use moon_core::automation::reports::deal::{ReportDeal, ReportTrade};
use moon_core::session::SessionManager;
use moon_core::station_api::mcp::{OrderEnd, OrderEndKind, TracedOrder};
use serde_json::{Value, json};

use super::follow::Follow;
use super::sync_observation;

/// What every quantity of a deal is measured in.
const QUANTITY_UNIT: &str = "the market's native order quantity: coins, or contracts on a market whose orders are counted in contracts";

/// What to do while the outcome is not known.
const UNKNOWN_INSTRUCTION: &str = "Do not treat the order as cancelled and do not place this entry again. Read core_state positions and orders and reports_query for this market first.";

/// Why an order the core already ended has no outcome yet.
const PENDING_REASON: &str =
    "The order ended or has just left the core's list, and its final state is still arriving.";

/// What to do until the final state is here.
const PENDING_INSTRUCTION: &str = "Call operation_get again in a few seconds. Until it names the outcome, do not treat the order as cancelled and do not place this entry again. If it is still pending after a minute, read core_state positions and orders and reports_query for this market.";

/// What `operation_get` answers about an order operation's trade.
pub(super) enum DealStep {
    /// Answered from the live order list.
    Done(Value),
    /// Needs the report replica, which is read off the owner thread.
    Report(Box<DealRead>),
}

/// Why no live order answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Absent {
    /// The core is connected and does not list the order.
    NotListed,
    /// It ended or just left the core's list, and its final state is still on the way.
    Finishing,
    /// The core is not connected or not read yet.
    Unreachable,
}

/// A report lookup for one traced order, prepared on the owner and run on a blocking worker.
pub(super) struct DealRead {
    scope: moon_core::automation::reports::Scope,
    order: TracedOrder,
    coins: Vec<String>,
    absent: Absent,
    /// The Station's observation of its report copy, as `core_state` shows it.
    report_sync: Value,
    /// Why the journal does not hold `order`, when it does not.
    unsaved: Option<String>,
}

impl DealRead {
    /// The one core the lookup reads.
    pub(super) fn core(&self) -> u64 {
        self.scope.cores[0]
    }

    /// Read the replica and decide the trade's state; every failure is an unknown, never an error
    /// that would hide the rest of the receipt.
    pub(super) fn run(self) -> Value {
        let report =
            moon_core::automation::reports::deal::traced(&self.scope, &self.order, &self.coins);
        self.answer(report)
    }

    /// Weigh the report's answer against what the Station knows of the order. A recorded end
    /// answers whether or not the report could be read.
    pub(super) fn answer(self, report: Result<ReportDeal>) -> Value {
        let (row, said) = match report {
            Ok(ReportDeal::Found(row)) => (Some(row), None),
            Ok(ReportDeal::NotFound) => (
                None,
                Some("No row of the Station's report copy carries this entry.".to_owned()),
            ),
            Ok(ReportDeal::Unknown(reason)) => (None, Some(reason)),
            Err(error) => (None, Some(format!("{error:#}"))),
        };
        let mut deal = match (row, self.order.end) {
            (Some(row), end) => from_row(row, end, &self.order, self.absent),
            (None, Some(end)) => from_end(end, &self.order),
            (None, None) => self.undecided(),
        };
        if let Some(said) = said {
            deal["report"] = json!(said);
            if deal["status"] == "unknown" {
                deal["report_sync_observation"] = self.report_sync;
            }
        }
        if let Some(reason) = self.unsaved.filter(|_| self.order.end.is_some()) {
            deal["final_state_not_recorded"] = json!(reason);
        }
        with_order(deal, &self.order)
    }

    /// Neither a row nor a final state: the end is still arriving, or it was missed. Say what is
    /// known instead of guessing it from the order's absence.
    fn undecided(&self) -> Value {
        let (status, reason, instruction) = match self.absent {
            Absent::Finishing => ("pending", PENDING_REASON, PENDING_INSTRUCTION),
            Absent::NotListed => (
                "unknown",
                "The core does not list this order, and the Station holds no final state for it: the Station or the core was stopped or disconnected when it ended, or the core re-placed the entry meanwhile. An absent order is not proof of a cancel, and a missing report row may still arrive.",
                UNKNOWN_INSTRUCTION,
            ),
            Absent::Unreachable => (
                "unknown",
                "The core is not connected or its orders are not read yet, so the Station cannot see whether the order still rests, and it holds no final state for it.",
                UNKNOWN_INSTRUCTION,
            ),
        };
        json!({"status":status,"reason":reason,"bought_quantity":null,
            "last_seen":last_seen(&self.order),"instruction":instruction})
    }
}

/// A deal the report holds a row for: the entry filled, whatever an earlier final state said.
/// While the final state is still arriving, a row that is not closed yet is the stale half.
fn from_row(row: ReportTrade, end: Option<OrderEnd>, order: &TracedOrder, absent: Absent) -> Value {
    let how = end.map(|end| end.how);
    let exited = how.is_some_and(OrderEndKind::is_exit);
    let status = match (row.closed, exited) {
        (true, _) => "closed",
        (false, true) => "finished",
        (false, false) if how.is_none() && absent == Absent::Finishing => "pending",
        (false, false) => "open",
    };
    let bought = row
        .bought_quantity
        .or(order.entry.map(|entry| entry.bought_quantity));
    let mut deal = json!({"status":status,"source":"report","bought_quantity":bought,
        "new_rec_id":row.new_rec_id.to_string(),"report_uid":row.report_uid.map(|uid| uid.to_string())});
    if row.closed {
        if row.trade.is_none() {
            deal["trade_read"] = json!(
                "The row exists but the report does not show it, for example because it was deleted there. bought_quantity and the row's identities come from the row itself."
            );
        }
        deal["trade"] = json!(row.trade);
    }
    if status == "pending" {
        deal["reason"] = json!(PENDING_REASON);
        deal["instruction"] = json!(PENDING_INSTRUCTION);
    }
    match how {
        Some(OrderEndKind::Cancelled | OrderEndKind::Refused) => {
            deal["note"] = json!(
                "The core's final order state reported no trade for this entry, but the report holds its fill. The report row stands."
            );
        }
        Some(how) if !row.closed => deal["note"] = json!(exit_note(how)),
        _ => {}
    }
    deal
}

/// A deal known only from the final order state the Station recorded.
fn from_end(end: OrderEnd, order: &TracedOrder) -> Value {
    let bought = order
        .entry
        .filter(|_| end.fill_resolved)
        .map(|entry| entry.bought_quantity);
    let mut deal = match (end.how, bought) {
        (OrderEndKind::Cancelled, None) => json!({"status":"unknown",
            "reason":"The core ended the entry as cancelled but did not confirm how much of it had filled.",
            "last_seen":last_seen(order),"instruction":UNKNOWN_INSTRUCTION}),
        (OrderEndKind::Cancelled, Some(bought)) => {
            let mut deal = json!({"status":"cancelled"});
            if bought > 0.0 {
                deal["note"] = json!(
                    "This much was bought before the cancel and the core opened no trade for it, as with an amount too small to sell. It stays on the account; check the balance."
                );
            }
            deal
        }
        (OrderEndKind::Refused, _) => json!({"status":"refused",
            "note":"The entry was not placed: the exchange or the core refused it."}),
        (how, _) => json!({"status":"finished","note":exit_note(how)}),
    };
    deal["source"] = json!("core_final_state");
    deal["bought_quantity"] = json!(bought);
    deal["bought_quantity_basis"] =
        json!("What the core reported in the order's final state, not an exchange statement.");
    deal["final_state_at_ms"] = json!(end.seen_ms);
    deal
}

/// What an ended exit says of the position.
fn exit_note(how: OrderEndKind) -> &'static str {
    match how {
        OrderEndKind::ExitDone => {
            "The core closed the trade; its closed row has not reached the Station's report copy yet."
        }
        _ => {
            "The core stopped working the exit without completing it, so what was bought may still be held. Check core_state positions."
        }
    }
}

/// The entry as the Station last read it.
fn last_seen(order: &TracedOrder) -> Value {
    json!(
        order
            .entry
            .map(|entry| json!({"bought_quantity":entry.bought_quantity,
        "ordered_quantity":entry.ordered_quantity,"first_read_at_ms":entry.seen_ms}))
    )
}

/// Add what every deal states of its order; IDs as strings, like every other ID a client receives.
fn with_order(mut deal: Value, order: &TracedOrder) -> Value {
    deal["ordered_quantity"] = json!(order.entry.and_then(|entry| entry.ordered_quantity));
    deal["quantity_unit"] = json!(QUANTITY_UNIT);
    deal["traced_order"] = json!({"market":order.market,"short":order.short,"uid":order.uid.to_string(),
        "entry_created_ms":order.entry_created_ms});
    deal
}

/// The trade of a traced order: from the live order list while the core works it, otherwise a
/// report lookup weighed against the recorded end.
pub(super) fn step(session: &SessionManager, core: u64, follow: &Follow) -> DealStep {
    let data = session.store().core(core);
    let (mut order, absent) = match session.automation_order_locate(core, &follow.order) {
        Ok(Located::Live {
            trace,
            done: false,
            view,
        }) => {
            let deal = json!({"status":"open","source":"live_order","order":view,
                "bought_quantity":trace.entry.map(|entry| entry.bought_quantity)});
            return DealStep::Done(with_order(deal, &trace));
        }
        Ok(Located::Live { trace, .. }) => (trace, Absent::Finishing),
        Ok(Located::Ambiguous(n)) => {
            return DealStep::Done(with_order(
                json!({"status":"unknown","bought_quantity":null,
                    "reason":format!("{n} live orders carry this entry creation; which one is this operation's cannot be told"),
                    "last_seen":last_seen(&follow.order),"instruction":UNKNOWN_INSTRUCTION}),
                &follow.order,
            ));
        }
        // Its removal is not read yet: the order was listed when the order table last moved, and
        // the table moves again with the removal, bringing the final state if there is one.
        Ok(Located::Missing) if follow.listed => (follow.order.clone(), Absent::Finishing),
        Ok(Located::Missing) => (follow.order.clone(), Absent::NotListed),
        // A disconnected core still has its trades in the report replica.
        Err(_) => (follow.order.clone(), Absent::Unreachable),
    };
    // An order that ended before the core's clock was measured carries no offset, and nothing
    // follows it any more: the offset measured since then is the one its report row was filed in.
    order.core_offset_secs = order
        .core_offset_secs
        .or_else(|| session.automation_core_offset(core));
    let coins = session.automation_report_coins(core, &order.market);
    let live_names = data
        .map(|data| {
            data.strategies
                .iter()
                .map(|strategy| ((core, strategy.id), strategy.name.clone()))
                .collect()
        })
        .unwrap_or_default();
    DealStep::Report(Box::new(DealRead {
        scope: moon_core::automation::reports::Scope {
            cores: vec![core],
            live_names,
            markets: Default::default(),
        },
        order,
        coins,
        absent,
        report_sync: sync_observation(data),
        unsaved: follow.unsaved.clone(),
    }))
}

#[cfg(test)]
mod tests;
