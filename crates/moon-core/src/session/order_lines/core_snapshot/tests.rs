use super::*;
use crate::feed::{ArchivedOrderTrace, CoreLineFigure};

const MARKET: &str = "ACEUSDT";

/// A closed entry segment of leg `native`.
fn segment(native: i64, uid: Option<u64>, canceled: bool) -> CoreLineSegment {
    CoreLineSegment {
        order_uid: uid,
        native_order_id: native,
        kind: ArchivedLineKind::Entry,
        closed: true,
        canceled,
        is_short: false,
        create_ms: 1_000.0,
        close_ms: Some(9_000.0),
        price: 2.0,
    }
}

/// An entry figure of leg `native` that moved from 1.5 to 1.8.
fn figure(native: i64, uid: Option<u64>) -> CoreLineFigure {
    CoreLineFigure {
        order_uid: uid,
        native_order_id: native,
        trace: ArchivedOrderTrace {
            own: true,
            kind: ArchivedLineKind::Entry,
            stop_price: None,
            stop_time_ms: None,
            points: vec![
                (1_000.0, 1.5),
                (2_000.0, 1.5),
                (2_000.0, 1.8),
                (2_000.0, 1.8),
            ],
        },
    }
}

/// The live store of a terminal that saw order `uid` itself.
fn live_with(uid: u64) -> OrderLineStore {
    let mut live = OrderLineStore::default();
    live.orders.insert(
        uid,
        closed_order(MARKET, uid, 0.0, 1.0, false, OrderCloseReason::Cancel),
    );
    live
}

/// A segment and its figure become one cancelled order drawn on the figure's path; a lone
/// cancelled segment is a straight line at its price; an open leg and a leg the live store holds
/// are left to the live pass.
#[test]
fn the_snapshot_draws_only_what_the_live_store_does_not() {
    let mut open = segment(4, Some(44), false);
    open.closed = false;
    open.close_ms = None;
    let snapshot = CoreOrderLines {
        market: MARKET.to_string(),
        segments: vec![
            segment(1, None, true),
            segment(2, None, true),
            open,
            segment(3, Some(33), false),
        ],
        figures: vec![figure(1, None), figure(4, Some(44)), figure(3, Some(33))],
    };

    let store = OrderLineStore::core_snapshot(&snapshot, &live_with(33), false);

    let mut orders: Vec<&RetainedOrder> = store.orders.values().collect();
    orders.sort_by_key(|order| order.uid);
    assert_eq!(
        orders.len(),
        2,
        "legs 3 (live) and 4 (open) are not drawn again"
    );

    let moved = orders[0];
    let line = &moved.lines[LineKind::Buy as usize];
    assert_eq!(line.server_points.len(), 4, "leg 1 keeps its move path");
    assert_eq!(moved.closed_reason, Some(OrderCloseReason::Cancel));
    assert_eq!(moved.closed_ms, Some(9_000.0));

    let straight = orders[1];
    let line = &straight.lines[LineKind::Buy as usize];
    assert!(line.server_points.is_empty(), "leg 2 never moved");
    assert_eq!(line.steps, vec![(1_000.0, 2.0)]);
    assert_eq!(straight.fill_pct, 0.0, "a cancelled leg keeps a zero fill");
    assert_ne!(store.rev, 0);

    // In the Moonbot-lines trade style the archive draws the filled trades; only the cancelled
    // legs are this layer's then.
    let mut filled = segment(5, None, false);
    filled.native_order_id = 5;
    let mixed = CoreOrderLines {
        market: MARKET.to_string(),
        segments: vec![segment(2, None, true), filled],
        figures: Vec::new(),
    };
    let cancelled_only = OrderLineStore::core_snapshot(&mixed, &OrderLineStore::default(), true);
    assert_eq!(cancelled_only.orders.len(), 1);
    assert!(
        cancelled_only
            .orders
            .values()
            .all(|order| order.closed_reason == Some(OrderCloseReason::Cancel))
    );
}
