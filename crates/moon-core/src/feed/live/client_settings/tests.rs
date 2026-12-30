use super::{
    ClientSettingsSequence, GroupExitSettings, MAX_EXIT_ATTEMPTS, ManualOrder, ManualOrderKind,
    PendingTempBan, SequenceAction, TakeProfitMode, client_settings_from_proto, drop_run_out,
    temp_blacklist_satisfied,
};
use crate::feed::ClientSettingsEdit;

/// Core id the log lines in this module are stamped with; no assertion depends on it.
const TEST_CORE: u64 = 1;

/// Build a valid visible settings generation for serializer tests.
fn exit_settings(tp: f64, stop_market: bool) -> GroupExitSettings {
    GroupExitSettings {
        take_profit_pct: tp,
        take_profit_mode: TakeProfitMode::Normal,
        fixed_sell_pcts: [2.0, 3.0, 4.0, 5.0, 6.0, 7.0],
        fixed_sell_slot: Some(2),
        stop_loss_pct: -4.0,
        stop_loss_enabled: true,
        use_stop_market: stop_market,
    }
}

/// Extract the next full settings packet or fail with the unexpected action.
fn next_settings(
    sequence: &mut ClientSettingsSequence,
    snapshot: &moonproto::ClientSettingsCommand,
) -> moonproto::ClientSettingsCommand {
    match sequence.next_action(snapshot, TEST_CORE) {
        SequenceAction::Send { settings, .. } => settings,
        _ => panic!("expected a full ClientSettings send"),
    }
}

/// Build a manual order that waits for its exit generation.
///
/// Both the price and the take profit are parameters so two clicks can be told apart by the order
/// that comes out AND by the generation it carries — an order released under the neighbouring
/// click's exits looks identical otherwise.
fn waiting_order(price: f64, take_profit: f64) -> ManualOrder {
    ManualOrder {
        arm: None,
        market: "BULLAUSDT".to_string(),
        short: false,
        price,
        size: 800.0,
        strategy_id: None,
        exit: exit_settings(take_profit, false),
        kind: ManualOrderKind::Immediate { planned_sell: 0.0 },
        sync_exit: true,
    }
}

/// Spend a generation's whole retry budget with a core that never confirms it.
fn burn_retry_budget(
    sequence: &mut ClientSettingsSequence,
    core_holds: &moonproto::ClientSettingsCommand,
) {
    for _ in 0..MAX_EXIT_ATTEMPTS {
        let sent = next_settings(sequence, core_holds);
        sequence.observe_send_success(&sent, 1, Vec::new());
        sequence.observe_update();
    }
}

#[test]
fn rejected_edits_describe_the_held_setting() {
    let mut base = moonproto::ClientSettingsCommand::default();
    base.emu_mode = false;
    base.sign_orders = true;
    assert_eq!(
        super::held_edit_value(&base, ClientSettingsEdit::EmuMode(true)),
        "emu_mode=false"
    );
    assert_eq!(
        super::held_edit_value(&base, ClientSettingsEdit::SignOrders(false)),
        "sign_orders=true"
    );
    let mut sequence = ClientSettingsSequence::new();
    sequence.enqueue_blacklist(true, "XALPHA".into());
    burn_retry_budget(&mut sequence, &base);
    assert!(matches!(
        sequence.next_action(&base, TEST_CORE),
        SequenceAction::Idle
    ));
}

/// Regression target: making `ClientSettingsSequence::next_action` apply only the newest mutation
/// drops an earlier targeted or blacklist edit, so the user's next order uses stale settings.
#[test]
fn full_settings_mutations_compose_before_the_echo() {
    let base = moonproto::ClientSettingsCommand::default();
    let exit = exit_settings(12.0, true);
    let mut sequence = ClientSettingsSequence::new();
    sequence.enqueue_group_exit(exit);
    sequence.enqueue_edit(ClientSettingsEdit::SignOrders(true));
    sequence.enqueue_blacklist(true, "SCAM,TEST".to_string());

    let sent = next_settings(&mut sequence, &base);
    let projected = client_settings_from_proto(&sent);
    assert_eq!(projected.group_exit_settings(), exit);
    assert!(projected.sign_orders);
    assert!(projected.use_blacklist);
    assert_eq!(projected.blacklist_text, "SCAM,TEST");

    sequence.observe_update();
    assert!(matches!(
        sequence.next_action(&sent, TEST_CORE),
        SequenceAction::Idle
    ));
}

