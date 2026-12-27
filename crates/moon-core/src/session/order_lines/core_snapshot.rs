//! An [`OrderLineStore`] built from the order lines a core's chart still keeps on one market.
//!
//! The live store holds what this terminal saw while it ran. The core keeps more: its own last
//! lines per market, saved with the market across its restarts, including a buy that was moved
//! for hours and cancelled with nothing filled. This builds those into the same store type, so
//! the chart draws them through the geometry a live closed order takes: the main segment as the
//! straight line, the price-move figure as its repricing path.
//!
//! Only what the live store does not already draw is built. A leg that is still working streams
//! live, and a leg whose order the live store retains is drawn from there; painting either again
//! from the snapshot would double the line.

use std::collections::{HashMap, HashSet};

use super::archived::archived_line;
use super::{LineKind, LineTrace, OrderCloseReason, OrderLineStore, RetainedOrder};
use crate::feed::{ArchivedLineKind, CoreLineSegment, CoreOrderLines};

impl OrderLineStore {
    /// Build a store holding the core's kept lines for one market that `live` does not draw.
    ///
    /// A segment and the figure of the same order leg — paired by the core's native leg id and
    /// order type — become one closed order: the figure's path when the core kept one, otherwise
    /// a straight line at the leg's price from its creation to its close, which is all a simple
    /// cancelled order has. A figure whose segment the core no longer sent becomes an order of its
    /// own, closed at its last point.
    ///
    /// Args:
    ///     snapshot: The core's answer for the market.
    ///     live: The session's live store for the same core.
    ///     cancelled_only: Keep only legs the core says were cancelled. In the Moonbot-lines trade
    ///         style the report archive already draws every filled trade, so this layer adds only
    ///         what no trade covers; a figure without a segment cannot say which it was and goes,
    ///         unless the answer carries no segments at all. A buy that partly filled before its
    ///         cancel is drawn by both layers: the core flags it cancelled and the report has its
    ///         trade, and nothing in either tells the two apart.
    ///
    /// Returns:
    ///     A store whose `rev` is nonzero, so a chart that compares revisions sees it arrive.
    pub fn core_snapshot(
        snapshot: &CoreOrderLines,
        live: &OrderLineStore,
        cancelled_only: bool,
    ) -> Self {
        let mut store = Self::default();
        let drawn_live = |uid: Option<u64>| uid.is_some_and(|uid| live.orders.contains_key(&uid));
        // Every segment, kept or not: a figure paired with a skipped segment is skipped with it.
        let segments: HashMap<(i64, ArchivedLineKind), &CoreLineSegment> = snapshot
            .segments
            .iter()
            .map(|segment| ((segment.native_order_id, segment.kind), segment))
            .collect();
        let mut paired: HashSet<(i64, ArchivedLineKind)> = HashSet::new();
        let mut uid = 0u64;
        for figure in &snapshot.figures {
            let key = (figure.native_order_id, figure.trace.kind);
            let segment = segments.get(&key).copied();
            if segment.is_some() {
                paired.insert(key);
            }
            let skip = drawn_live(figure.order_uid)
                || segment.is_some_and(|segment| {
                    !segment.closed
                        || drawn_live(segment.order_uid)
                        || (cancelled_only && !segment.canceled)
                })
                // Unpaired while the answer HAS segments: which it was cannot be told. An answer
                // of figures only (an older snapshot format) keeps them, or it would draw nothing.
                || (cancelled_only && segment.is_none() && !snapshot.segments.is_empty());
            if skip {
                continue;
            }
            uid += 1;
            let line = archived_line(&figure.trace);
            let first_ms = figure.trace.points.first().map_or(0.0, |p| p.0);
            let last_ms = figure.trace.points.last().map_or(first_ms, |p| p.0);
            let order = match segment {
                Some(segment) => {
                    let close_ms = segment.close_ms.unwrap_or(last_ms);
                    let mut order = closed_order(
                        &snapshot.market,
                        uid,
                        segment.create_ms.min(first_ms),
                        close_ms,
                        segment.is_short,
                        close_reason(segment),
                    );
                    order.lines[line_kind(segment.kind) as usize] = line;
                    order
                }
                None => {
                    let mut order = closed_order(
                        &snapshot.market,
                        uid,
                        first_ms,
                        last_ms,
                        false,
                        OrderCloseReason::Unknown,
                    );
                    order.lines[line_kind(figure.trace.kind) as usize] = line;
                    order
                }
            };
            store.insert_closed(order);
        }
        // Segments without a figure: an order that never moved, a cancelled buy among them.
        for segment in &snapshot.segments {
            let key = (segment.native_order_id, segment.kind);
            if paired.contains(&key)
                || !segment.closed
                || drawn_live(segment.order_uid)
                || (cancelled_only && !segment.canceled)
            {
                continue;
            }
            uid += 1;
            let close_ms = segment.close_ms.unwrap_or(segment.create_ms);
            let mut order = closed_order(
                &snapshot.market,
                uid,
                segment.create_ms,
                close_ms,
                segment.is_short,
                close_reason(segment),
            );
            order.lines[line_kind(segment.kind) as usize] = LineTrace {
                steps: vec![(segment.create_ms, segment.price as f32)],
                server_points: Vec::new(),
                tmp_point: None,
                server_stop_price: None,
                server_stop_time_ms: None,
                off_ms: None,
            };
            store.insert_closed(order);
        }
        store.rev = 1;
        store
    }
}

/// The chart's line kind for an entry or an exit leg.
fn line_kind(kind: ArchivedLineKind) -> LineKind {
    match kind {
        ArchivedLineKind::Entry => LineKind::Buy,
        ArchivedLineKind::Exit => LineKind::Sell,
    }
}

/// How the core says a leg ended.
fn close_reason(segment: &CoreLineSegment) -> OrderCloseReason {
    if segment.canceled {
        OrderCloseReason::Cancel
    } else {
        OrderCloseReason::Filled
    }
}

/// A closed order with no lines yet; the caller hangs the snapshot's line on it.
///
/// A cancelled leg keeps a zero fill, as a live order cancelled unfilled does, so it takes the
/// same colour; a filled one is complete.
fn closed_order(
    market: &str,
    uid: u64,
    create_ms: f64,
    close_ms: f64,
    is_short: bool,
    reason: OrderCloseReason,
) -> RetainedOrder {
    RetainedOrder {
        uid,
        target: uid.into(),
        market: market.to_owned(),
        strat_id: 0,
        strat_name: String::new(),
        is_short,
        emulator: false,
        first_entry_price: 0.0,
        size: 0.0,
        remaining_size: 0.0,
        fill_pct: if reason == OrderCloseReason::Cancel {
            0.0
        } else {
            100.0
        },
        chart_num: 0,
        pending: false,
        panic_sell: false,
        immune_for_clicks: false,
        is_moon_shot: false,
        corridor_price_down: 0.0,
        corridor_price_up: 0.0,
        create_ms,
        entry_fill_ms: None,
        closed_ms: Some(close_ms.max(create_ms)),
        closed_reason: Some(reason),
        closed_store_ms: Some(close_ms.max(create_ms)),
        closed_rev: Some(1),
        final_state: None,
        last_seen_ms: close_ms.max(create_ms),
        seen_generation: 0,
        correction_gen: 0,
        seq: uid,
        lines: Default::default(),
        liq: None,
        subject: false,
    }
}

#[cfg(test)]
mod tests;
