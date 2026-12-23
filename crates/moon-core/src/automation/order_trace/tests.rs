use super::*;
use crate::station_api::mcp::EntryFill;

fn seen(uid: u64, market: &str, short: bool, strategy: u64, created: Option<i64>) -> Seen {
    Seen {
        uid,
        market: market.into(),
        short,
        strategy,
        entry_created_ms: created,
        ordered_quantity: None,
    }
}

fn trace(uid: u64, created: Option<i64>) -> TracedOrder {
    TracedOrder {
        market: "ACE".into(),
        short: false,
        uid,
        entry_created_ms: created,
        core_offset_secs: Some(10_800),
        entry: None,
        end: None,
    }
}

/// The order a dispatch created is the new one on its market and side; one already there, one on
/// the other side or under another strategy is not it.
#[test]
fn bind_takes_the_one_new_order_on_the_side_and_strategy() {
    let orders = [
        seen(1, "ACE", false, 7, Some(10)),
        seen(2, "ACE", true, 7, Some(20)),
        seen(3, "ACE", false, 9, Some(30)),
        seen(4, "ACE", false, 7, Some(40)),
    ];
    assert_eq!(
        bind(&orders, "ACE", false, Some(7), &orders[..1]),
        New::One(&orders[3])
    );
    // Nothing new yet.
    assert_eq!(bind(&orders, "ACE", false, Some(7), &orders), New::None);
}

/// Without a named strategy any strategy fits, so two new orders on the side cannot be told
/// apart: the answer must be ambiguous, never the first one.
#[test]
fn two_new_orders_are_ambiguous() {
    let orders = [
        seen(3, "ACE", false, 9, Some(30)),
        seen(4, "ACE", false, 7, Some(40)),
        seen(5, "ACE", false, 7, None),
    ];
    assert_eq!(bind(&orders, "ACE", false, None, &[]), New::Many(3));
}

/// A core restarted between the dispatch and the match lists its old orders under new UIDs: they
/// stay old by their entry's creation, and the dispatched one is still the only new order.
#[test]
fn an_old_order_under_a_new_uid_is_not_the_dispatched_one() {
    let before = [seen(1, "ACE", false, 7, Some(1_000))];
    let after = [
        seen(9, "ACE", false, 7, Some(1_001)),
        seen(8, "ACE", false, 7, Some(5_000)),
    ];
    assert_eq!(
        bind(&after[..1], "ACE", false, None, &before),
        New::None,
        "an old order was taken for the new one"
    );
    assert_eq!(
        bind(&after, "ACE", false, None, &before),
        New::One(&after[1])
    );
}

/// An old order whose entry the core also re-created matches neither way: while it is unaccounted
/// for, the one new order may be it. An order of another strategy or side does not matter.
#[test]
fn a_new_order_is_unproven_while_an_old_one_is_unaccounted_for() {
    let after = [seen(9, "ACE", false, 7, Some(5_000))];
    let gone = |short, strategy| [seen(1, "ACE", short, strategy, Some(1_000))];
    assert_eq!(
        bind(&after, "ACE", false, Some(7), &gone(false, 7)),
        New::Unproven
    );
    for unrelated in [gone(true, 7), gone(false, 8)] {
        assert_eq!(
            bind(&after, "ACE", false, Some(7), &unrelated),
            New::One(&after[0])
        );
    }
}

/// The UID decides while an order has it, even when the entry was re-placed since and another
/// order now carries the old instant.
#[test]
fn the_uid_goes_before_the_entry_creation() {
    let orders = [
        seen(5, "ACE", false, 7, Some(1_000)),
        seen(4, "ACE", false, 7, Some(99_999)),
    ];
    assert_eq!(locate(&orders, &trace(4, Some(1_000))), Ok(Some(1)));
}