/// Regression target: removing the `x_tmode = false` write from
/// `feed::live::convert::apply_client_settings_edit` makes a Scalp generation inherit Extended
/// fixed-sell encoding, so its projected echo no longer equals the local S1-S6 values.
#[test]
fn scalp_generation_clears_extended_fixed_sell_encoding() {
    let mut base = moonproto::ClientSettingsCommand::default();
    base.x_tmode = true;
    let exit = GroupExitSettings {
        fixed_sell_pcts: [1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
        ..GroupExitSettings::default()
    };
    let mut sequence = ClientSettingsSequence::new();
    sequence.enqueue_group_exit(exit);

    let sent = next_settings(&mut sequence, &base);

    assert!(!sent.x_tmode);
    assert_eq!(
        client_settings_from_proto(&sent).group_exit_settings(),
        exit
    );
}

/// Regression target: clearing `waiting_since` in `enqueue_edit` lets a later full snapshot
/// overtake an unconfirmed group exit, so the later packet can erase the user's visible settings.
#[test]
fn commands_arriving_during_an_inflight_generation_wait_for_its_echo() {
    let base = moonproto::ClientSettingsCommand::default();
    let exit = exit_settings(12.0, true);
    let mut sequence = ClientSettingsSequence::new();
    sequence.enqueue_group_exit(exit);

    let first_sent = next_settings(&mut sequence, &base);
    sequence.observe_send_success(&first_sent, 1, Vec::new());
    sequence.enqueue_edit(ClientSettingsEdit::SignOrders(true));
    assert!(matches!(
        sequence.next_action(&base, TEST_CORE),
        SequenceAction::Idle
    ));

    sequence.observe_update();
    let second_sent = next_settings(&mut sequence, &first_sent);
    let projected = client_settings_from_proto(&second_sent);
    assert_eq!(projected.group_exit_settings(), exit);
    assert!(projected.sign_orders);
}

/// Regression target: confirming a composed packet without retiring its entire mutation prefix
/// leaves an older conflicting TP at the queue front and wedges every later order behind it.
#[test]
fn a_confirmed_packet_retires_all_mutations_it_composed() {
    let base = moonproto::ClientSettingsCommand::default();
    let first = exit_settings(10.0, false);
    let second = exit_settings(20.0, true);
    let mut sequence = ClientSettingsSequence::new();
    sequence.enqueue_group_exit(first);
    sequence.enqueue_group_exit(second);

    let sent = next_settings(&mut sequence, &base);
    sequence.observe_send_success(&sent, 2, Vec::new());
    sequence.observe_update();
    assert!(matches!(
        sequence.next_action(&sent, TEST_CORE),
        SequenceAction::Idle
    ));
}

/// A dropped client cannot confirm its old packet, so reconnect must release the whole queue.
#[test]
fn reconnect_drops_unconfirmed_mutations_and_orders() {
    let base = moonproto::ClientSettingsCommand::default();
    let mut sequence = ClientSettingsSequence::new();
    sequence.enqueue_order(waiting_order(0.074, 16.0));

    let sent = next_settings(&mut sequence, &base);
    sequence.observe_send_success(&sent, 1, Vec::new());
    sequence.prepare_reconnect();

    assert!(sequence.is_idle());
    assert!(matches!(
        sequence.next_action(&base, TEST_CORE),
        SequenceAction::Idle
    ));
}

/// A silent connection must spend the retry budget instead of leaving the queue latched forever.
#[test]
fn an_echo_that_never_arrives_times_out_and_releases_the_order() {
    let base = moonproto::ClientSettingsCommand::default();
    let mut sequence = ClientSettingsSequence::new();
    sequence.enqueue_order(waiting_order(0.074, 16.0));

    for _ in 0..12 {
        match sequence.next_action(&base, TEST_CORE) {
            SequenceAction::Send {
                settings,
                mutation_count,
                temp_expectation,
            } => {
                sequence.observe_send_success(&settings, mutation_count, temp_expectation);
                sequence.waiting_since = Some(
                    std::time::Instant::now()
                        .checked_sub(super::ECHO_TIMEOUT)
                        .unwrap(),
                );
            }
            SequenceAction::Place(order) => {
                assert_eq!(order.market, "BULLAUSDT");
                return;
            }
            SequenceAction::Idle => panic!("a silent echo must not latch the queue"),
        }
    }
    panic!("the order did not follow the abandoned mutations");
}

/// Measure a synthetic day of 100,000 stale mutations disappearing on reconnect.
#[test]
#[ignore = "manual settings reconnect retention scale measurement"]
fn bench_settings_reconnect_retention_day() {
    let mut samples = Vec::new();
    for _ in 0..5 {
        let mut sequence = ClientSettingsSequence::new();
        for _ in 0..100_000 {
            sequence.enqueue_edit(ClientSettingsEdit::SignOrders(true));
        }
        let before = sequence.queue.len();
        let start = std::time::Instant::now();
        sequence.prepare_reconnect();
        samples.push(start.elapsed().as_secs_f64() * 1_000.0);
        assert_eq!((before, sequence.queue.len()), (100_000, 0));
    }
    samples.sort_by(f64::total_cmp);
    println!(
        "[bench] settings queue retained=100000 -> 0 reconnect median={:.6} ms",
        samples[2]
    );
}

#[test]
/// Regression target: removing the order barrier in `ClientSettingsSequence::next_action` lets the
/// second chart generation overtake the first, so a rapid double-click receives another TP/SL.
fn orders_release_after_their_own_confirmed_generation() {
    let base = moonproto::ClientSettingsCommand::default();
    let first = exit_settings(10.0, false);
    let second = exit_settings(20.0, true);
    let mut sequence = ClientSettingsSequence::new();
    sequence.enqueue_order(ManualOrder {
        arm: None,
        market: "ETHBTC".to_string(),
        short: false,
        price: 0.04,
        size: 0.25,
        strategy_id: None,
        exit: first,
        kind: ManualOrderKind::Immediate { planned_sell: 0.0 },
        sync_exit: true,
    });
    sequence.enqueue_order(ManualOrder {
        arm: None,
        market: "BTCUSDT".to_string(),
        short: true,
        price: 100_000.0,
        size: 0.001,
        strategy_id: None,
        exit: second,
        kind: ManualOrderKind::Immediate { planned_sell: 0.0 },
        sync_exit: true,
    });

    let first_echo = next_settings(&mut sequence, &base);
    sequence.observe_update();
    match sequence.next_action(&first_echo, TEST_CORE) {
        SequenceAction::Place(order) => assert_eq!(order.exit, first),
        _ => panic!("first order did not release after its settings echo"),
    }
    let second_echo = next_settings(&mut sequence, &first_echo);
    sequence.observe_update();
    match sequence.next_action(&second_echo, TEST_CORE) {
        SequenceAction::Place(order) => assert_eq!(order.exit, second),
        _ => panic!("second order did not release after its settings echo"),
    }
}

/// Regression target: a core that never echoes the exit generation back — which is what one does
/// while a manual strategy owns the sell price and it keeps rewriting the field under us — held the
/// order behind it FOREVER. The terminal then re-sent the same settings several times a second and
/// the trader's chart click did nothing at all, with no error anywhere.
#[test]
fn an_order_is_released_after_its_generation_is_refused_three_times() {
    // A core that always answers with its own values, never with what was sent.
    let core_settings = moonproto::ClientSettingsCommand::default();
    let mut sequence = ClientSettingsSequence::new();
    sequence.enqueue_order(ManualOrder {
        arm: None,
        market: "BTCUSDT".to_string(),
        short: false,
        price: 100_000.0,
        size: 0.001,
        strategy_id: None,
        exit: exit_settings(30.0, false),
        kind: ManualOrderKind::Immediate { planned_sell: 0.0 },
        sync_exit: true,
    });

    for attempt in 0..MAX_EXIT_ATTEMPTS {
        let action = sequence.next_action(&core_settings, TEST_CORE);
        let SequenceAction::Send { settings, .. } = action else {
            panic!("attempt {attempt} must send the generation");
        };
        sequence.observe_send_success(&settings, 1, Vec::new());
        sequence.observe_update();
    }

    // Fourth plan: the generation is abandoned and the ORDER goes out, rather than waiting on an
    // echo that never comes.
    match sequence.next_action(&core_settings, TEST_CORE) {
        SequenceAction::Place(order) => assert_eq!(order.market, "BTCUSDT"),
        _ => panic!("the order must be released after the retry budget"),
    }
}

/// Regression target: a manual-strategy order reads neither the visible TP nor the visible SL — the
/// core takes them from the strategy — so making it wait for that generation's echo cost a full
/// retry budget of round trips between the click and the order, which is plainly visible next to an
/// ordinary order that goes out at once.
#[test]
fn an_order_that_ignores_the_exit_generation_is_sent_immediately() {
    let core_settings = moonproto::ClientSettingsCommand::default();
    let mut sequence = ClientSettingsSequence::new();
    sequence.enqueue_order(ManualOrder {
        arm: None,
        market: "BTCUSDT".to_string(),
        short: false,
        price: 100_000.0,
        size: 0.001,
        strategy_id: Some(77),
        // Deliberately a generation the core does NOT hold: it must not matter.
        exit: exit_settings(30.0, false),
        kind: ManualOrderKind::Immediate {
            planned_sell: 101_000.0,
        },
        sync_exit: false,
    });

    match sequence.next_action(&core_settings, TEST_CORE) {
        SequenceAction::Place(order) => {
            assert_eq!(order.market, "BTCUSDT");
            assert_eq!(
                order.kind,
                ManualOrderKind::Immediate {
                    planned_sell: 101_000.0
                }
            );
        }
        _ => panic!("an order that does not sync its exits must go out on the first plan"),
    }
}

/// Regression target: an order placed with the terminal's manual-strategy mode OFF went out under a
/// zero `StratID` while the core's OWN switch was still on, and the core substituted the strategy
/// that switch named — the order then sold and trailed by that strategy's hook, not by the TP/SL
/// the terminal had just confirmed (BB1, 2026-09-13). The switch must travel off in the SAME packet
/// as the exits, and the order must wait for that packet's echo like for any other generation.
#[test]
fn a_bare_order_switches_the_cores_manual_strategy_off_first() {
    let mut core_settings = moonproto::ClientSettingsCommand::default();
    core_settings.use_manual_strategy = true;
    core_settings.manual_strategy_id = 4242;
    let mut sequence = ClientSettingsSequence::new();
    sequence.enqueue_order(waiting_order(0.04, 10.0));

    let sent = next_settings(&mut sequence, &core_settings);
    assert!(
        !sent.use_manual_strategy,
        "the switch must go off in the exit packet"
    );
    assert_eq!(
        sent.manual_strategy_id, 4242,
        "the selection stays: only the switch is the terminal's business"
    );
    assert_eq!(
        client_settings_from_proto(&sent).group_exit_settings(),
        exit_settings(10.0, false),
        "one packet, both halves: the exits ride with the switch"
    );
    sequence.observe_send_success(&sent, 2, Vec::new());
    sequence.observe_update();

    // The core still holds its switch on: the order must NOT go out yet.
    assert!(
        matches!(
            sequence.next_action(&core_settings, TEST_CORE),
            SequenceAction::Send { .. }
        ),
        "the order must wait until the core shows the switch off"
    );
    sequence.observe_send_success(&sent, 2, Vec::new());
    sequence.observe_update();
    match sequence.next_action(&sent, TEST_CORE) {
        SequenceAction::Place(order) => assert_eq!(order.strategy_id, None),
        other => panic!(
            "the order must release once the echo shows the switch off, got {}",
            action_name(&other)
        ),
    }
}

/// An order that names its strategy is honoured by the core regardless of its own switch, so the
/// switch is left exactly where Moonbot's user put it — two terminals on one core can then sit on
/// different strategies, and this terminal never moves the other's screen.
#[test]
fn an_order_with_a_strategy_leaves_the_cores_switch_alone() {
    let mut core_settings = moonproto::ClientSettingsCommand::default();
    core_settings.use_manual_strategy = true;
    core_settings.manual_strategy_id = 4242;
    let mut sequence = ClientSettingsSequence::new();
    sequence.enqueue_order(ManualOrder {
        strategy_id: Some(77),
        sync_exit: false,
        ..waiting_order(0.04, 10.0)
    });

    match sequence.next_action(&core_settings, TEST_CORE) {
        SequenceAction::Place(order) => assert_eq!(order.strategy_id, Some(77)),
        other => panic!(
            "nothing to send ahead of a strategy order, got {}",
            action_name(&other)
        ),
    }
}

/// A core that keeps its switch on whatever we send — the same shape as one rewriting `x_sell`
/// under a manual strategy — must not hold the order forever: the mutation is abandoned after the
/// retry budget and the order goes out, with the warning naming what the core would not hold.
#[test]
fn a_core_that_keeps_its_switch_on_does_not_strand_the_order() {
    let mut core_settings = moonproto::ClientSettingsCommand::default();
    core_settings.use_manual_strategy = true;
    // The exits already match, so the switch is the ONLY thing the core refuses.
    super::apply_group_exit_settings(&mut core_settings, exit_settings(10.0, false));
    let mut sequence = ClientSettingsSequence::new();
    sequence.enqueue_order(waiting_order(0.04, 10.0));

    burn_retry_budget(&mut sequence, &core_settings);
    match sequence.next_action(&core_settings, TEST_CORE) {
        SequenceAction::Place(order) => assert_eq!(order.market, "BULLAUSDT"),
        other => panic!(
            "the order must be released after the retry budget, got {}",
            action_name(&other)
        ),
    }
}

// --- Temporary blacklist (TempBL) -----------------------------------------------------------

use std::time::Duration;

/// A settings snapshot holding exactly these TempBL rows.
fn snapshot_with_temp(rows: &[(&str, Duration)]) -> moonproto::ClientSettingsCommand {
    let mut cmd = moonproto::ClientSettingsCommand::default();
    cmd.set_temp_blacklist_entries(rows.iter().map(|(symbol, left)| (*symbol, *left)));
    cmd
}

/// The next packet together with what it asked of the temporary blacklist.
fn next_send(
    sequence: &mut ClientSettingsSequence,
    snapshot: &moonproto::ClientSettingsCommand,
) -> (moonproto::ClientSettingsCommand, super::TempExpectation) {
    match sequence.next_action(snapshot, TEST_CORE) {
        SequenceAction::Send {
            settings,
            temp_expectation,
            ..
        } => (settings, temp_expectation),
        _ => panic!("expected a full ClientSettings send"),
    }
}

/// The rows a snapshot holds, as `(symbol, remaining)` pairs in wire order.
fn temp_rows(cmd: &moonproto::ClientSettingsCommand) -> Vec<(String, Duration)> {
    cmd.temp_blacklist_entries()
        .map(|row| (row.symbol.to_string(), row.remaining_duration()))
        .collect()
}

/// Regression target: assembling the TempBL list in the UI and sending it whole. The core writes
/// this list too — a cloud signal or an exchange rate limit adds rows — so a list captured before
/// the click erases whatever arrived while it travelled.
#[test]
fn a_temp_ban_merges_into_what_the_core_already_holds() {
    let mut sequence = ClientSettingsSequence::new();
    sequence.enqueue_temp_blacklist(
        vec![("ADAUSDT".to_string(), Duration::from_secs(7200))],
        Vec::new(),
    );

    // The core added this row after the click was queued.
    let base = snapshot_with_temp(&[("PEPEUSDT", Duration::from_secs(600))]);
    let sent = next_settings(&mut sequence, &base);

    let rows = temp_rows(&sent);
    assert_eq!(rows.len(), 2, "the core's own row must survive: {rows:?}");
    assert!(rows.iter().any(|(s, _)| s == "PEPEUSDT"));
    assert!(
        rows.iter()
            .any(|(s, left)| s == "ADAUSDT" && *left == Duration::from_secs(7200))
    );
}

/// The mutation lives outside the projection the queue confirms by, so it has to be judged by the
/// rows themselves: an echo carrying none of them must not retire the ban.
#[test]
fn a_temp_ban_is_not_retired_until_the_core_shows_it() {
    let mut sequence = ClientSettingsSequence::new();
    sequence.enqueue_temp_blacklist(
        vec![("ADAUSDT".to_string(), Duration::from_secs(7200))],
        Vec::new(),
    );

    let base = moonproto::ClientSettingsCommand::default();
    let (sent, expectation) = next_send(&mut sequence, &base);
    sequence.observe_send_success(&sent, 1, expectation);
    sequence.observe_update();

    // The core echoes the settings back WITHOUT the row.
    match sequence.next_action(&base, TEST_CORE) {
        SequenceAction::Send { settings, .. } => {
            assert_eq!(temp_rows(&settings).len(), 1, "the ban must be re-sent");
        }
        other => panic!(
            "an unapplied ban must be re-sent, got {}",
            action_name(&other)
        ),
    }
}

/// And it IS retired once the core shows it — with the remainder already a little smaller, which is
/// what a row does between the send and the echo.
#[test]
fn a_temp_ban_is_retired_when_the_core_shows_it() {
    let mut sequence = ClientSettingsSequence::new();
    sequence.enqueue_temp_blacklist(
        vec![("ADAUSDT".to_string(), Duration::from_secs(7200))],
        Vec::new(),
    );

    let base = moonproto::ClientSettingsCommand::default();
    let (sent, expectation) = next_send(&mut sequence, &base);
    sequence.observe_send_success(&sent, 1, expectation);
    sequence.observe_update();

    let echo = snapshot_with_temp(&[("ADAUSDT", Duration::from_secs(7200 - 12))]);
    assert!(
        matches!(sequence.next_action(&echo, TEST_CORE), SequenceAction::Idle),
        "a row within tolerance is the ban we asked for"
    );
}

/// A ban the core already holds for the same duration is not sent at all: re-sending the whole
/// settings snapshot to change nothing is a write other producers then have to queue behind.
#[test]
fn a_ban_the_core_already_holds_sends_nothing() {
    let mut sequence = ClientSettingsSequence::new();
    sequence.enqueue_temp_blacklist(
        vec![("ADAUSDT".to_string(), Duration::from_secs(7200))],
        Vec::new(),
    );

    let held = snapshot_with_temp(&[("ADAUSDT", Duration::from_secs(7200 - 5))]);
    assert!(matches!(
        sequence.next_action(&held, TEST_CORE),
        SequenceAction::Idle
    ));
}

/// The terminal's spelling of a symbol must not fork the core's own row into a second one, and a
/// removal has to match the same way.
#[test]
fn symbols_match_case_insensitively_and_keep_the_cores_spelling() {
    let mut sequence = ClientSettingsSequence::new();
    sequence.enqueue_temp_blacklist(
        vec![("adausdt".to_string(), Duration::from_secs(3600))],
        vec!["pepeusdt".to_string()],
    );

    let base = snapshot_with_temp(&[
        ("ADAUSDT", Duration::from_secs(600)),
        ("PEPEUSDT", Duration::from_secs(600)),
    ]);
    let sent = next_settings(&mut sequence, &base);

    let rows = temp_rows(&sent);
    assert_eq!(rows.len(), 1, "the removed row must be gone: {rows:?}");
    assert_eq!(rows[0].0, "ADAUSDT", "the core's spelling is kept");
    assert_eq!(rows[0].1, Duration::from_secs(3600), "the ban is re-timed");
}

/// Name an action for a failure message without teaching the enum to print itself.
fn action_name(action: &SequenceAction) -> &'static str {
    match action {
        SequenceAction::Idle => "Idle",
        SequenceAction::Send { .. } => "Send",
        SequenceAction::Place(_) => "Place",
    }
}

