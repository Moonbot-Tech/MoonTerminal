//! What a core says of an order's entry while it works it, and how it says the order ended.
//!
//! The order list cannot be polled for an end: a cancelled or refused entry leaves it in the same
//! turn its final state arrives. The feed therefore reads the end off the event that removes the
//! order ([`OrderFinal::of`]) and the session keeps it with the retained closed order.

use moonproto::state::Order;
use moonproto::{ExchangeOrder, OrderWorkerStatus as Status};

use crate::station_api::mcp::{EntryFill, OrderEnd, OrderEndKind, TracedOrder};

/// The core's complete final state of one order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrderFinal {
    pub uid: u64,
    /// The entry's creation, Unix ms as the order stream carries it.
    pub entry_created_ms: Option<i64>,
    /// How much the entry bought; `None` when the core ended the order without resolving it.
    pub entry: Option<EntryFill>,
    pub end: OrderEnd,
}

impl OrderFinal {
    /// Read the end off an order that just left the core's list. `None` when the order left it
    /// without a final state: the core dropped it or restarted, which says nothing of its fill.
    pub(crate) fn of(order: &Order, seen_ms: i64) -> Option<Self> {
        let (how, bought) = finish(order.status, &Leg::from(&order.buy_order))?;
        let created = order.buy_order.create_time().unix_millis();
        Some(Self {
            uid: order.uid,
            entry_created_ms: (created > 0).then_some(created),
            entry: bought.map(|bought_quantity| EntryFill {
                ordered_quantity: ordered_quantity(order),
                bought_quantity,
                seen_ms,
            }),
            end: OrderEnd {
                how,
                fill_resolved: bought.is_some(),
                seen_ms,
            },
        })
    }
}

/// The entry of an order the core still works; `None` for a quantity that is no number, which a
/// journal could write but not read back.
pub(super) fn working_entry(order: &Order, seen_ms: i64) -> Option<EntryFill> {
    let bought_quantity = bought_so_far(order.status, &Leg::from(&order.buy_order));
    bought_quantity.is_finite().then(|| EntryFill {
        ordered_quantity: ordered_quantity(order),
        bought_quantity,
        seen_ms,
    })
}

/// The whole size of an order's entry over every placement; `None` before it is placed.
pub(super) fn ordered_quantity(order: &Order) -> Option<f64> {
    ordered(order.status, &Leg::from(&order.buy_order))
}

/// `trace` with a later reading of its entry; the same quantities keep the earlier reading, so a
/// journal is written when an amount moves and not on every change of the order list.
pub(super) fn note_entry(trace: &mut TracedOrder, read: EntryFill) {
    let same = trace.entry.is_some_and(|known| {
        known.ordered_quantity == read.ordered_quantity
            && known.bought_quantity == read.bought_quantity
    });
    if !same {
        trace.entry = Some(read);
    }
}

/// `trace` once the core ended its order. An end that did not resolve the fill leaves the last
/// observed quantities in place.
pub(super) fn ended(trace: &TracedOrder, last: &OrderFinal) -> TracedOrder {
    let mut trace = TracedOrder {
        uid: last.uid,
        entry_created_ms: last.entry_created_ms.or(trace.entry_created_ms),
        end: Some(last.end),
        ..trace.clone()
    };
    if let Some(entry) = last.entry {
        note_entry(&mut trace, entry);
    }
    trace
}

/// The entry-leg quantities a reading needs.
#[derive(Clone, Copy, Debug, Default)]
struct Leg {
    /// Size of the exchange order working now; smaller than the whole after a partly filled
    /// order was re-placed.
    quantity: f64,
    remaining: f64,
    /// Bought by earlier placements while the entry works, and in total once it is resolved.
    settled: f64,
    exchange_id: i64,
    canceled: bool,
}

impl From<&ExchangeOrder> for Leg {
    fn from(leg: &ExchangeOrder) -> Self {
        Self {
            quantity: leg.quantity,
            remaining: leg.quantity_remaining,
            settled: leg.actual_q,
            exchange_id: leg.int_id,
            canceled: leg.canceled(),
        }
    }
}

/// The whole size of the entry. Added up from the leg, because the size the core carries beside it
/// is the one asked for before the exchange's rounding: 129.31 for an order of 129.
fn ordered(status: Status, leg: &Leg) -> Option<f64> {
    let open = match status {
        Status::None => return None,
        // The fill is not settled yet, so the whole placement is still open.
        Status::BuySet | Status::BuyFail => leg.quantity,
        Status::BuyCancel if !leg.canceled => leg.quantity,
        _ => leg.remaining,
    };
    Some(leg.settled + open).filter(|whole| whole.is_finite() && *whole > 0.0)
}

/// Bought by an order the core still works.
fn bought_so_far(status: Status, leg: &Leg) -> f64 {
    match status {
        // Waiting for its trigger: nothing is on the exchange.
        Status::None => 0.0,
        Status::BuySet if (0.0..=leg.quantity).contains(&leg.remaining) => {
            leg.settled + (leg.quantity - leg.remaining)
        }
        _ => leg.settled,
    }
}

/// How a terminal status ended the order, and the bought quantity when the core resolved it.
/// `None` for a status that ends nothing.
fn finish(status: Status, leg: &Leg) -> Option<(OrderEndKind, Option<f64>)> {
    let how = match status {
        Status::BuyFail => OrderEndKind::Refused,
        Status::BuyCancel => OrderEndKind::Cancelled,
        Status::SellDone => OrderEndKind::ExitDone,
        Status::SellCancel => OrderEndKind::ExitCancelled,
        Status::SellFail => OrderEndKind::ExitFailed,
        _ => return None,
    };
    // The core marks the entry cancelled only after it worked out the fill. Without the mark the
    // quantity is resolved only for an entry that never reached the exchange, which has no
    // exchange identity and no remainder.
    let resolved = how != OrderEndKind::Cancelled
        || leg.canceled
        || (leg.exchange_id == 0 && leg.remaining == 0.0 && leg.settled == 0.0);
    Some((
        how,
        (resolved && leg.settled.is_finite()).then_some(leg.settled),
    ))
}

#[cfg(test)]
mod tests;
