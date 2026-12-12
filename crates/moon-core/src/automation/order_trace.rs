//! Link an automation `order_place` to the order the core created, and find that order again.
//!
//! MoonProto does not echo the client order ID in the order stream, so the created order is
//! recognised by what the request fixed: it is the one order on the requested market and side that
//! was not there before dispatch. From then on the server UID names it inside that core process.
//! A restarted core may renumber its orders, so the order is then found by its entry's creation
//! time, which the core saves with the order and restores unchanged.

use anyhow::{Context, Result};
use serde_json::Value;

use crate::session::{CoreId, SessionManager};
use crate::station_api::mcp::TracedOrder;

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
    /// The core finished with the order; nothing re-places its entry any more.
    pub(crate) done: bool,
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
            done: order.job_is_done,
        }
    }
}

/// Where the search for a just-dispatched order stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Bind {
    /// No new order on the market and side yet.
    Waiting,
    /// Exactly one new order: this one.
    Found(TracedOrder),
    /// This many new orders appeared: which one the request created cannot be told.
    Ambiguous(usize),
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

/// Pick the order a dispatch created: new since `baseline`, on the market and side, and with the
/// requested strategy when one was named (with none named an older core may attach Manual, so the
/// strategy is then left open).
pub(crate) fn bind(
    seen: &[Seen],
    market: &str,
    short: bool,
    strategy: Option<u64>,
    baseline: &[u64],
) -> Result<(u64, Option<i64>), usize> {
    let mut found = seen.iter().filter(|order| {
        order.market == market
            && order.short == short
            && strategy.is_none_or(|id| order.strategy == id)
            && !baseline.contains(&order.uid)
    });
    match (found.next(), found.next()) {
        (None, _) => Err(0),
        (Some(order), None) => Ok((order.uid, order.entry_created_ms)),
        (Some(_), Some(_)) => Err(2 + found.count()),
    }
}

/// Find a traced order in `seen`. In the core process that created it the UID names it; in
/// another one only the entry's creation instant does, and an order without one cannot be told
/// from another on the same market and side.
///
/// Returns:
///     The index of the order in `seen`, `Ok(None)` when none fits, or `Err(n)` for `n` that fit.
pub(crate) fn locate(
    seen: &[Seen],
    trace: &TracedOrder,
    same_process: bool,
) -> Result<Option<usize>, usize> {
    let fits = |order: &Seen| {
        order.market == trace.market
            && order.short == trace.short
            && if same_process {
                order.uid == trace.uid
            } else {
                matches!((order.entry_created_ms, trace.entry_created_ms),
                    (Some(seen), Some(traced)) if (seen - traced).abs() <= SAME_INSTANT_MS)
            }
    };
    let mut found = seen.iter().enumerate().filter(|(_, order)| fits(order));
    match (found.next(), found.next()) {
        (None, _) => Ok(None),
        (Some((index, _)), None) => Ok(Some(index)),
        (Some(_), Some(_)) => Err(2 + found.count()),
    }
}

impl SessionManager {
    /// The UIDs of every order the core lists on `market`, finished ones included: what a new
    /// order is told apart from after dispatch.
    ///
    /// Errors:
    ///     The core is not connected or has no order snapshot yet.
    pub fn automation_order_baseline(&self, core: CoreId, market: &str) -> Result<Vec<u64>> {
        Ok(self
            .automation_seen_orders(core, market)?
            .into_iter()
            .map(|order| order.uid)
            .collect())
    }

    /// Look for the order a dispatched `order_place` created.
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
        baseline: &[u64],
    ) -> Result<Bind> {
        let seen = self.automation_seen_orders(core, market)?;
        Ok(match bind(&seen, market, short, strategy, baseline) {
            Ok((uid, entry_created_ms)) => Bind::Found(TracedOrder {
                market: market.to_owned(),
                short,
                uid,
                entry_created_ms,
                core_offset_secs: self.automation_core_offset(core),
            }),
            Err(0) => Bind::Waiting,
            Err(n) => Bind::Ambiguous(n),
        })
    }

    /// Find a traced order in the core's live order list.
    ///
    /// Args:
    ///     same_process: The core process is the one that created the order, so its UID still
    ///         names it. Otherwise only its entry creation does.
    ///
    /// Errors:
    ///     The core is not connected or has no order snapshot.
    pub fn automation_order_locate(
        &self,
        core: CoreId,
        trace: &TracedOrder,
        same_process: bool,
    ) -> Result<Located> {
        let client = self.automation_client(core)?;
        let snapshot = client.snapshot().context("order snapshot unavailable")?;
        let orders: Vec<_> = snapshot
            .orders()
            .iter()
            .filter(|order| order.market_name == trace.market)
            .collect();
        let seen: Vec<Seen> = orders.iter().map(|order| Seen::of(order)).collect();
        Ok(match locate(&seen, trace, same_process) {
            Ok(Some(index)) => {
                let order = orders[index];
                let mut view = super::read::order(order);
                view["review"] = super::read::order_review(order);
                Located::Live {
                    trace: TracedOrder {
                        uid: order.uid,
                        entry_created_ms: seen[index].entry_created_ms.or(trace.entry_created_ms),
                        core_offset_secs: trace
                            .core_offset_secs
                            .or_else(|| self.automation_core_offset(core)),
                        ..trace.clone()
                    },
                    done: order.job_is_done,
                    view,
                }
            }
            Ok(None) => Located::Missing,
            Err(n) => Located::Ambiguous(n),
        })
    }

    /// Keep a traced order's entry creation current in the core process that created it, without
    /// building the order's view: what the Station runs after each change of the order list.
    ///
    /// Returns:
    ///     The trace as the order now stands and whether the core finished with it, or `None`
    ///     once the order left the list. Either end means nothing can re-place the entry.
    ///
    /// Errors:
    ///     The core is not connected or has no order snapshot.
    pub fn automation_order_follow(
        &self,
        core: CoreId,
        trace: &TracedOrder,
    ) -> Result<Option<(TracedOrder, bool)>> {
        let seen = self.automation_seen_orders(core, &trace.market)?;
        Ok(match locate(&seen, trace, true) {
            Ok(Some(index)) => Some((
                TracedOrder {
                    entry_created_ms: seen[index].entry_created_ms.or(trace.entry_created_ms),
                    // An order matched before the core's offset was measured gets it here.
                    core_offset_secs: trace
                        .core_offset_secs
                        .or_else(|| self.automation_core_offset(core)),
                    ..trace.clone()
                },
                seen[index].done,
            )),
            _ => None,
        })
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
    fn automation_core_offset(&self, core: CoreId) -> Option<i32> {
        self.store().core(core)?.time_offset.offset_secs
    }
}

#[cfg(test)]
mod tests;