/// Regression target: a tolerance that reaches upward, or one scaled to the request. Clicking a
/// preset on a coin that already holds a LONGER ban is the user re-timing it, and the old
/// `max(60s, requested/20)` window swallowed that click for 72 minutes on a 24-hour ban.
#[test]
fn re_timing_a_longer_ban_to_a_shorter_one_is_sent() {
    let mut sequence = ClientSettingsSequence::new();
    sequence.enqueue_temp_blacklist(
        vec![("ADAUSDT".to_string(), Duration::from_secs(2 * 60 * 60))],
        Vec::new(),
    );

    let held = snapshot_with_temp(&[("ADAUSDT", Duration::from_secs(20 * 60 * 60))]);
    let (sent, _) = next_send(&mut sequence, &held);

    assert_eq!(
        temp_rows(&sent),
        vec![("ADAUSDT".to_string(), Duration::from_secs(2 * 60 * 60))]
    );
}

/// A row the core keeps at an expired value is not a row it still holds: demanding it disappear
/// entirely would leave a lift that can never be confirmed and is dropped after three sends.
#[test]
fn lifting_a_ban_the_core_zeroed_counts_as_done() {
    let mut sequence = ClientSettingsSequence::new();
    sequence.enqueue_temp_blacklist(Vec::new(), vec!["ADAUSDT".to_string()]);

    let expired = snapshot_with_temp(&[("ADAUSDT", Duration::ZERO)]);
    assert!(matches!(
        sequence.next_action(&expired, TEST_CORE),
        SequenceAction::Idle
    ));
}

