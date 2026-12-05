use super::*;

/// A one-shot identity gate would miss late currencies and leave changed bases on the old tape.
#[test]
fn account_base_publishes_only_nonempty_changes() {
    assert_eq!(base_to_publish(None, None), None);
    assert_eq!(base_to_publish(None, Some("")), None);
    assert_eq!(base_to_publish(None, Some("USDT")), Some("USDT".into()));
    assert_eq!(base_to_publish(Some("USDT"), Some("USDT")), None);
    assert_eq!(base_to_publish(Some("USDT"), Some("")), None);
    assert_eq!(
        base_to_publish(Some("USDT"), Some("USDC")),
        Some("USDC".into())
    );
}

/// Removing the cooldown rebuilds on every 5 ms event instead of publishing at 0/50/100/150/200.
#[test]
fn lines_burst_is_leading_edge_and_coalesced() {
    let start = Instant::now();
    let mut lines = deadline::CoalescedDeadline::new(ORDER_LINES_PERIOD);
    let mut published = Vec::new();
    for ms in (0..=200).step_by(5) {
        let now = start + Duration::from_millis(ms);
        lines.queue(now);
        if OrdersPublish::decide(false, lines.is_due(now)).is_some() {
            published.push(ms);
            lines.mark_attempt(now);
        }
    }
    assert_eq!(published, [0, 50, 100, 150, 200]);
}

/// Ignoring a queued line deadline in the sleep fold loses the trailing publish on a quiet core.
#[test]
fn trailing_lines_publish_without_another_event() {
    let start = Instant::now();
    let mut lines = deadline::CoalescedDeadline::new(ORDER_LINES_PERIOD);
    lines.queue(start);
    lines.mark_attempt(start);
    lines.queue(start + Duration::from_millis(5));
    let wait = lines.wait(start + Duration::from_millis(5)).unwrap();
    assert_eq!(wait, Duration::from_millis(45));
    assert_eq!(
        OrdersPublish::decide(false, lines.is_due(start + Duration::from_millis(50))),
        Some(OrdersPublish::Lines)
    );
}

/// A missing snapshot must retain queued line work without a zero-duration busy loop.
#[test]
fn missing_snapshot_defers_lines_and_table() {
    let now = Instant::now();
    let mut lines = deadline::CoalescedDeadline::new(ORDER_LINES_PERIOD);
    let mut table = deadline::CoalescedDeadline::new(ORDERS_TABLE_PERIOD);
    lines.queue(now);
    table.queue(now);
    assert_eq!(
        OrdersPublish::decide(table.is_due(now), lines.is_due(now)),
        Some(OrdersPublish::Table)
    );
    lines.defer(now);
    table.defer(now);
    assert!(lines.is_queued());
    assert_eq!(lines.wait(now), Some(Duration::from_millis(50)));
    assert_eq!(table.wait(now), Some(Duration::from_millis(250)));
}

/// #1081: while the consumer holds this core's previous batch the feed thread may not send the
/// table that is due. A zero wait for that table would turn the loop without a pause for the
/// whole stall, on every core at once. Dropping the hold from `order_waits` is the edit this
/// catches.
#[test]
fn a_held_publication_is_not_a_deadline_to_sleep_on() {
    let now = Instant::now();
    let mut table = deadline::CoalescedDeadline::new(ORDERS_TABLE_PERIOD);
    let mut lines = deadline::CoalescedDeadline::new(ORDER_LINES_PERIOD);
    table.queue(now);
    lines.queue(now);

    assert_eq!(
        order_waits(&table, &lines, now, || true),
        (Some(Duration::ZERO), Some(Duration::ZERO)),
        "with room for it, a due publication runs on the next turn"
    );
    assert_eq!(order_waits(&table, &lines, now, || false), (None, None));
}

