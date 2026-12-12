use super::*;

fn seen(uid: u64, market: &str, short: bool, strategy: u64, created: Option<i64>) -> Seen {
    Seen {
        uid,
        market: market.into(),
        short,
        strategy,
        entry_created_ms: created,
        done: false,
    }
}

fn trace(uid: u64, created: Option<i64>) -> TracedOrder {
    TracedOrder {
        market: "ACE".into(),
        short: false,
        uid,
        entry_created_ms: created,
        core_offset_secs: Some(10_800),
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
        bind(&orders, "ACE", false, Some(7), &[1]),
        Ok((4, Some(40)))
    );
    // Nothing new yet.
    assert_eq!(bind(&orders, "ACE", false, Some(7), &[1, 4]), Err(0));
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
    assert_eq!(bind(&orders, "ACE", false, None, &[]), Err(3));
}

/// In the creating process the UID decides, even when the entry was re-placed since.
#[test]
fn the_same_process_locates_by_uid() {
    let orders = [seen(4, "ACE", false, 7, Some(99_999))];
    assert_eq!(locate(&orders, &trace(4, Some(40)), true), Ok(Some(0)));
    assert_eq!(locate(&orders, &trace(5, Some(99_999)), true), Ok(None));
}

/// After a core restart a reused UID must not claim the order: only the entry's creation instant
/// does, within the rounding of the core's two conversions and no further.
#[test]
fn another_process_locates_by_entry_creation_only() {
    let orders = [
        seen(4, "ACE", false, 7, Some(1_000_000)),
        seen(9, "ACE", false, 7, Some(2_000_002)),
    ];
    assert_eq!(
        locate(&orders, &trace(4, Some(2_000_000)), false),
        Ok(Some(1))
    );
    assert_eq!(
        locate(
            &orders,
            &trace(4, Some(2_000_002 + SAME_INSTANT_MS + 1)),
            false
        ),
        Ok(None)
    );
    // An entry never placed carries no instant: nothing can be told from it.
    assert_eq!(locate(&orders, &trace(4, None), false), Ok(None));
}