/// Regression target: the order barrier waited on mutations queued behind it, so a coin banned
/// while an order was waiting held that order for good once the core refused its exit generation.
/// Kept beside `a_later_click_does_not_strand_the_order_already_waiting`: that one covers a second
/// ORDER arriving behind the first, this one a queued write of an unrelated kind.
#[test]
fn a_queued_ban_does_not_strand_an_order_whose_exits_were_refused() {
    // A core that will not hold the asked-for generation: it echoes its own settings unchanged,
    // which is what one does while a manual strategy owns the sell price.
    let core_holds = moonproto::ClientSettingsCommand::default();
    let mut sequence = ClientSettingsSequence::new();
    sequence.enqueue_order(ManualOrder {
        arm: None,
        market: "ADAUSDT".to_string(),
        short: false,
        price: 1.0,
        size: 10.0,
        strategy_id: None,
        exit: exit_settings(12.0, true),
        kind: ManualOrderKind::Immediate { planned_sell: 0.0 },
        sync_exit: true,
    });
    // The trader bans a different coin while the order is still waiting.
    sequence.enqueue_temp_blacklist(
        vec![("PEPEUSDT".to_string(), Duration::from_secs(3600))],
        Vec::new(),
    );

    // The exit generation is offered its full budget of attempts and refused every time.
    for _ in 0..MAX_EXIT_ATTEMPTS {
        let (sent, expectation) = next_send(&mut sequence, &core_holds);
        sequence.observe_send_success(&sent, 1, expectation);
        sequence.observe_update();
    }

    match sequence.next_action(&core_holds, TEST_CORE) {
        SequenceAction::Place(order) => assert_eq!(order.market, "ADAUSDT"),
        other => panic!(
            "the order must be released once its own generation is abandoned: got {}",
            action_name(&other)
        ),
    }
}

