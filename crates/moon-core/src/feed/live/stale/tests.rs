use super::*;

/// Debug output would disclose the deployer, planned sell and the exit settings.
#[test]
fn drop_details_exclude_private_payloads() {
    assert_eq!(
        command_detail(&CoreCmd::SwitchDex("PRIVATE".into())),
        "SwitchDex"
    );
    let order = CoreCmd::PlaceOrder {
        arm: None,
        market: "UNIT".into(),
        short: false,
        price: 37.0,
        size: 2.5,
        strategy_id: Some(19),
        exit: Default::default(),
        planned_sell: 76.0,
        sync_exit: true,
    };
    assert_eq!(
        command_detail(&order),
        "PlaceOrder market=UNIT side=long price=37 size=2.5 strat 19"
    );
    let pending = CoreCmd::PlacePendingOrder {
        market: "UNIT".into(),
        short: true,
        trigger_price: 42.0,
        size: 2.5,
        strategy_id: None,
        exit: Default::default(),
        sync_exit: true,
    };
    assert_eq!(
        command_detail(&pending),
        "PlacePendingOrder market=UNIT side=short trigger=42 size=2.5 strat=none"
    );
    for (start, expected) in [
        (true, "StrategiesAction Start"),
        (false, "StrategiesAction Stop"),
    ] {
        assert_eq!(
            command_detail(&CoreCmd::StrategiesAction {
                checks: vec![],
                start_stop: Some(start)
            }),
            expected
        );
    }
    assert_eq!(
        crate::feed::trade::order_strategy(None).to_string(),
        "strat=none"
    );
    assert_eq!(
        crate::feed::trade::order_strategy(Some(0)).to_string(),
        "strat ?"
    );
}

/// A live action queued while the connection is down is not delivered.
///
/// Mutation: deliver when `ready_since` is `None`. A Stop pressed during an outage then waits in
/// MoonProto and fires on the next Ready.
#[test]
fn not_ready_drops() {
    let now = Instant::now();
    assert_eq!(staleness(now, None, now), Some(Stale::NotReady));
}

/// A live action queued before the connection last became operational waited out an outage.
///
/// Mutation: drop the `queued_at < since` check. A command queued an hour ago, during the outage,
/// is delivered the moment the core is back.
#[test]
fn queued_before_ready_drops() {
    let queued = Instant::now();
    let since = queued + Duration::from_secs(1);
    assert_eq!(
        staleness(queued, Some(since), since),
        Some(Stale::BeforeReady)
    );
}

/// A fresh action on an operational connection is delivered; one past the limit is not.
#[test]
fn fresh_delivers_and_old_drops() {
    let since = Instant::now();
    let queued = since + Duration::from_millis(10);
    assert_eq!(staleness(queued, Some(since), queued), None);
    assert_eq!(
        staleness(queued, Some(since), queued + LIVE_TTL),
        None,
        "exactly the limit is still delivered"
    );
    assert_eq!(
        staleness(
            queued,
            Some(since),
            queued + LIVE_TTL + Duration::from_millis(1)
        ),
        Some(Stale::TooOld)
    );
}

/// Trading actions are live; settings and strategy edits are desired state.
#[test]
fn classification_separates_actions_from_state() {
    assert!(is_live_action(&CoreCmd::DisableRunningStrategy {
        id: 7,
        expected_active: vec![7, 8].into(),
        reply: std::sync::mpsc::channel().0,
    }));
    assert!(is_live_action(&CoreCmd::CancelAllOrders));
    assert!(is_live_action(&CoreCmd::SetAutoDetect(false)));
    assert!(is_live_action(&CoreCmd::PanicSellMarket {
        market: "BTCUSDT".into(),
        on: true,
    }));
    assert!(is_live_action(&CoreCmd::StrategiesAction {
        checks: Vec::new(),
        start_stop: Some(false),
    }));
    assert!(!is_live_action(&CoreCmd::StrategiesAction {
        checks: vec![(1, true)],
        start_stop: None,
    }));
    assert!(!is_live_action(&CoreCmd::SetBlacklist {
        on: true,
        text: "BTC".into(),
    }));
    assert!(!is_live_action(&CoreCmd::RefreshProblems));
    // A Compact switch restarts the core: delivered after an outage it would restart a core
    // nobody chose to restart then.
    assert!(is_live_action(&CoreCmd::SetExtremeMemoryMode(true)));
    // A late key change would replace the key after its sender already decided which one holds.
    let change = CoreCmd::ChangeConnectionKey {
        current: crate::config::Secret::new("CURRENTxKEY"),
        replacement: crate::config::Secret::new("NEXTxKEY"),
    };
    assert!(is_live_action(&change));
    let shown = format!("{change:?}");
    assert!(!shown.contains("CURRENTxKEY") && !shown.contains("NEXTxKEY"));
    // A deployer switch delivered after an outage would move a core whose orders the operator
    // last saw before it.
    assert!(is_live_action(&CoreCmd::SwitchDex("xyz".into())));
}

