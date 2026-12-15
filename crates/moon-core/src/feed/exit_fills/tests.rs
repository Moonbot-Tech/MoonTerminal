//! Event-time regressions without constructing MoonProto's private order internals.

use super::*;
use moonproto::ReportFieldValue;

const CORE_A: u64 = 7;
const FIELDS: Fields = Fields {
    uid: 1,
    coin: 2,
    short: 3,
    price: 4,
    qty: 5,
    close: Some(6),
};

impl ExitFillTracker {
    /// Simulate a fresh archive without consulting the machine's live order history.
    fn observe_order(
        &mut self,
        order: Observation<'_>,
        removed: bool,
        now_ms: i64,
        out: &mut Vec<FillEvent>,
    ) {
        self.track_order(order, removed, now_ms, out, |_, _| Ok(None));
    }
}

/// An entered short with a working take and no exit executions yet.
fn order() -> Observation<'static> {
    Observation {
        uid: 42,
        coin: "XALPHA",
        is_short: true,
        entry_filled: true,
        entry_price: 0.97420,
        entry_qty: 1524.0,
        leg: Leg {
            id: 10,
            quantity: 1524.0,
            remaining: 1524.0,
            mean_price: 0.0,
        },
        actual_price: 0.94940,
        sell_price: 0.95000,
    }
}

/// A real wire row uses sorted field indices for binary search.
fn row(values: &[(u16, ReportValue)]) -> ReportRow {
    ReportRow {
        rec_id: 99,
        fields: values
            .iter()
            .map(|(index, value)| ReportFieldValue {
                field_index: *index,
                value: value.clone(),
            })
            .collect(),
    }
}

/// Report identity and entry fields are independent of the order UID and exit price.
fn report() -> ReportRow {
    row(&[
        (1, ReportValue::Integer(-72)),
        (2, ReportValue::Text("XALPHA".into())),
        (3, ReportValue::Integer(1)),
        (4, ReportValue::Float(0.97420)),
        (5, ReportValue::Float(1524.0)),
        (6, ReportValue::Integer(500)),
    ])
}

/// Repeated snapshots must neither duplicate executions nor replace the observed price.
#[test]
fn remainder_drops_become_fills() {
    let mut tracker = ExitFillTracker::new(CORE_A);
    let mut order = order();
    let mut out = Vec::new();
    tracker.observe_order(order, false, 100, &mut out);
    order.leg.remaining = 1000.0;
    tracker.observe_order(order, false, 110, &mut out);
    tracker.observe_order(order, false, 120, &mut out);
    order.actual_price = 0.0;
    order.leg.remaining = 800.0;
    tracker.observe_order(order, false, 130, &mut out);
    let [
        FillEvent::OrderOpened {
            key,
            coin,
            is_short,
            entry_price,
            entry_qty,
        },
        FillEvent::Fill {
            key: first,
            fill: a,
        },
        FillEvent::Fill {
            key: second,
            fill: b,
        },
    ] = out.as_slice()
    else {
        panic!("one opening and two executions expected: {out:?}");
    };
    assert_eq!(
        (key.core_uid, key.order_uid, key.opened_ms),
        (CORE_A, 42, 100)
    );
    assert_eq!((first, second), (key, key));
    assert_eq!(coin, "XALPHA");
    assert!(*is_short);
    assert_eq!((*entry_price, *entry_qty), (0.97420, 1524.0));
    assert_eq!((a.seq, a.t_ms, a.qty, a.price), (0, 110, 524.0, 0.94940));
    assert_eq!((b.seq, b.t_ms, b.qty, b.price), (1, 130, 200.0, 0.95000));
}

/// A reconnect snapshot cannot date executions that happened before it arrived.
#[test]
fn first_sighting_part_filled_is_baseline() {
    let mut tracker = ExitFillTracker::new(CORE_A);
    let mut order = order();
    let mut out = Vec::new();
    order.leg.remaining = 766.0;
    tracker.observe_order(order, false, 10, &mut out);
    assert!(matches!(out.as_slice(), [FillEvent::OrderOpened { .. }]));
    order.leg.remaining = 600.0;
    tracker.observe_order(order, false, 20, &mut out);
    assert!(matches!(&out[1], FillEvent::Fill { fill, .. } if fill.qty == 166.0 && fill.seq == 0));
}

/// A second execution at 13 moves the mean of two units at 10 and one at 13 to 11.
#[test]
fn price_from_mean_price_delta() {
    let mut tracker = ExitFillTracker::new(CORE_A);
    let mut order = order();
    let mut out = Vec::new();
    tracker.observe_order(order, false, 10, &mut out);
    order.leg.remaining -= 2.0;
    order.leg.mean_price = 10.0;
    tracker.observe_order(order, false, 20, &mut out);
    order.leg.remaining -= 1.0;
    order.leg.mean_price = 11.0;
    tracker.observe_order(order, false, 30, &mut out);
    assert!(matches!(&out[1], FillEvent::Fill { fill, .. } if fill.price == 10.0));
    assert!(matches!(&out[2], FillEvent::Fill { fill, .. } if fill.price == 13.0));
}

/// A restart must continue the original sequence without inserting another opening.
#[test]
fn restart_resumes_unlinked_key() {
    let mut tracker = ExitFillTracker::new(CORE_A);
    let mut order = order();
    let mut out = Vec::new();
    let key = OrderKey {
        core_uid: CORE_A,
        order_uid: 42,
        opened_ms: 10,
    };
    order.leg.remaining = 766.0;
    tracker.track_order(order, false, 50, &mut out, |core, uid| {
        assert_eq!((core, uid), (CORE_A, 42));
        Ok(Some((key, 3)))
    });
    order.leg.remaining = 0.0;
    tracker.track_order(order, true, 60, &mut out, |_, _| panic!("repeated lookup"));
    let [FillEvent::Fill { key: resumed, fill }] = out.as_slice() else {
        panic!("one new execution expected: {out:?}");
    };
    assert_eq!(*resumed, key);
    assert_eq!((fill.seq, fill.qty, fill.t_ms), (3, 766.0, 60));
}