/// Regression target: the barrier scanned the WHOLE queue for a mutation that could still move the
/// exit generation, including mutations queued BEHIND the order. An order is a barrier those
/// mutations cannot pass, so the two held each other forever. Seen on 2026-09-07: one chart click
/// placed an order, every later click only deepened the deadlock, and the core received nothing at
/// all - neither orders nor settings - until the terminal was restarted.
#[test]
fn a_later_click_does_not_strand_the_order_already_waiting() {
    // A core that never holds the generation it is asked for, which is what Moonbot does with a
    // stop loss it quantizes away from: -11.42 comes back -11.4 for as long as one keeps asking.
    let core_holds = moonproto::ClientSettingsCommand::default();
    let mut sequence = ClientSettingsSequence::new();
    sequence.enqueue_order(waiting_order(0.074, 16.0));

    // The first click spends its whole retry budget unconfirmed.
    burn_retry_budget(&mut sequence, &core_holds);
    // The trader clicks a second time, at another take profit, while the first is still waiting.
    sequence.enqueue_order(waiting_order(0.0741, 20.0));

    match sequence.next_action(&core_holds, TEST_CORE) {
        SequenceAction::Place(order) => {
            assert_eq!(order.price, 0.074);
            // Under ITS own generation, not the one the later click queued behind it.
            assert_eq!(order.exit.take_profit_pct, 16.0);
        }
        other => panic!(
            "the waiting order must not be held by a mutation queued behind it: got {}",
            action_name(&other)
        ),
    }

    // And the queue keeps moving: the second click gets its own budget and goes out in its turn.
    burn_retry_budget(&mut sequence, &core_holds);
    match sequence.next_action(&core_holds, TEST_CORE) {
        SequenceAction::Place(order) => {
            assert_eq!(order.price, 0.0741);
            assert_eq!(order.exit.take_profit_pct, 20.0);
        }
        other => panic!(
            "the second order must follow its own generation: got {}",
            action_name(&other)
        ),
    }
}