/// The hold is for a publication that is due. One still inside its cooldown keeps its deadline,
/// or a table queued while the consumer was briefly behind would wait for an unrelated wake.
/// The gate is not even asked then: a refusal arms a wake, and one nobody needs is a wasted turn.
#[test]
fn a_publication_still_cooling_down_keeps_its_deadline() {
    let now = Instant::now();
    let mut table = deadline::CoalescedDeadline::new(ORDERS_TABLE_PERIOD);
    let lines = deadline::CoalescedDeadline::new(ORDER_LINES_PERIOD);
    table.mark_attempt(now);
    table.queue(now);

    let waits = order_waits(&table, &lines, now, || {
        panic!("nothing is due, the gate must not be asked")
    });

    assert_eq!(waits, (Some(ORDERS_TABLE_PERIOD), None));
}

/// The publication step as the loop runs it, against a consumer that stops reading for two
/// seconds: one table goes out, none follows while it sits in the channel, and the first turn
/// after the take sends the owed one.
#[test]
fn the_owed_table_goes_out_on_the_turn_after_the_take() {
    let (tx, feed, wakes) = crate::feed::order_gate_test_feed();
    let start = Instant::now();
    let mut table = deadline::CoalescedDeadline::new(ORDERS_TABLE_PERIOD);
    let mut sent_at = Vec::new();
    for ms in (0..=2000).step_by(50).chain([2010]) {
        if ms == 2010 {
            assert_eq!(sent_at, [0], "tables went out with nobody reading");
            assert!(feed.rx.try_recv().is_ok());
            assert!(wakes.try_recv().is_ok(), "the feed thread was not woken");
        }
        let now = start + Duration::from_millis(ms);
        table.queue(now);
        let publish =
            OrdersPublish::decide(table.is_due(now), false).filter(|_| tx.order_batch_admitted());
        if publish.is_some() {
            table.mark_attempt(now);
            tx.send(FeedMsg::Orders(Vec::<crate::feed::OrderRow>::new().into()))
                .unwrap();
            sent_at.push(ms);
        }
    }
    assert_eq!(sent_at, [0, 2010]);
}

/// Dropping the gate would publish the departed process's build at the reconnect's Ready; never
/// releasing it would leave the core without a build for the rest of the connection.
#[test]
fn a_restart_withholds_the_build_until_the_new_identity_is_confirmed() {
    let t0 = Instant::now();
    let mut gate = RestartIdentity::default();
    assert!(!gate.withholds(), "a fresh connection publishes its build");
    gate.server_restarted(t0);
    gate.lifecycle_drained();
    assert!(gate.withholds());
    assert!(
        !gate.identity_updated(false),
        "the invalidation confirms nothing"
    );
    assert!(gate.withholds());
    assert!(gate.identity_updated(true), "the confirmation releases it");
    assert!(!gate.withholds());
}

/// A confirmation that finds the gate already open must still republish: otherwise an early
/// release (a confirmation drained before its restart) would leave whatever went out meanwhile.
#[test]
fn every_confirmation_republishes_the_build() {
    let mut gate = RestartIdentity::default();
    assert!(gate.identity_updated(true));
    assert!(gate.identity_updated(true));
}

/// A confirmation drained before its own restart (the restart landed after the lifecycle drain of
/// the same pass) must not leave the build withheld waiting for a second confirmation.
#[test]
fn a_confirmation_drained_before_its_restart_still_counts() {
    let t0 = Instant::now();
    let mut gate = RestartIdentity::default();
    gate.lifecycle_drained();
    gate.identity_updated(true);
    gate.server_restarted(t0);
    gate.lifecycle_drained();
    assert!(!gate.withholds());
    // The memory lasts one lifecycle drain: a later restart waits for its own confirmation.
    gate.server_restarted(t0);
    assert!(gate.withholds());
}

/// Only a restart arms the gate: an identity that is never current on a first connection (a
/// malformed `AuthCheck` payload) must not hide that core's build.
#[test]
fn an_identity_never_current_without_a_restart_withholds_nothing() {
    let mut gate = RestartIdentity::default();
    assert!(!gate.identity_updated(false));
    gate.lifecycle_drained();
    assert!(!gate.withholds());
    assert_eq!(gate.wait(Instant::now()), None);
}

