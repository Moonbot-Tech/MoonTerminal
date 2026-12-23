//! Link an automation `order_place` to the order the core created, and find that order again.
//!
//! MoonProto does not echo the client order ID in the order stream, so the created order is
//! recognised by what the request fixed: it is the one order on the requested market and side that
//! was not there before dispatch. From then on its server UID names it. A restarted core gives its
//! orders new UIDs, and not every host is told of the restart, so a UID that finds nothing falls
//! back to the entry's creation time, which the core saves with the order and restores unchanged,
//! held against the entry's size where both are known.
//!
//! How the order ended comes from the final state the core sends with its removal ([`OrderFinal`]),
//! never from its absence.

use anyhow::{Context, Result};
use serde_json::Value;

use crate::session::order_lines::RetainedOrder;
use crate::session::{CoreId, SessionManager};
use crate::station_api::mcp::TracedOrder;
use crate::util::now_unix_ms_i64;

mod end;
pub use end::OrderFinal;

/// How far apart two copies of one creation instant may lie. The core keeps the instant as a
/// floating-point day count and converts it to milliseconds once for the order stream and once
/// for its report, so the copies can differ by a rounding step.
pub const SAME_INSTANT_MS: i64 = 2;

/// The fields of one order a trace compares.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Seen {
    pub(crate) uid: u64,
    pub(crate) market: String,
    pub(crate) short: bool,
    pub(crate) strategy: u64,
    /// The entry leg's exchange-order creation, Unix ms; `None` before the entry is placed.
    pub(crate) entry_created_ms: Option<i64>,
    /// The whole size of the entry, as [`EntryFill::ordered_quantity`] carries it.
    pub(crate) ordered_quantity: Option<f64>,
}

impl Seen {
    fn of(order: &moonproto::state::Order) -> Self {
        let created = order.buy_order.create_time().unix_millis();
        Self {
            uid: order.uid,
            market: order.market_name.clone(),
            short: order.is_short,
            strategy: order.strat_id,
            entry_created_ms: (created > 0).then_some(created),
            ordered_quantity: end::ordered_quantity(order),
        }
    }

    /// An order that is over, from its retained row and final state.
    fn ended(order: &RetainedOrder, last: &OrderFinal) -> Self {
        Self {
            uid: order.uid,
            market: order.market.clone(),
            short: order.is_short,
            strategy: order.strat_id,
            entry_created_ms: last.entry_created_ms,
            ordered_quantity: last.entry.and_then(|entry| entry.ordered_quantity),
        }
    }

    /// Whether both are one order, by its UID or by its entry.
    fn is(&self, other: &Self) -> bool {
        self.market == other.market
            && self.short == other.short
            && (self.uid == other.uid
                || self.same_entry(other.entry_created_ms, other.ordered_quantity))
    }

    /// Whether this order's entry is the one created at `created_ms` with this size. Two orders of
    /// a grid can be created within the instant's tolerance, so a size known on both sides must
    /// agree too, up to the rounding of adding up its placements.
    fn same_entry(&self, created_ms: Option<i64>, ordered: Option<f64>) -> bool {
        let same_size = match (self.ordered_quantity, ordered) {
            (Some(one), Some(other)) => (one - other).abs() <= one.max(other) * 1e-9,
            _ => true,
        };
        same_instant(self.entry_created_ms, created_ms) && same_size
    }
}

/// Whether two copies of an entry's creation name one instant; an unknown one names none.
fn same_instant(one: Option<i64>, other: Option<i64>) -> bool {
    matches!((one, other), (Some(one), Some(other)) if (one - other).abs() <= SAME_INSTANT_MS)
}

/// What a market's orders were when an `order_place` was dispatched.
#[derive(Clone, Debug, PartialEq)]
pub struct Baseline {
    /// The orders already listed.
    orders: Vec<Seen>,
    /// Station time, Unix ms: an order that ended before it is not the dispatched one either.
    at_ms: i64,
}