/// A core that keeps the stop loss on its own 0.1 grid, as Moonbot does, and echoes everything
/// else back unchanged.
///
/// Rounds in `f64` deliberately: the core is Delphi and widens a Single before it rounds, so a
/// stand-in doing the arithmetic in `f32` would be agreeing with the code under test about the one
/// thing worth testing.
fn core_echo(sent: &moonproto::ClientSettingsCommand) -> moonproto::ClientSettingsCommand {
    let mut held = sent.clone();
    held.price_drop_level = ((f64::from(held.price_drop_level) * 10.0).round() / 10.0) as f32;
    held
}

/// Regression target: asking the core to hold a stop loss it rounds away. The generation was then
/// never confirmed, so every manual order spent the full retry budget - three round trips, ~760 ms
/// between the click and the order on BinF2 - before going out under the core's values anyway.
#[test]
fn a_stop_loss_off_the_cores_grid_is_confirmed_at_once() {
    let mut exit = exit_settings(16.0, false);
    exit.stop_loss_pct = -11.42;
    let mut order = waiting_order(0.074, 16.0);
    order.exit = exit;

    let mut sequence = ClientSettingsSequence::new();
    sequence.enqueue_order(order);

    let sent = next_settings(&mut sequence, &moonproto::ClientSettingsCommand::default());
    // What travels is already on the grid, so the core's echo can match it.
    assert_eq!(sent.price_drop_level, -11.4);
    let held = core_echo(&sent);
    sequence.observe_send_success(&sent, 1, Vec::new());
    sequence.observe_update();

    match sequence.next_action(&held, TEST_CORE) {
        SequenceAction::Place(order) => assert_eq!(order.price, 0.074),
        other => panic!(
            "the generation must be confirmed by the first echo, not retried: got {}",
            action_name(&other)
        ),
    }
}