/// A replacement starts at its own quantity even if its first observation is already closed.
#[test]
fn leg_replacement_take_then_panic() {
    let mut tracker = ExitFillTracker::new(CORE_A);
    let mut order = order();
    let mut out = Vec::new();
    tracker.observe_order(order, false, 5, &mut out);
    order.leg.remaining = 766.0;
    tracker.observe_order(order, false, 10, &mut out);
    order.leg.quantity = 0.0;
    order.leg.remaining = 0.0;
    tracker.observe_order(order, false, 20, &mut out);
    order.leg = Leg {
        id: 11,
        quantity: 766.0,
        remaining: 0.0,
        mean_price: 0.0,
    };
    order.actual_price = 0.97;
    tracker.observe_order(order, true, 30, &mut out);
    let [
        _,
        FillEvent::Fill { fill: take, .. },
        FillEvent::Fill { fill: panic, .. },
    ] = out.as_slice()
    else {
        panic!("replacement lost or duplicated a piece: {out:?}");
    };
    assert_eq!((take.qty, take.price), (758.0, 0.94940));
    assert_eq!((panic.seq, panic.qty, panic.price), (1, 766.0, 0.97));
    assert!(matches!(out[0], FillEvent::OrderOpened { .. }));

    // A replacement sized below the previous remainder must not inherit that remainder.
    order.uid = 43;
    order.leg = Leg {
        id: 20,
        quantity: 1524.0,
        remaining: 1524.0,
        mean_price: 0.0,
    };
    tracker.observe_order(order, false, 40, &mut out);
    order.leg = Leg {
        id: 21,
        quantity: 500.0,
        remaining: 500.0,
        mean_price: 0.0,
    };
    tracker.observe_order(order, false, 45, &mut out);
    order.leg.remaining = 300.0;
    tracker.observe_order(order, false, 50, &mut out);
    assert!(matches!(&out[4], FillEvent::Fill { fill, .. } if fill.qty == 200.0));
}

/// Disappearance is not evidence that the final residual traded at the old price.
#[test]
fn missed_final_fill_leaves_remainder_unrecorded() {
    let mut tracker = ExitFillTracker::new(CORE_A);
    let mut out = Vec::new();
    let mut order = order();
    tracker.observe_order(order, false, 10, &mut out);
    order.leg.remaining = 766.0;
    tracker.observe_order(order, false, 20, &mut out);
    tracker.observe_order(order, true, 30, &mut out);
    assert_eq!(out.len(), 2);
    assert!(matches!(&out[1], FillEvent::Fill { fill, .. } if fill.qty == 758.0));
}

/// A partial close can borrow open fields and link a removed order until the grace deadline.
#[test]
fn unique_match_links_report_uid() {
    let mut tracker = ExitFillTracker::new(CORE_A);
    tracker.fields = Some(FIELDS);
    let mut out = Vec::new();
    tracker.observe_order(order(), false, 100, &mut out);
    tracker.on_page_row(&row(&[
        (1, ReportValue::Integer(-72)),
        (2, ReportValue::Text("XALPHA".into())),
        (3, ReportValue::Integer(1)),
        (4, ReportValue::Float(0.97420 + 1e-10)),
    ]));
    tracker.observe_order(order(), true, 150, &mut out);
    let close = row(&[
        (5, ReportValue::Float(1524.0)),
        (6, ReportValue::Integer(500)),
    ]);
    let link = tracker.on_report_row(&close, 150 + GRACE_MS - 1);
    assert!(matches!(
        link,
        Some(FillEvent::Link { key, report_uid: -72 })
            if key.core_uid == CORE_A && key.order_uid == 42 && key.opened_ms == 100
    ));
    assert!(
        tracker
            .on_report_row(&report(), 150 + GRACE_MS - 1)
            .is_none()
    );
}

/// A live candidate and a removed one are ambiguous even when the core has reused the UID.
#[test]
fn ambiguous_match_links_nothing() {
    let mut tracker = ExitFillTracker::new(CORE_A);
    tracker.fields = Some(FIELDS);
    let mut out = Vec::new();
    tracker.observe_order(order(), false, 50, &mut out);
    tracker.observe_order(order(), true, 100, &mut out);
    tracker.observe_order(order(), false, 110, &mut out);
    assert!(tracker.on_report_row(&report(), 120).is_none());
    let mut wrong = report();
    wrong.fields[3].value = ReportValue::Float(0.97421);
    assert!(tracker.on_report_row(&wrong, 100 + GRACE_MS).is_none());
    wrong = report();
    wrong.fields[2].value = ReportValue::Integer(0);
    assert!(tracker.on_report_row(&wrong, 100 + GRACE_MS).is_none());
    assert!(matches!(
        tracker.on_report_row(&report(), 100 + GRACE_MS),
        Some(FillEvent::Link { key, .. }) if key.opened_ms == 110
    ));
}

/// An unfilled entry cannot account for either an apparent drop or a report.
#[test]
fn no_fill_without_entry_filled() {
    let mut tracker = ExitFillTracker::new(CORE_A);
    tracker.fields = Some(FIELDS);
    let mut order = order();
    order.entry_filled = false;
    let mut out = Vec::new();
    tracker.observe_order(order, false, 10, &mut out);
    order.leg.remaining = 0.0;
    tracker.observe_order(order, true, 20, &mut out);
    assert!(out.is_empty());
    assert!(tracker.on_report_row(&report(), 30).is_none());
}
