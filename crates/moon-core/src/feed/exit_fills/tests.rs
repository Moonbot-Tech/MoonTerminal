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
        self.track_order(order, removed, now_ms, out, |_, _, _| Ok(None));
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
            identity:
                Identity {
                    coin,
                    is_short,
                    entry_price,
                    entry_qty,
                },
        },
        FillEvent::Fill {
            key: first,
            fill: a,
            ..
        },
        FillEvent::Fill {
            key: second,
            fill: b,
            ..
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

/// A first partial belongs at observation time, before the next remainder drop.
#[test]
fn first_partial_precedes_later_execution() {
    let mut tracker = ExitFillTracker::new(CORE_A);
    let mut order = order();
    let mut out = Vec::new();
    order.leg.remaining = 766.0;
    order.leg.mean_price = 10.0;
    tracker.observe_order(order, false, 10, &mut out);
    order.leg.remaining = 600.0;
    tracker.observe_order(order, false, 20, &mut out);
    assert!(matches!(out.as_slice(), [FillEvent::OrderOpened { .. },
        FillEvent::Fill { fill: a, .. }, FillEvent::Fill { fill: b, .. }]
        if (a.qty, a.price, a.t_ms, a.seq) == (758.0, 10.0, 10, 0)
            && (b.qty, b.seq) == (166.0, 1)));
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
    tracker.track_order(order, false, 50, &mut out, |core, uid, _| {
        assert_eq!((core, uid), (CORE_A, 42));
        Ok(Some(Resume {
            key,
            leg: None,
            next_seq: 3,
            report_uid: None,
        }))
    });
    order.leg.remaining = 0.0;
    tracker.track_order(order, true, 60, &mut out, |_, _, _| {
        panic!("repeated lookup")
    });
    let [
        FillEvent::Fill {
            key: resumed, fill, ..
        },
    ] = out.as_slice()
    else {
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
    assert!(
        matches!(out.as_slice(), [FillEvent::OrderOpened {..}, FillEvent::Fill {fill,..}, FillEvent::End {last_seq:0,..}] if fill.qty == 758.0)
    );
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
    if let Some(FillEvent::Link { committed, .. }) = &link {
        committed.store(true, Ordering::Release);
    }
    assert!(matches!(
        link,
        Some(FillEvent::Link { key, report_uid: -72, .. })
            if key.core_uid == CORE_A && key.order_uid == 42 && key.opened_ms == 100
    ));
    assert!(
        tracker
            .on_report_row(&report(), 150 + GRACE_MS - 1)
            .is_none()
    );
}

/// The old process's removal follows the restart notice. Clearing all orders
/// there would admit that final image again and lose the new order's link.
#[test]
fn restart_ends_the_old_leg_without_competing_with_the_new_order() {
    let mut tracker = ExitFillTracker::new(CORE_A);
    tracker.fields = Some(FIELDS);
    let mut out = Vec::new();
    let mut old = order();
    old.leg.remaining -= 1.0;
    tracker.observe_order(old, false, 10, &mut out);
    assert!(tracker.on_report_row(&report(), 11).is_some());
    tracker.server_restarted();
    assert!(tracker.on_report_row(&report(), 12).is_none());
    tracker.observe_order(old, true, 13, &mut out);
    assert!(matches!(
        out.last(),
        Some(FillEvent::End { last_seq: 0, .. })
    ));
    let new = Observation { uid: 43, ..old };
    tracker.observe_order(new, false, 14, &mut out);
    assert!(matches!(
        tracker.on_report_row(&report(), 15),
        Some(FillEvent::Link { key, .. }) if key.order_uid == 43
    ));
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

/// Do not cache a new order incarnation when its archive is temporarily unreadable.
#[test]
fn retry_lookup_after_read_failure() {
    let mut tracker = ExitFillTracker::new(CORE_A);
    let mut out = Vec::new();
    tracker.track_order(order(), false, 1, &mut out, |_, _, _| {
        Err(crate::db::ReadFail::NotReady)
    });
    assert!(out.is_empty());
    tracker.observe_order(order(), false, 2, &mut out);
    assert!(matches!(out.as_slice(), [FillEvent::OrderOpened { key, .. }] if key.opened_ms == 2));
}

/// A fallback execution contributes to the cumulative cost even across repeated snapshots.
#[test]
fn fallback_contributes_to_next_mean() {
    let mut tracker = ExitFillTracker::new(CORE_A);
    let mut o = order();
    let mut out = Vec::new();
    tracker.observe_order(o, false, 1, &mut out);
    o.leg.remaining -= 1.0;
    o.actual_price = 10.0;
    tracker.observe_order(o, false, 2, &mut out);
    tracker.observe_order(o, false, 3, &mut out);
    o.leg.remaining -= 1.0;
    o.leg.mean_price = 11.0;
    tracker.observe_order(o, false, 4, &mut out);
    assert!(matches!(out.last(), Some(FillEvent::Fill { fill, .. }) if fill.price == 12.0));
}

/// A failed writer must not consume the only full report identity before a sparse close.
#[test]
fn failed_link_retried_on_sparse_close() {
    let mut tracker = ExitFillTracker::new(CORE_A);
    tracker.fields = Some(FIELDS);
    let mut out = Vec::new();
    let mut o = order();
    tracker.observe_order(o, false, 1, &mut out);
    let mut open = report();
    open.fields.pop();
    drop(tracker.on_report_row(&open, 2).unwrap());
    o.entry_qty += 10.0;
    tracker.observe_order(o, true, 3, &mut out);
    let close = row(&[(6, ReportValue::Integer(100))]);
    for now in [4, 5] {
        assert!(matches!(
            tracker.on_report_row(&close, now),
            Some(FillEvent::Link {
                report_uid: -72,
                ..
            })
        ));
    }
}

/// A catch-up page may be the last complete report before the entry grows.
#[test]
fn sparse_close_can_use_the_previous_entry() {
    let mut tracker = ExitFillTracker::new(CORE_A);
    tracker.fields = Some(FIELDS);
    let mut open = report();
    open.fields.pop();
    tracker.on_page_row(&open);
    let mut o = order();
    let mut out = Vec::new();
    tracker.observe_order(o, false, 1, &mut out);
    o.entry_qty += 10.0;
    o.entry_price = 0.975;
    tracker.observe_order(o, true, 2, &mut out);
    let close = row(&[(6, ReportValue::Integer(100))]);
    assert!(matches!(
        tracker.on_report_row(&close, 3),
        Some(FillEvent::Link {
            report_uid: -72,
            ..
        })
    ));
}

/// A second execution during restart must neither repeat nor erase the fallback-priced first.
#[test]
fn restored_cost_prices_only_the_unseen_delta() {
    let mut tracker = ExitFillTracker::new(CORE_A);
    let mut o = order();
    o.leg.remaining -= 2.0;
    o.leg.mean_price = 11.0;
    let key = OrderKey {
        core_uid: CORE_A,
        order_uid: o.uid,
        opened_ms: 10,
    };
    let mut out = Vec::new();
    tracker.track_order(o, false, 50, &mut out, |_, _, _| {
        Ok(Some(Resume {
            key,
            next_seq: 1,
            report_uid: Some(-72),
            leg: Some(LegState {
                id: 10,
                remaining: 1523.0,
                value: 10.0,
            }),
        }))
    });
    assert!(
        matches!(out.as_slice(), [FillEvent::Fill {fill,report_uid:Some(-72),..}]
        if (fill.seq,fill.qty,fill.price,fill.t_ms)==(1,1.0,12.0,50))
    );
}