/// Regression target: a manual order outliving the MoonBot process it was priced against. The
/// settings queue beside this one is already forgotten on `ServerRestart`; this one carries live
/// ORDERS, and now that they are no longer deadlocked they would actually reach the replacement
/// instance, carrying a price read off a chart the old process was feeding.
#[test]
fn a_core_restart_forgets_the_orders_queued_for_the_old_process() {
    let core_holds = moonproto::ClientSettingsCommand::default();
    let mut sequence = ClientSettingsSequence::new();
    sequence.enqueue_order(waiting_order(0.074, 16.0));
    let sent = next_settings(&mut sequence, &core_holds);
    sequence.observe_send_success(&sent, 1, Vec::new());

    let (tx, handle) = crate::feed::trade_sound_test_feed();
    sequence.drop_lost_connection(TEST_CORE, &tx);
    assert!(
        matches!(handle.rx.try_recv(), Ok(crate::feed::FeedMsg::EngineActions(results)) if results.len() == 1)
    );

    assert!(sequence.is_idle());
    match sequence.next_action(&core_holds, TEST_CORE) {
        SequenceAction::Idle => {}
        other => panic!(
            "nothing queued for the departed process may be placed on its replacement: got {}",
            action_name(&other)
        ),
    }
}

/// Losing an established connection must clear both stale prices and old settings generations.
#[test]
fn a_lost_connection_drops_waiting_orders_and_settings() {
    let core_holds = moonproto::ClientSettingsCommand::default();
    let mut sequence = ClientSettingsSequence::new();
    let (arm, receipt) = std::sync::mpsc::sync_channel(1);
    sequence.enqueue_order(ManualOrder {
        arm: Some(arm),
        ..waiting_order(0.074, 16.0)
    });
    sequence.enqueue_blacklist(true, "BTC".into());
    sequence.enqueue_temp_blacklist(
        vec![("ACEUSDT".into(), std::time::Duration::from_secs(3600))],
        Vec::new(),
    );

    let (tx, handle) = crate::feed::trade_sound_test_feed();
    sequence.drop_lost_connection(TEST_CORE, &tx);
    assert!(
        matches!(handle.rx.try_recv(), Ok(crate::feed::FeedMsg::EngineActions(results)) if results.len() == 1)
    );
    assert!(matches!(
        receipt.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Disconnected)
    ));

    assert!(sequence.queue.is_empty());
    assert!(sequence.is_idle());
    assert!(matches!(
        sequence.next_action(&core_holds, TEST_CORE),
        SequenceAction::Idle
    ));
}