/// A forced cancellation pressed during an outage must not fire whenever the core comes back.
///
/// Mutation: classify `ForceCancelOrder` as desired state. A confirmation answered on an order
/// that has since been joined, split or filled would then force it after the reconnect.
#[test]
fn force_cancel_is_a_live_action() {
    assert!(is_live_action(&CoreCmd::ForceCancelOrder {
        order: 7u64.into()
    }));
}

/// The exchange-wide entry cancellation confirmed during an outage must not fire on reconnect.
///
/// Mutation: classify `CancelAllExchangeBuys` as desired state. A cancellation the user confirmed
/// while the link was down would then sweep whatever entries sit on the exchange whenever the core
/// came back, possibly an hour later and against orders placed since.
#[test]
fn exchange_entry_cancel_is_a_live_action() {
    assert!(is_live_action(&CoreCmd::CancelAllExchangeBuys));
}

/// Arming a trigger key pressed during an outage must not fire whenever the core comes back.
///
/// Mutation: classify `ManageTriggers` as desired state. The key would light the coins after the
/// reconnect, and a strategy starting on it would open orders nobody asked for at that moment.
#[test]
fn trigger_arm_is_a_live_action() {
    assert!(is_live_action(&CoreCmd::ManageTriggers {
        arm: true,
        keys: vec![70],
        coins: crate::feed::TriggerCoins::All,
    }));
}

/// A coin's session reset pressed during an outage must not fire whenever the core comes back.
///
/// Mutation: classify `ResetMarketSession` as desired state. The reset would then land after the
/// reconnect and wipe the session profit the coin earned in between — and re-admit to trading a
/// coin the `SessionProfitMin`/`SessionProfitMax` filters had excluded since.
#[test]
fn market_session_reset_is_a_live_action() {
    assert!(is_live_action(&CoreCmd::ResetMarketSession {
        market: "BTCUSDT".into(),
    }));
}

/// An observer change or cancellation waits out no outage; a refresh may.
///
/// Mutation: classify every watchdog command as state. An Apply pressed during an outage then
/// reaches the core after the reconnect with row ids from the session that went away.
#[test]
fn watchdog_mutations_are_live_and_refresh_is_not() {
    use crate::feed::{WatchdogCmd, WatchdogSettingsEdit};
    assert!(!is_live_action(&CoreCmd::Watchdog(WatchdogCmd::Refresh)));
    assert!(is_live_action(&CoreCmd::Watchdog(WatchdogCmd::Apply(
        WatchdogSettingsEdit::default()
    ))));
    assert!(is_live_action(&CoreCmd::Watchdog(WatchdogCmd::Remove(
        "core-1".into()
    ))));
    assert!(is_live_action(&CoreCmd::Watchdog(WatchdogCmd::CancelBuys)));
}