/// A restart MoonProto never confirms is reported once at the bound, so the session can replace
/// the client; reporting it earlier would respawn a core that is merely slow, never reporting it
/// would leave the core stuck without its build and subscriptions.
#[test]
fn an_unconfirmed_restart_is_reported_once_at_the_bound() {
    let t0 = Instant::now();
    let mut gate = RestartIdentity::default();
    gate.server_restarted(t0);
    gate.lifecycle_drained();
    let before = t0 + RESTART_CONFIRM_BOUND - Duration::from_millis(1);
    assert!(!gate.take_overdue(before));
    assert_eq!(gate.wait(before), Some(Duration::from_millis(1)));
    let at = t0 + RESTART_CONFIRM_BOUND;
    assert!(gate.take_overdue(at));
    assert!(!gate.take_overdue(at), "once per restart");
    assert_eq!(gate.wait(at), None, "nothing left to wake for");
    assert!(gate.withholds(), "the build stays withheld until confirmed");
    // A confirmed restart is never overdue.
    gate.server_restarted(at);
    gate.lifecycle_drained();
    gate.identity_updated(true);
    assert!(!gate.take_overdue(at + RESTART_CONFIRM_BOUND * 2));
}

/// Dropping the station gate would send a station the 50 ms line copies again, twice the tables'
/// count; dropping the table debt would leave a trace-only turn's captured rows waiting for an
/// unrelated table event.
#[test]
fn a_station_line_event_owes_the_table_and_no_line_copy() {
    assert_eq!(
        OrderDebts::of_turn(true, false, true),
        OrderDebts {
            table: true,
            lines: false
        }
    );
}

/// The terminal's chart keeps its line copies, and a trace point alone does not republish the
/// table there.
#[test]
fn a_terminal_trace_point_owes_only_the_line_copies() {
    assert_eq!(
        OrderDebts::of_turn(false, false, true),
        OrderDebts {
            table: false,
            lines: true
        }
    );
}

/// A table event owes the table everywhere; the station gate must not swallow it, and the
/// terminal keeps the copy beside it.
#[test]
fn a_table_event_owes_the_table_on_both_hosts() {
    assert!(OrderDebts::of_turn(true, true, true).table);
    assert_eq!(
        OrderDebts::of_turn(false, true, true),
        OrderDebts {
            table: true,
            lines: true
        }
    );
}

/// A confirmed restart is a new core session the archive gate must hear about once, whichever
/// queue was drained first; a first connection's confirmation and an unconfirmed restart are not.
/// Breaks when the signal is lost in one drain order (open charts keep the restart's hole) or
/// repeated (the gate forgets every few confirmations and re-sends whole archives).
#[test]
fn a_confirmed_restart_is_reported_once_in_either_drain_order() {
    let t0 = Instant::now();
    let mut gate = RestartIdentity::default();
    gate.identity_updated(true);
    assert!(
        !gate.take_restart_confirmed(),
        "a first connection is no restart"
    );
    gate.lifecycle_drained();

    gate.server_restarted(t0);
    gate.lifecycle_drained();
    assert!(!gate.take_restart_confirmed(), "not confirmed yet");
    gate.identity_updated(false);
    assert!(!gate.take_restart_confirmed(), "the invalidation is not it");
    gate.identity_updated(true);
    assert!(gate.take_restart_confirmed());
    assert!(!gate.take_restart_confirmed(), "once per restart");
    gate.identity_updated(true);
    assert!(
        !gate.take_restart_confirmed(),
        "a later confirmation is not a restart"
    );

    // Confirmation drained before its restart.
    gate.lifecycle_drained();
    gate.identity_updated(true);
    gate.server_restarted(t0);
    assert!(gate.take_restart_confirmed());
}
