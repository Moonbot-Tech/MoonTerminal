use super::*;

/// Collect the open-position figures for every basis in ONE pass over a market's orders.
///
/// Keep only mark-independent sums. `order_math::pnl_at_mark` uses each row's
/// resolved entry and side. The chart applies the same mark to every leg,
/// including a long and a short on the same market.
///
/// Args:
///     rows: The core's order rows, unfiltered.
///     market: Market key the pane is showing.
///
/// Returns:
///     Figures indexed by [`basis_index`], and the strategy name of the newest open order.
pub(in crate::chartdx) fn collect_open_stats(
    rows: &[moon_core::feed::OrderRow],
    market: &str,
) -> ([BasisStats; 3], String) {
    let mut out = [BasisStats::default(); 3];
    // Newest wins: uid increases with creation, so the caption names the strategy that acted last.
    let mut newest: Option<(u64, &str)> = None;
    for row in rows.iter().filter(|r| r.market == market && !r.job_is_done) {
        if !row.strat_name.is_empty() && newest.is_none_or(|(uid, _)| row.uid > uid) {
            newest = Some((row.uid, row.strat_name.as_str()));
        }
        let qty = position_qty(row).filter(|q| q.is_finite());
        let fill = position_since(row);
        for basis in PnlBasis::ALL {
            if !basis.accepts(row.emulator) {
                continue;
            }
            let s = &mut out[basis_index(basis)];
            s.open_orders += 1;
            let Some(qty) = qty else { continue };
            if let Some(fill) = fill {
                s.position_since_ms = Some(s.position_since_ms.map_or(fill, |held| held.min(fill)));
            }
            let signed = if row.is_short { -qty } else { qty };
            s.pos_size += signed;
            s.exposure_qty += qty;
            if row.buy_price.is_finite() && row.buy_price > 0.0 {
                s.priced_qty += signed;
                s.signed_spent += signed * row.buy_price;
                s.spent += qty * row.buy_price;
            }
        }
    }
    let strategy = newest.map(|(_, name)| name.to_string()).unwrap_or_default();
    (out, strategy)
}

/// When this order's position was entered, Unix ms, or `None` when it holds none or states no fill.
///
/// The `> 1.0` test is the wire's own "unknown" convention for these times (`0` means the core sent
/// none), the one the order-line store applies to the same field. A non-finite value is refused
/// before the cast, which would otherwise turn it into a confident epoch or `i64::MAX`.
///
/// Shared with the order-line ages (`order_age::position_fills`), so the caption and each order's
/// own line agree on which orders hold a position and since when.
pub(super) fn position_since(row: &moon_core::feed::OrderRow) -> Option<i64> {
    position_qty(row)?;
    let fill = row.entry_fill_time_ms;
    (fill.is_finite() && fill > 1.0).then_some(fill as i64)
}