/// The outgoing-bot and channel actions wait out no outage; the reader and login intents may.
///
/// Mutation: keep every Telegram command as state. A channel reset pressed during an outage would
/// then unbind the channel whenever the core came back.
#[test]
fn telegram_service_actions_are_live_and_reader_intents_are_not() {
    use crate::feed::TelegramCmd;
    assert!(!is_live_action(&CoreCmd::Telegram(TelegramCmd::Refresh)));
    assert!(!is_live_action(&CoreCmd::Telegram(
        TelegramCmd::SetEnabled(true)
    )));
    assert!(is_live_action(&CoreCmd::Telegram(
        TelegramCmd::ResetChannel
    )));
    assert!(is_live_action(&CoreCmd::Telegram(
        TelegramCmd::GenerateChannelPin
    )));
    assert!(is_live_action(&CoreCmd::Telegram(TelegramCmd::SetBotName(
        "Desk".to_string()
    ))));
    assert!(is_live_action(&CoreCmd::Telegram(
        TelegramCmd::SetOutgoingBot {
            own_bot: true,
            token: None,
        }
    )));
}

/// A dropped live action is reported, so a surface waiting on its answer can stop waiting.
///
/// Mutation: drop without calling the hook. The expert window's Apply banner then waits for an
/// acknowledgement of a request that never left the terminal.
#[test]
fn a_dropped_command_is_reported_to_the_hook() {
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(QueuedCmd {
        at: Instant::now(),
        cmd: CoreCmd::Watchdog(crate::feed::WatchdogCmd::CancelBuys),
    })
    .unwrap();
    let mut dropped = Vec::new();
    let next = recv_fresh(&rx, None, 1, &mut |cmd, reason| {
        dropped.push((format!("{cmd:?}"), reason));
    });
    assert!(matches!(next, Err(TryRecvError::Empty)));
    assert_eq!(dropped.len(), 1);
    assert_eq!(dropped[0].1, Stale::NotReady);
}

/// A stale Start/Stop is dropped, but the checkbox edits it carried are still delivered.
///
/// Mutation: drop the whole action. The strategy checkboxes the user changed then never reach the
/// core, and the terminal's view diverges from it.
#[test]
fn stale_strategies_action_keeps_its_checks() {
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(QueuedCmd {
        at: Instant::now(),
        cmd: CoreCmd::StrategiesAction {
            checks: vec![(7, true)],
            start_stop: Some(true),
        },
    })
    .unwrap();
    let mut dropped = 0;
    match recv_fresh(&rx, None, 1, &mut |cmd, _| {
        assert!(matches!(
            cmd,
            CoreCmd::StrategiesAction {
                start_stop: Some(true),
                ..
            }
        ));
        dropped += 1;
    }) {
        Ok(CoreCmd::StrategiesAction { checks, start_stop }) => {
            assert_eq!(checks, vec![(7, true)]);
            assert_eq!(start_stop, None);
            assert_eq!(dropped, 1, "the undelivered Start must be reported");
        }
        other => panic!("expected the checks alone, got {other:?}"),
    }
}

/// The queue drops stale live actions and hands over everything else in order.
///
/// Mutation: return the first command unconditionally. The Stop queued during the outage is then
/// delivered after the connection came back.
#[test]
fn recv_fresh_skips_stale_live_actions_only() {
    let (tx, rx) = std::sync::mpsc::channel();
    let outage = Instant::now();
    let since = outage + Duration::from_secs(5);
    tx.send(QueuedCmd {
        at: outage,
        cmd: CoreCmd::SetAutoDetect(false),
    })
    .unwrap();
    tx.send(QueuedCmd {
        at: outage,
        cmd: CoreCmd::RefreshProblems,
    })
    .unwrap();
    tx.send(QueuedCmd {
        at: Instant::now().max(since),
        cmd: CoreCmd::CancelAllOrders,
    })
    .unwrap();
    assert!(matches!(
        recv_fresh(&rx, Some(since), 1, &mut |_, _| {}),
        Ok(CoreCmd::RefreshProblems)
    ));
    assert!(matches!(
        recv_fresh(&rx, Some(since), 1, &mut |_, _| {}),
        Ok(CoreCmd::CancelAllOrders)
    ));
    assert!(matches!(
        recv_fresh(&rx, Some(since), 1, &mut |_, _| {}),
        Err(TryRecvError::Empty)
    ));
}