/// Where the search for a just-dispatched order stands.
#[derive(Clone, Debug, PartialEq)]
pub enum Bind {
    /// No new order on the market and side yet.
    Waiting,
    /// Exactly one new order: this one.
    Found(TracedOrder),
    /// This many new orders appeared: which one the request created cannot be told.
    Ambiguous(usize),
    /// One new order is there, but an order from before the dispatch is gone without a final state.
    /// The new one may be that order under a new UID and a new entry.
    Unproven,
}

/// Where a traced order is now, in the core's live order list.
#[derive(Clone, Debug, PartialEq)]
pub enum Located {
    /// The order is in the list. `trace` carries its current entry creation, which moves when the
    /// core re-places the entry; `done` says the core finished with it.
    Live {
        trace: TracedOrder,
        done: bool,
        view: Value,
    },
    /// No order in the list is this one.
    Missing,
    /// This many orders fit the trace equally.
    Ambiguous(usize),
}

/// What a search for a just-dispatched order found.
#[derive(Debug, PartialEq)]
pub(crate) enum New<'a> {
    None,
    One(&'a Seen),
    Many(usize),
    /// As [`Bind::Unproven`].
    Unproven,
}

/// Pick the order a dispatch created: new since `baseline`, on the market and side, and with the
/// requested strategy when one was named (with none named an older core may attach Manual, so the
/// strategy is then left open).
///
/// A restarted core lists its old orders under new UIDs, so an order is new only when its entry's
/// creation is new as well. An entry the core re-created meanwhile fails that test, which shows as
/// an order of `baseline` that `seen` no longer accounts for.
///
/// Args:
///     seen: The orders listed now and those that ended since the dispatch.
pub(crate) fn bind<'a>(
    seen: &'a [Seen],
    market: &str,
    short: bool,
    strategy: Option<u64>,
    baseline: &[Seen],
) -> New<'a> {
    let fits = |order: &&Seen| {
        order.market == market
            && order.short == short
            && strategy.is_none_or(|id| order.strategy == id)
    };
    let mut found = seen
        .iter()
        .filter(fits)
        .filter(|order| !baseline.iter().any(|old| old.is(order)));
    match (found.next(), found.next()) {
        (None, _) => New::None,
        (Some(order), None) => {
            let mut old = baseline.iter().filter(fits);
            if old.all(|old| seen.iter().any(|order| old.is(order))) {
                New::One(order)
            } else {
                New::Unproven
            }
        }
        (Some(_), Some(_)) => New::Many(2 + found.count()),
    }
}

/// Find a traced order in `seen`: by its UID, or when no order has it by its entry's creation
/// instant and size. An order without that instant cannot be told from another on the same market
/// and side.
///
/// Returns:
///     The index of the order in `seen`, `Ok(None)` when none fits, or `Err(n)` for `n` that fit.
pub(crate) fn locate(seen: &[Seen], trace: &TracedOrder) -> Result<Option<usize>, usize> {
    let side = |order: &Seen| order.market == trace.market && order.short == trace.short;
    if let Some(index) = seen
        .iter()
        .position(|order| side(order) && order.uid == trace.uid)
    {
        return Ok(Some(index));
    }
    let ordered = trace.entry.and_then(|entry| entry.ordered_quantity);
    let mut found = seen
        .iter()
        .enumerate()
        .filter(|(_, order)| side(order) && order.same_entry(trace.entry_created_ms, ordered));
    match (found.next(), found.next()) {
        (None, _) => Ok(None),
        (Some((index, _)), None) => Ok(Some(index)),
        (Some(_), Some(_)) => Err(2 + found.count()),
    }
}

