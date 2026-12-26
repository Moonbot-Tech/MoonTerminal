//! Pure ready-core and unfinished-market selection.

use moon_core::feed::{ConnStatus, OrderRow};
use moon_core::session::CoreId;

/// Cores a "cancel buys on all cores" press addresses, and how many it skipped as offline.
///
/// Args:
///     statuses: Every core the store holds, with its connection status.
///
/// Returns:
///     The `Ready` cores, sorted so the requests go out in a stable order, and the count of the rest.
pub(super) fn ready_cores(
    statuses: impl Iterator<Item = (CoreId, ConnStatus)>,
) -> (Vec<CoreId>, usize) {
    let mut offline = 0;
    let mut ready: Vec<CoreId> = statuses
        .filter_map(|(core, status)| match status {
            ConnStatus::Ready => Some(core),
            _ => {
                offline += 1;
                None
            }
        })
        .collect();
    ready.sort_unstable();
    (ready, offline)
}

/// Markets a "cancel all buys" press addresses: every market of the snapshot that still carries an
/// order the core has not finished with.
///
/// Nothing narrower on purpose. The per-market path this feeds (`feed::trade::cancel_market_buys`)
/// picks the entry-phase orders itself, by the wire's own `OrderWorkerStatus`, so a market listed
/// here that only holds a position costs one no-op core command and nothing on the wire. The gate
/// this replaces required `pending` — a pending buy CONDITION, which moonproto keeps only while
/// `status == None` and clears the moment the order is placed — so an ordinary limit buy resting
/// on the exchange never qualified, and the hotkey sent nothing exactly when the trader had real
/// buys to pull. Shorts were excluded by the same gate; Moonbot's action is "cancel all buy orders
/// on all markets", pendings included, both sides, and the per-market button already does both.
///
/// Args:
///     orders: The core's retained order rows.
///
/// Returns:
///     The distinct markets, sorted, so the requests go out in a stable order.
pub(super) fn cancel_all_buys_markets(orders: &[OrderRow]) -> Vec<String> {
    let markets: std::collections::BTreeSet<&str> = orders
        .iter()
        .filter(|o| !o.job_is_done)
        .map(|o| o.market.as_str())
        .collect();
    markets.into_iter().map(str::to_owned).collect()
}

/// Stop-loss prices a position's closing orders hold right now, one per side, for the Assets
/// `Order` button to carry onto the order the core puts in their place.
///
/// That button sends `TDoClosePositionCommand` with `market_sell=false`, and the core answers by
/// cancelling every sell order of the market and placing one limit close for the whole position —
/// built from a freshly reset order form, so with its stop-loss OFF (Moonbot `DoClosePosition` →
/// `OnSellStart` → `TDorderForm.InitValues`). A trader who had a stop on the position was left
/// without one until the position closed (reported 2026-12-04).
///
/// Only an order holding the position counts (`filled`): before the fill `sl_on` may still be the
/// strategy's promise rather than a stop the order has, and the core's close has nothing to replace
/// there anyway. A stop switched off, or one with no usable price, carries nothing — the new order
/// then stays exactly as the core makes it. When several orders of one side each hold a stop (a
/// position built from more than one entry), the tightest one is kept: the highest for a long, the
/// lowest for a short, so no part of the position ends up less protected than it was.
///
/// Args:
///     orders: The core's retained order rows.
///     market: Core market name the close command addresses.
///
/// Returns:
///     `(is_short, stop price)` for each side that had a stop, long first.
pub(super) fn position_stops_to_carry(orders: &[OrderRow], market: &str) -> Vec<(bool, f64)> {
    let mut sides: [Option<f64>; 2] = [None, None];
    for order in orders
        .iter()
        .filter(|o| o.market == market && !o.job_is_done && o.filled && o.sl_on && !o.pending)
    {
        let Some(price) = order.stop_loss.filter(|p| p.is_finite() && *p > 0.0) else {
            continue;
        };
        let slot = &mut sides[usize::from(order.is_short)];
        *slot = Some(match *slot {
            None => price,
            Some(held) if order.is_short => held.min(price),
            Some(held) => held.max(price),
        });
    }
    [false, true]
        .into_iter()
        .filter_map(|short| sides[usize::from(short)].map(|price| (short, price)))
        .collect()
}

/// Join needs two active real sells on one side. Further strategy restrictions are
/// enforced by the core. A zone, unlike Join, carries its own implicit side on the wire.
pub(super) fn join_side(orders: &[OrderRow], market: &str) -> Option<bool> {
    let mut count = [0, 0];
    for row in orders {
        if row.market == market
            && row.status == "SellSet"
            && !row.job_is_done
            && !row.immune_for_clicks
            && !row.emulator
        {
            count[usize::from(row.is_short)] += 1;
        }
    }
    match count.map(|n| n >= 2) {
        [true, false] => Some(false),
        [false, true] => Some(true),
        _ => None,
    }
}