/// A restarted core lists the order under a new UID: its entry's creation finds it, within the
/// rounding of the core's two conversions and no further, and only on its own market and side.
#[test]
fn a_renumbered_order_is_found_by_its_entry_creation() {
    let orders = [
        seen(8, "ACE", false, 7, Some(1_000_000)),
        seen(9, "ACE", false, 7, Some(2_000_002)),
        seen(10, "ACE", true, 7, Some(3_000_000)),
    ];
    assert_eq!(locate(&orders, &trace(4, Some(2_000_000))), Ok(Some(1)));
    for missing in [
        Some(2_000_002 + SAME_INSTANT_MS + 1),
        Some(3_000_000),
        // An entry never placed carries no instant: nothing can be told from it.
        None,
    ] {
        assert_eq!(locate(&orders, &trace(4, missing)), Ok(None));
    }
    let twins = [
        seen(8, "ACE", false, 7, Some(1_000)),
        seen(9, "ACE", false, 7, Some(1_001)),
    ];
    assert_eq!(locate(&twins, &trace(4, Some(1_000))), Err(2));
}

/// `order` with an entry of this size.
fn sized(order: Seen, ordered: f64) -> Seen {
    Seen {
        ordered_quantity: Some(ordered),
        ..order
    }
}

/// The trace of [`trace`] with an entry of this size.
fn sized_trace(uid: u64, created: i64, ordered: f64) -> TracedOrder {
    TracedOrder {
        entry: Some(EntryFill {
            ordered_quantity: Some(ordered),
            bought_quantity: 0.0,
            seen_ms: 1,
        }),
        ..trace(uid, Some(created))
    }
}

/// A grid can create two orders inside the instant's tolerance. The size tells them apart, and an
/// order of another size alone at that instant is not the traced one.
#[test]
fn an_entry_of_another_size_is_another_order() {
    let grid = [
        sized(seen(8, "ACE", false, 7, Some(1_000)), 200.0),
        sized(seen(9, "ACE", false, 7, Some(1_001)), 129.0),
    ];
    let ours = sized_trace(4, 1_000, 129.0);
    assert_eq!(locate(&grid, &ours), Ok(Some(1)));
    assert_eq!(locate(&grid[..1], &ours), Ok(None));
    // A size added up from several placements is the same up to rounding.
    let added = [sized(seen(9, "ACE", false, 7, Some(1_000)), 0.1 + 0.2)];
    assert_eq!(locate(&added, &sized_trace(4, 1_000, 0.3)), Ok(Some(0)));
    // An unknown size proves nothing either way.
    assert_eq!(locate(&grid[..1], &trace(4, Some(1_000))), Ok(Some(0)));
}

/// An order ended before it was seen listed under its new UID is found among the final states by
/// the same proof, and two that fit alike are neither.
#[test]
fn a_final_state_under_a_new_uid_needs_the_same_proof() {
    use crate::feed::tests::order_queue::row;
    use crate::session::order_lines::OrderLineStore;
    use crate::station_api::mcp::{OrderEnd, OrderEndKind};
    let last = |uid, ordered| OrderFinal {
        uid,
        entry_created_ms: Some(1_000),
        entry: Some(EntryFill {
            ordered_quantity: Some(ordered),
            bought_quantity: 0.0,
            seen_ms: 5,
        }),
        end: OrderEnd {
            how: OrderEndKind::Cancelled,
            fill_resolved: true,
            seen_ms: 5,
        },
    };
    let rows: Vec<_> = [8, 9, 10]
        .map(|uid| {
            let mut row = row(uid);
            row.market = "ACE".into();
            row.job_is_done = true;
            row
        })
        .into();
    let mut store = OrderLineStore::default();
    store.update(&rows, 0);
    store.note_finals(&[last(8, 200.0), last(9, 129.0), last(10, 200.0)]);
    let found = |ordered| {
        renumbered_final(store.market_finals("ACE"), &sized_trace(4, 1_000, ordered))
            .map(|last| last.uid)
    };
    assert_eq!(found(129.0), Some(9));
    assert_eq!(found(200.0), None);
    assert_eq!(found(50.0), None);
}