/// The listed orders [`locate`] has to choose from. A missed end is searched for on every change of
/// the list, so the UID and the instant go first and only what they leave is compared in full.
fn candidates<'a>(
    snapshot: &'a moonproto::MoonStateSnapshot,
    trace: &TracedOrder,
) -> (Vec<&'a moonproto::state::Order>, Vec<Seen>) {
    let orders: Vec<_> = match snapshot.orders().get(trace.uid) {
        Some(order) => vec![order],
        None => snapshot
            .orders()
            .iter()
            .filter(|order| {
                let created = order.buy_order.create_time().unix_millis();
                same_instant(Some(created), trace.entry_created_ms)
            })
            .collect(),
    };
    let seen = orders.iter().map(|order| Seen::of(order)).collect();
    (orders, seen)
}

/// The final state of `trace`'s order under a UID it was never seen listed with: a restarted core
/// can end the order first. Asked only when the order is neither listed nor ended under its UID.
fn renumbered_final<'a>(
    finals: impl Iterator<Item = (&'a RetainedOrder, &'a OrderFinal)>,
    trace: &TracedOrder,
) -> Option<&'a OrderFinal> {
    let finals: Vec<_> = finals
        .filter(|(_, last)| same_instant(last.entry_created_ms, trace.entry_created_ms))
        .collect();
    let seen: Vec<Seen> = finals
        .iter()
        .map(|(order, last)| Seen::ended(order, last))
        .collect();
    let index = locate(&seen, trace).ok().flatten()?;
    Some(finals[index].1)
}

impl SessionManager {
    /// Every order the core lists on `market`, finished ones included: what a new order is told
    /// apart from after dispatch.
    ///
    /// Errors:
    ///     The core is not connected or has no order snapshot yet.
    pub fn automation_order_baseline(&self, core: CoreId, market: &str) -> Result<Baseline> {
        Ok(Baseline {
            at_ms: now_unix_ms_i64(),
            orders: self.automation_seen_orders(core, market)?,
        })
    }

    /// Look for the order a dispatched `order_place` created, among the listed orders and those
    /// that ended since: a refused entry is never listed at all.
    ///
    /// Args:
    ///     baseline: [`Self::automation_order_baseline`] taken before dispatch.
    ///
    /// Errors:
    ///     The core is not connected or has no order snapshot.
    pub fn automation_order_bind(
        &self,
        core: CoreId,
        market: &str,
        short: bool,
        strategy: Option<u64>,
        baseline: &Baseline,
    ) -> Result<Bind> {
        let mut seen = self.automation_seen_orders(core, market)?;
        if let Some(data) = self.store().core(core) {
            for (order, last) in data.order_lines.market_finals(market) {
                if last.end.seen_ms >= baseline.at_ms
                    && seen.iter().all(|listed| listed.uid != order.uid)
                {
                    seen.push(Seen::ended(order, last));
                }
            }
        }
        Ok(
            match bind(&seen, market, short, strategy, &baseline.orders) {
                New::One(found) => {
                    let order = TracedOrder {
                        market: market.to_owned(),
                        short,
                        uid: found.uid,
                        entry_created_ms: found.entry_created_ms,
                        core_offset_secs: self.automation_core_offset(core),
                        entry: None,
                        end: None,
                    };
                    // Its quantities, or its end when it is over already.
                    let read = self.automation_order_follow(core, &order);
                    Bind::Found(read.ok().flatten().unwrap_or(order))
                }
                New::None => Bind::Waiting,
                New::Many(n) => Bind::Ambiguous(n),
                New::Unproven => Bind::Unproven,
            },
        )
    }

    /// Find a traced order in the core's live order list. One already seen to end is not looked for:
    /// nothing listed can be it, least of all by its entry's creation.
    ///
    /// Errors:
    ///     The core is not connected or has no order snapshot.
    pub fn automation_order_locate(&self, core: CoreId, trace: &TracedOrder) -> Result<Located> {
        if trace.end.is_some() {
            return Ok(Located::Missing);
        }
        let client = self.automation_client(core)?;
        let snapshot = client.snapshot().context("order snapshot unavailable")?;
        let (orders, seen) = candidates(&snapshot, trace);
        Ok(match locate(&seen, trace) {
            Ok(Some(index)) => {
                let order = orders[index];
                let mut view = super::read::order(order);
                view["review"] = super::read::order_review(order);
                Located::Live {
                    trace: self.reread(core, trace, order, &seen[index]),
                    done: order.job_is_done,
                    view,
                }
            }
            Ok(None) => Located::Missing,
            Err(n) => Located::Ambiguous(n),
        })
    }

