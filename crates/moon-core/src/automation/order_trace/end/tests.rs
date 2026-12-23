//! Reading an entry's fill and an order's end off the leg the core reports.

use super::*;

/// A placed entry of 129 with nothing filled, as the exchange still works it.
fn resting() -> Leg {
    Leg {
        quantity: 129.0,
        remaining: 129.0,
        settled: 0.0,
        exchange_id: 42,
        canceled: false,
    }
}

/// A cancel the core worked out is a final quantity, whether nothing was bought or a remainder
/// too small to sell: the status alone never says zero.
#[test]
fn a_resolved_cancel_carries_the_quantity_the_core_settled() {
    let cancelled = Leg {
        canceled: true,
        ..resting()
    };
    assert_eq!(
        finish(Status::BuyCancel, &cancelled),
        Some((OrderEndKind::Cancelled, Some(0.0)))
    );
    let dust = Leg {
        settled: 0.4,
        ..cancelled
    };
    assert_eq!(
        finish(Status::BuyCancel, &dust),
        Some((OrderEndKind::Cancelled, Some(0.4)))
    );
}

/// The core can end an entry as cancelled after a connection error without checking its fill: that
/// is no zero, also in the emulator, whose orders have no exchange id.
#[test]
fn an_unresolved_cancel_claims_no_quantity() {
    let emulated = Leg {
        exchange_id: 0,
        ..resting()
    };
    for leg in [resting(), emulated] {
        assert_eq!(
            finish(Status::BuyCancel, &leg),
            Some((OrderEndKind::Cancelled, None))
        );
    }
}

/// An entry cancelled while it waited for its trigger was never on the exchange, so it bought
/// nothing although the core marks no leg cancelled.
#[test]
fn an_entry_cancelled_before_placement_bought_nothing() {
    assert_eq!(
        finish(Status::BuyCancel, &Leg::default()),
        Some((OrderEndKind::Cancelled, Some(0.0)))
    );
}

/// A status the core still works from ends nothing, however the order left the list.
#[test]
fn a_working_status_is_no_end() {
    for status in [
        Status::None,
        Status::BuySet,
        Status::BuyDone,
        Status::SellSet,
    ] {
        assert_eq!(finish(status, &resting()), None, "{status:?}");
    }
}

/// While the entry works, a re-placed order counts what earlier placements bought plus what the
/// current one filled; once the entry is done the settled total already holds both.
#[test]
fn a_working_entry_adds_up_its_placements_once() {
    let replaced = Leg {
        quantity: 100.0,
        remaining: 60.0,
        settled: 29.0,
        ..resting()
    };
    assert_eq!(bought_so_far(Status::BuySet, &replaced), 69.0);
    let done = Leg {
        quantity: 100.0,
        remaining: 0.0,
        settled: 129.0,
        ..resting()
    };
    assert_eq!(bought_so_far(Status::BuyDone, &done), 129.0);
    assert_eq!(bought_so_far(Status::SellSet, &done), 129.0);
    // A pending order's leg is not filled yet, whatever its raw fields hold.
    let pending = Leg {
        quantity: 129.0,
        ..Leg::default()
    };
    assert_eq!(bought_so_far(Status::None, &pending), 0.0);
}

/// An end without a resolved fill keeps the last observed quantity, marked as not final; a
/// resolved one replaces it.
#[test]
fn an_unresolved_end_keeps_the_last_observation() {
    let seen = EntryFill {
        ordered_quantity: Some(129.0),
        bought_quantity: 20.0,
        seen_ms: 5,
    };
    let trace = TracedOrder {
        market: "ACE".into(),
        short: false,
        uid: 7,
        entry_created_ms: Some(1),
        core_offset_secs: None,
        entry: Some(seen),
        end: None,
    };
    let last = |entry: Option<EntryFill>| OrderFinal {
        uid: 7,
        entry_created_ms: Some(2),
        entry,
        end: OrderEnd {
            how: OrderEndKind::Cancelled,
            fill_resolved: entry.is_some(),
            seen_ms: 9,
        },
    };
    let unresolved = ended(&trace, &last(None));
    assert_eq!(unresolved.entry, Some(seen));
    assert!(!unresolved.end.unwrap().fill_resolved);
    assert_eq!(unresolved.entry_created_ms, Some(2));
    let settled = EntryFill {
        bought_quantity: 25.0,
        seen_ms: 9,
        ..seen
    };
    assert_eq!(ended(&trace, &last(Some(settled))).entry, Some(settled));
}

/// The journal is rewritten when an amount moves, not each time the same amount is read.
#[test]
fn the_same_quantities_keep_their_first_reading() {
    let read = |bought_quantity, seen_ms| EntryFill {
        ordered_quantity: Some(129.0),
        bought_quantity,
        seen_ms,
    };
    let mut trace = TracedOrder {
        market: "ACE".into(),
        short: false,
        uid: 7,
        entry_created_ms: None,
        core_offset_secs: None,
        entry: Some(read(0.0, 5)),
        end: None,
    };
    note_entry(&mut trace, read(0.0, 9));
    assert_eq!(trace.entry, Some(read(0.0, 5)));
    note_entry(&mut trace, read(3.0, 9));
    assert_eq!(trace.entry, Some(read(3.0, 9)));
}

/// The size of an entry is what stands on the exchange, over every placement, and stays the same
/// from the resting order to its end.
#[test]
fn the_ordered_size_is_the_same_until_the_end() {
    let filled = Leg {
        quantity: 100.0,
        remaining: 60.0,
        settled: 29.0,
        ..resting()
    };
    assert_eq!(ordered(Status::BuySet, &resting()), Some(129.0));
    assert_eq!(ordered(Status::BuySet, &filled), Some(129.0));
    let ended = Leg {
        settled: 69.0,
        canceled: true,
        ..filled
    };
    assert_eq!(ordered(Status::BuyCancel, &ended), Some(129.0));
    assert_eq!(ordered(Status::SellSet, &ended), Some(129.0));
    // An unresolved cancel has not settled its last fill.
    assert_eq!(ordered(Status::BuyCancel, &filled), Some(129.0));
    assert_eq!(ordered(Status::None, &resting()), None);
    assert_eq!(ordered(Status::BuyCancel, &Leg::default()), None);
}