/// Breakage guarded: a packet sent hours after the core's last settings gave every ban its past
/// hours back and revived one that had run out, because the core takes the rows as they are sent.
#[test]
fn bans_lose_the_time_since_the_snapshot_before_they_are_sent_back() {
    let hour = Duration::from_secs(3600);
    let arrived = std::time::Instant::now();
    let retained = snapshot_with_temp(&[("OLDUSDT", hour), ("LONGUSDT", 24 * hour)]);
    let mut sequence = ClientSettingsSequence::new();
    sequence.see_bans(&retained, arrived);
    let mut settings = sequence.aged(&retained, arrived + 3 * hour);
    // Still there to be lifted, and not to be sent.
    assert!(!temp_blacklist_satisfied(
        &settings,
        &[],
        &["OLDUSDT".into()]
    ));
    drop_run_out(&mut settings);
    let rows = temp_rows(&settings);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].0, "LONGUSDT");
    assert!(rows[0].1.abs_diff(21 * hour) < Duration::from_secs(1));
}

/// Breakage guarded: rows the core has just sent were aged by the hours of the ones before them,
/// which cut short or dropped bans it had set a moment ago.
#[test]
fn new_rows_are_not_aged_by_the_snapshot_before_them() {
    let hour = Duration::from_secs(3600);
    let arrived = std::time::Instant::now();
    let mut sequence = ClientSettingsSequence::new();
    sequence.see_bans(&snapshot_with_temp(&[("BTCUSDT", 9 * hour)]), arrived);
    let fresh = snapshot_with_temp(&[("BTCUSDT", 2 * hour)]);
    let settings = sequence.aged(&fresh, arrived + 8 * hour);
    assert!(temp_rows(&settings)[0].1.abs_diff(2 * hour) < Duration::from_secs(1));
    // The same ban set again comes back with the very same rows; only the event tells it.
    sequence.observe_update();
    let settings = sequence.aged(&fresh, arrived + 20 * hour);
    assert!(temp_rows(&settings)[0].1.abs_diff(2 * hour) < Duration::from_secs(1));
}

/// An AI client is told "confirmed" only by the core's own rows and only once its write left the
/// queue; a write the core did not take, or a lost connection, is told as unknown.
#[test]
fn an_ai_ban_is_told_by_what_the_core_shows() {
    let day = Duration::from_secs(24 * 3600);
    let waiting = || {
        let (reply, answers) = std::sync::mpsc::sync_channel(2);
        let mut sequence = ClientSettingsSequence::new();
        sequence.automation = Some(PendingTempBan {
            adds: Vec::new(),
            removes: vec!["BTCUSDT".into()],
            reply,
        });
        (sequence, answers)
    };
    let status =
        |answers: &std::sync::mpsc::Receiver<Result<crate::automation::Receipt, String>>| {
            let answer = answers.try_recv().ok()?;
            Some(answer.unwrap().value["status"].as_str().unwrap().to_owned())
        };
    let (lifted, held) = (
        snapshot_with_temp(&[]),
        snapshot_with_temp(&[("BTCUSDT", day)]),
    );
    // The menu's ban of the same coin is still on its way: no row yet is not a lift done.
    let (mut sequence, answers) = waiting();
    sequence.enqueue_temp_blacklist(vec![("BTCUSDT".into(), day)], Vec::new());
    sequence.observe_automation(&lifted);
    assert_eq!(status(&answers), None);
    sequence.queue.clear();
    sequence.observe_automation(&lifted);
    assert_eq!(status(&answers).as_deref(), Some("confirmed"));

    let (mut sequence, answers) = waiting();
    sequence.observe_automation(&held);
    assert_eq!(status(&answers).as_deref(), Some("unknown"));

    let (mut sequence, answers) = waiting();
    sequence.prepare_reconnect();
    assert_eq!(status(&answers).as_deref(), Some("unknown"));
}