    /// Read a traced order again without building its view: what the Station runs after each
    /// change of the order list.
    ///
    /// Returns:
    ///     The trace as the order now stands, under the UID it now has, with its end once the core
    ///     sent the final state. `None` when neither the order nor its end is there, which says
    ///     nothing of how it went: the final state may still be on its way, or was missed.
    ///
    /// Errors:
    ///     The core is not connected or has no order snapshot, and the order did not end under its
    ///     UID: an end under another one is not ours while the order may still rest.
    pub fn automation_order_follow(
        &self,
        core: CoreId,
        trace: &TracedOrder,
    ) -> Result<Option<TracedOrder>> {
        let lines = self.store().core(core).map(|data| &data.order_lines);
        let ended = |last: &OrderFinal| {
            let mut trace = end::ended(trace, last);
            trace.core_offset_secs = trace
                .core_offset_secs
                .or_else(|| self.automation_core_offset(core));
            trace
        };
        if let Some(last) = lines.and_then(|lines| lines.final_state(trace.uid)) {
            return Ok(Some(ended(last)));
        }
        let client = self.automation_client(core)?;
        let snapshot = client.snapshot().context("order snapshot unavailable")?;
        let (orders, seen) = candidates(&snapshot, trace);
        Ok(match locate(&seen, trace) {
            Ok(Some(index)) => Some(self.reread(core, trace, orders[index], &seen[index])),
            Ok(None) => lines
                .and_then(|lines| renumbered_final(lines.market_finals(&trace.market), trace))
                .map(ended),
            Err(_) => None,
        })
    }

    /// `trace` as its listed `order` now stands.
    fn reread(
        &self,
        core: CoreId,
        trace: &TracedOrder,
        order: &moonproto::state::Order,
        seen: &Seen,
    ) -> TracedOrder {
        let mut trace = TracedOrder {
            uid: seen.uid,
            entry_created_ms: seen.entry_created_ms.or(trace.entry_created_ms),
            // An order matched before the core's offset was measured gets it here.
            core_offset_secs: trace
                .core_offset_secs
                .or_else(|| self.automation_core_offset(core)),
            ..trace.clone()
        };
        // A final phase can be listed ahead of the quantities that belong to it.
        let read = (!order.job_is_done)
            .then(|| end::working_entry(order, now_unix_ms_i64()))
            .flatten();
        if let Some(read) = read {
            end::note_entry(&mut trace, read);
        }
        trace
    }

    /// The spellings the core's report may use for `market`: the market name itself and its coin
    /// label, the pair the chart's own trade history reads a market's report rows by.
    pub fn automation_report_coins(&self, core: CoreId, market: &str) -> Vec<String> {
        let label = self.market_source().market_label(core, market).coin;
        let mut coins = vec![market.to_owned()];
        if !label.is_empty() && !label.eq_ignore_ascii_case(market) {
            coins.push(label);
        }
        coins
    }

    /// Every order the core lists on `market`, narrowed to what a trace compares.
    fn automation_seen_orders(&self, core: CoreId, market: &str) -> Result<Vec<Seen>> {
        let client = self.automation_client(core)?;
        let snapshot = client.snapshot().context("order snapshot unavailable")?;
        Ok(snapshot
            .orders()
            .iter()
            .filter(|order| order.market_name == market)
            .map(Seen::of)
            .collect())
    }

    /// The core clock's measured offset east of UTC, in seconds.
    pub fn automation_core_offset(&self, core: CoreId) -> Option<i32> {
        self.store().core(core)?.time_offset.offset_secs
    }
}

#[cfg(test)]
mod tests;
