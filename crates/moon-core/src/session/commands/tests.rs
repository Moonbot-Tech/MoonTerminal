//! Regression tests through SessionManager's local command queue and retained snapshots.

use super::*;
use crate::config::{ServerConfig, TakeProfitMode};
use crate::feed::ClientSettings;
use crate::feed::tests::Attempt;
use crate::market::{MarketDataSource, MarketStore};
use crate::session::{CoreSession, CoreStore, conn_sig};
use std::ops::{Deref, DerefMut};
use std::sync::mpsc::Receiver;

pub(in crate::session) const CORE: CoreId = 9_111;

/// Keep the inert feed's receivers alive until the session handle has stopped it.
pub(in crate::session) struct Fixture {
    session: SessionManager,
    _attempts: Receiver<Attempt>,
    done: Receiver<()>,
}

impl Deref for Fixture {
    type Target = SessionManager;

    fn deref(&self) -> &Self::Target {
        &self.session
    }
}

impl DerefMut for Fixture {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.session
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.session.sessions.clear();
        let _ = self.done.recv_timeout(Duration::from_secs(2));
    }
}

/// A session with an inert transport whose command receiver remains alive during the test.
pub(in crate::session) fn fixture(on: bool, text: &str) -> Fixture {
    let config: ServerConfig = serde_json::from_str(r#"{"id":9111,"name":"CORE_A"}"#).unwrap();
    let (handle, attempts, done) = crate::feed::tests::backoff_feed(config.clone());
    attempts.recv_timeout(Duration::from_secs(2)).unwrap();
    let market = MarketStore::shared(0.0);
    let mut store = CoreStore::default();
    store.ensure(CORE);
    store.core_mut(CORE).unwrap().client_settings = Some(ClientSettings {
        take_profit_pct: 0.0,
        take_profit_main_pct: 0.0,
        take_profit_extended: false,
        take_profit_mode: TakeProfitMode::Normal,
        fixed_sell_mode: false,
        stop_loss_pct: 0.0,
        trailing_drop_pct: 0.0,
        use_global_take_profit: false,
        global_take_profit_pct: 0.0,
        panic_if_price_drop: false,
        emu_mode: false,
        buy_iceberg: false,
        sell_iceberg: false,
        sign_orders: false,
        use_stop_market: false,
        vol_drop_level: 0,
        use_blacklist: on,
        blacklist_text: text.to_string(),
        fixed_sell_pcts: [0.0; 6],
        fixed_sell_slot: 1,
        use_manual_strategy: false,
        manual_strategy_id: 0,
    });
    let session = SessionManager {
        blacklists_sent: Default::default(),
        trade_sounds: Vec::new(),
        trade_sound_epochs: Default::default(),
        catchup_last: Default::default(),
        catchup_unknown: Default::default(),
        catchup_running: Default::default(),
        sessions: vec![CoreSession {
            id: CORE,
            name: config.name.clone(),
            group: config.group.clone(),
            conn_sig: conn_sig(&config),
            handle,
        }],
        config_order: Vec::new(),
        feed_wake: None,
        order_retirement: Default::default(),
        store,
        market_source: MarketDataSource::new(market.clone()),
        market,
        mode: Default::default(),
        core_venue: Default::default(),
        core_base: Default::default(),
        core_market: Default::default(),
        core_spot_currencies: Default::default(),
        market_switches: Default::default(),
        core_provider: Default::default(),
        providers: Default::default(),
        ready_lapses: Default::default(),
        silent_providers: Default::default(),
        wanted: Default::default(),
        pending_drop: Default::default(),
        wanted_orderbook: Default::default(),
        pending_ob_drop: Default::default(),
        last_cmd: Default::default(),
        compact_split: Default::default(),
        core_updates: Default::default(),
        identity_respawns: Default::default(),
        dial_confirmed: Default::default(),
    };
    Fixture {
        session,
        _attempts: attempts,
        done,
    }
}

/// Publish one full list snapshot and reconcile accepted intents like the session drain.
fn echo(session: &mut SessionManager, on: bool, text: &str) {
    let cs = session
        .store
        .core_mut(CORE)
        .unwrap()
        .client_settings
        .as_mut()
        .unwrap();
    cs.use_blacklist = on;
    cs.blacklist_text = text.to_string();
    session.observe_blacklist_echo(CORE, false);
}

/// Assert the most recently recorded list write independently of the published echo.
fn assert_sent(session: &SessionManager, on: bool, text: &str) {
    let writes = session.blacklists_sent.lock().unwrap();
    assert_eq!(writes[&(CORE, None)].sent, (on, text.to_string()));
}

#[test]
fn menu_follows_queued_add_lift_expiry_and_external_edits() {
    let mut session = fixture(true, "XBETA");
    session.write_core_blacklist(CORE, "XALPHA", false).unwrap();
    assert!(session.pending_blacklists(CORE)[&None].1.contains("XALPHA"));
    assert_eq!(session.blacklist_text(CORE, None), "XBETA,XALPHA");
    assert_eq!(session.blacklist_text(CORE, Some(1)), "");
    session.write_core_blacklist(CORE, "XALPHA", true).unwrap();
    assert!(session.pending_blacklists(CORE).is_empty());
    echo(&mut session, true, "XBETA,XALPHA");
    assert_eq!(session.pending_blacklists(CORE)[&None].1, "XBETA");
    assert_eq!(session.blacklist_text(CORE, None), "XBETA");
    echo(&mut session, true, "XOTHER");
    assert!(session.pending_blacklists(CORE).is_empty());
    session.write_core_blacklist(CORE, "XALPHA", false).unwrap();
    assert_sent(&session, true, "XOTHER,XALPHA");
    session
        .blacklists_sent
        .lock()
        .unwrap()
        .get_mut(&(CORE, None))
        .unwrap()
        .at -= BLACKLIST_ECHO_WAIT;
    assert!(session.pending_blacklists(CORE).is_empty());
    assert_eq!(session.blacklist_text(CORE, None), "XOTHER");
}

#[test]
fn a_second_click_can_lift_a_temporary_ban_before_the_echo() {
    let session = fixture(false, "");
    session
        .set_temp_ban(CORE, "XALPHA".into(), Some(Duration::from_secs(3600)))
        .unwrap();
    assert!(
        session
            .effective_temp_ban_until_ms(CORE, "xalpha")
            .is_some()
    );
    session.set_temp_ban(CORE, "XALPHA".into(), None).unwrap();
    assert_eq!(session.effective_temp_ban_until_ms(CORE, "XALPHA"), None);
}

/// A single uncontested insertion restores the original formatting and switch.
#[test]
fn add_then_revert_restores_text_byte_for_byte() {
    for text in ["", "A,B", "A, B", "A,B,"] {
        let session = fixture(false, text);
        let undo = session
            .add_to_blacklist(CORE, None, "XALPHA")
            .unwrap()
            .unwrap();
        assert!(undo(&session).unwrap());
        assert_sent(&session, false, text);
    }
}

/// The next command may be queued before any echo, and owns its added token.
#[test]
fn add_a_then_b_before_echo_revert_a_keeps_b_and_flag() {
    let session = fixture(false, "");
    let undo = session
        .add_to_blacklist(CORE, None, "XALPHA")
        .unwrap()
        .unwrap();
    session.add_to_blacklist(CORE, None, "XBETA").unwrap();
    assert!(undo(&session).unwrap());
    assert_sent(&session, true, "XBETA");
}

/// A snapshot of the first write cannot displace the newer pending list.
#[test]
fn undo_with_in_flight_intermediate_echo_removes_only_token() {
    let mut session = fixture(false, "");
    let undo = session
        .add_to_blacklist(CORE, None, "XALPHA")
        .unwrap()
        .unwrap();
    session.add_to_blacklist(CORE, None, "XBETA").unwrap();
    echo(&mut session, true, "XALPHA");
    assert!(undo(&session).unwrap());
    assert_sent(&session, true, "XBETA");
}

/// A replacement with identical text can have a different owner for the original token.
#[test]
fn undo_after_lift_and_readd_does_nothing() {
    let mut session = fixture(false, "");
    let older = session
        .add_to_blacklist(CORE, None, "XALPHA")
        .unwrap()
        .unwrap();
    echo(&mut session, true, "XALPHA");
    session.write_core_blacklist(CORE, "xalpha", true).unwrap();
    let newer = session
        .add_to_blacklist(CORE, None, "XALPHA")
        .unwrap()
        .unwrap();
    assert!(!older(&session).unwrap());
    assert_sent(&session, true, "XALPHA");
    assert!(newer(&session).unwrap());
    assert_sent(&session, true, "");
}

/// Core Settings and the coin menu must share the same write tracker.
#[test]
fn undo_does_not_erase_queued_settings_edit() {
    let mut session = fixture(false, "");
    let undo = session
        .add_to_blacklist(CORE, None, "XALPHA")
        .unwrap()
        .unwrap();
    echo(&mut session, true, "XALPHA");
    session
        .set_blacklist(CORE, true, "XALPHA, XBETA,".to_string())
        .unwrap();
    assert!(undo(&session).unwrap());
    assert_sent(&session, true, " XBETA,");
}

/// A competing edit owns its text and switch except for the inserted token.
#[test]
fn revert_after_intervening_edit_removes_only_token() {
    let mut session = fixture(false, "A,B,");
    let undo = session
        .add_to_blacklist(CORE, None, "XALPHA")
        .unwrap()
        .unwrap();
    echo(&mut session, true, "XALPHA, B, XCETUS,");
    assert!(undo(&session).unwrap());
    assert_sent(&session, true, " B, XCETUS,");
}

/// The preexisting enabled switch survives exact-text undo.
#[test]
fn revert_does_not_disable_flag_it_did_not_enable() {
    let session = fixture(true, "A, B");
    let undo = session
        .add_to_blacklist(CORE, None, "XALPHA")
        .unwrap()
        .unwrap();
    assert!(undo(&session).unwrap());
    assert_sent(&session, true, "A, B");
}

/// A single existing token can enable a list without being counted as a new entry.
#[test]
fn enabling_existing_token_does_not_return_inverse() {
    let session = fixture(false, "A, XALPHA");
    assert!(
        session
            .add_to_blacklist(CORE, None, "xalpha")
            .unwrap()
            .is_none()
    );
    assert_sent(&session, true, "A, XALPHA");
}

/// A bulk click owns its switch change even if its first coin was already present.
#[test]
fn multi_undo_disables_flag_it_enabled_even_if_first_coin_was_listed() {
    let session = fixture(false, "XALPHA");
    let (coins, undo) = session
        .add_many_to_blacklist(CORE, &["XALPHA", "XBETA"])
        .unwrap()
        .unwrap();
    assert_eq!(coins, ["XBETA"]);
    assert_sent(&session, true, "XALPHA,XBETA");
    assert!(undo(&session).unwrap());
    assert_sent(&session, false, "XALPHA");
}

/// Undo of a second pending temp ban restores the first, which can still be undone.
#[test]
fn temp_undo_second_click_before_echo_restores_first_ban() {
    let session = fixture(false, "");
    let first = session
        .add_temp_ban_with_undo(CORE, "XALPHAUSDT".to_string(), Duration::from_secs(3600))
        .unwrap();
    let second = session
        .add_temp_ban_with_undo(CORE, "XALPHAUSDT".to_string(), Duration::from_secs(14_400))
        .unwrap();
    assert!(second(&session).unwrap());
    assert!(first(&session).unwrap());
}

/// A later refresh on the market supersedes the earlier inverse before the feed echoes.
#[test]
fn temp_undo_skips_when_ban_refreshed_later() {
    let session = fixture(false, "");
    let older = session
        .add_temp_ban_with_undo(CORE, "XALPHAUSDT".to_string(), Duration::from_secs(3600))
        .unwrap();
    let newer = session
        .add_temp_ban_with_undo(CORE, "XALPHAUSDT".to_string(), Duration::from_secs(3600))
        .unwrap();
    assert!(!older(&session).unwrap());
    assert!(newer(&session).unwrap());
}

/// The menu's forced cancellation reaches the core queue as its own command, never as a cancel.
///
/// Mutation: make `force_cancel_order` send `CoreCmd::CancelOrder`. The confirmation the user
/// accepted would then promise the background cancellation and get the ordinary one, which a
/// stuck order already ignores. This stops at the session queue: the feed's mapping onto
/// `orders().force_cancel` needs a live `MoonClient` and is not reached here.
#[test]
fn force_cancel_queues_its_own_command() {
    let session = fixture(false, "");
    session.force_cancel_order(CORE, 4242u64.into()).unwrap();
    let (_, queued, _) = session
        ._attempts
        .recv_timeout(Duration::from_secs(10))
        .expect("the retry loop's second attempt drains the queue");
    let kinds: Vec<_> = queued.iter().map(|q| &q.cmd).collect();
    assert!(
        kinds
            .iter()
            .any(|cmd| matches!(cmd, crate::feed::CoreCmd::ForceCancelOrder { order } if order.uid() == 4242)),
        "force cancel was not queued: {kinds:?}"
    );
    assert!(
        !kinds
            .iter()
            .any(|cmd| matches!(cmd, crate::feed::CoreCmd::CancelOrder { .. })),
        "force cancel must not fall back to the ordinary cancel: {kinds:?}"
    );
}

/// Mark the fixture core connected and say whether it has reported the 7.73 N1 build.
fn set_exchange_cancel_state(session: &mut SessionManager, ready: bool, n1: bool) {
    let data = session.store.core_mut(CORE).unwrap();
    data.status = if ready {
        crate::feed::ConnStatus::Ready
    } else {
        crate::feed::ConnStatus::Disconnected
    };
    data.features = crate::feed::CoreFeatures {
        exchange_buys_cancel: n1,
        ..Default::default()
    };
}

/// A confirmed exchange-entry cancellation queues exactly one command of its own, even with an
/// empty local order snapshot.
///
/// Mutations it catches: route the call to `CancelMarketBuys`/`CancelAllOrders` (the core's own
/// BUY/pending or the account-wide cancel would run instead of the Markets Table action), send it
/// once per local market (an empty snapshot then sends nothing), or send it twice. The feed's
/// mapping onto `trade().cancel_all_exchange_buys()` needs a live `MoonClient` and is not reached
/// here.
#[test]
fn exchange_entry_cancel_queues_one_command_with_an_empty_snapshot() {
    let mut session = fixture(false, "");
    set_exchange_cancel_state(&mut session, true, true);
    assert!(session.store.core(CORE).unwrap().orders.is_empty());
    session.cancel_exchange_entries(CORE).unwrap();
    let (_, queued, _) = session
        ._attempts
        .recv_timeout(Duration::from_secs(10))
        .expect("the retry loop's second attempt drains the queue");
    let kinds: Vec<_> = queued.iter().map(|q| &q.cmd).collect();
    let sent = kinds
        .iter()
        .filter(|cmd| matches!(cmd, crate::feed::CoreCmd::CancelAllExchangeBuys))
        .count();
    assert_eq!(sent, 1, "exactly one exchange cancellation: {kinds:?}");
    assert!(
        !kinds.iter().any(|cmd| matches!(
            cmd,
            crate::feed::CoreCmd::CancelMarketBuys { .. } | crate::feed::CoreCmd::CancelAllOrders
        )),
        "the exchange cancellation must not fall back to another cancel: {kinds:?}"
    );
}

/// A core that is offline, or connected without proving 7.73 N1, gets nothing queued.
///
/// Mutation: drop either refusal in `cancel_exchange_entries`. An older core silently ignores
/// the request, so the toast would claim a cancellation that never happens; an offline core would
/// take it whenever it reconnects. A sentinel command queued afterwards proves the queue was read.
#[test]
fn exchange_entry_cancel_refuses_offline_and_unproved_cores() {
    let mut session = fixture(false, "");
    set_exchange_cancel_state(&mut session, false, true);
    assert!(session.cancel_exchange_entries(CORE).is_err());
    set_exchange_cancel_state(&mut session, true, false);
    assert!(session.cancel_exchange_entries(CORE).is_err());
    session
        .cancel_market_buys(CORE, "SENTINELUSDT".to_string())
        .unwrap();
    let (_, queued, _) = session
        ._attempts
        .recv_timeout(Duration::from_secs(10))
        .expect("the retry loop's second attempt drains the queue");
    let kinds: Vec<_> = queued.iter().map(|q| &q.cmd).collect();
    assert!(
        kinds
            .iter()
            .any(|cmd| matches!(cmd, crate::feed::CoreCmd::CancelMarketBuys { .. })),
        "the sentinel must have been drained: {kinds:?}"
    );
    assert!(
        !kinds
            .iter()
            .any(|cmd| matches!(cmd, crate::feed::CoreCmd::CancelAllExchangeBuys)),
        "a refused request must not reach the queue: {kinds:?}"
    );
}

/// A coin's session reset queues exactly one command naming that market, trimmed.
///
/// Mutations it catches: route it to `ResetProfit` (the loss-stop window would move instead of the
/// coin's session), drop the market or send it untrimmed (the core matches markets by exact name,
/// so a padded one resets nothing), or queue it twice.
#[test]
fn market_session_reset_queues_one_command_for_that_market() {
    let mut session = fixture(false, "");
    set_exchange_cancel_state(&mut session, true, false);
    session.reset_market_session(CORE, " BTCUSDT ").unwrap();
    let (_, queued, _) = session
        ._attempts
        .recv_timeout(Duration::from_secs(10))
        .expect("the retry loop's second attempt drains the queue");
    let resets: Vec<_> = queued
        .iter()
        .filter_map(|q| match &q.cmd {
            crate::feed::CoreCmd::ResetMarketSession { market } => Some(market.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(resets, ["BTCUSDT"]);
    assert!(
        !queued
            .iter()
            .any(|q| matches!(q.cmd, crate::feed::CoreCmd::ResetProfit(_))),
        "a coin's session reset must not reset the account profit counter"
    );
}

/// An arm queues one command with the keys deduplicated and the coin names trimmed.
///
/// Mutations it catches: drop the dedup (a key armed twice), send names untrimmed (the core
/// matches markets by exact name), turn a named list into every coin, or flip arm and clear.
#[test]
fn trigger_arm_queues_one_command_with_clean_keys_and_coins() {
    let mut session = fixture(false, "");
    set_exchange_cancel_state(&mut session, true, false);
    session
        .manage_triggers(
            CORE,
            true,
            &[71, 70, 71],
            crate::feed::TriggerCoins::Named(vec![" BTCUSDT ".into(), "".into(), "ETHUSDT".into()]),
        )
        .unwrap();
    let (_, queued, _) = session
        ._attempts
        .recv_timeout(Duration::from_secs(10))
        .expect("the retry loop's second attempt drains the queue");
    let sent: Vec<_> = queued
        .iter()
        .filter_map(|q| match &q.cmd {
            crate::feed::CoreCmd::ManageTriggers { arm, keys, coins } => {
                Some((*arm, keys.clone(), coins.clone()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        sent,
        vec![(
            true,
            vec![70, 71],
            crate::feed::TriggerCoins::Named(vec!["BTCUSDT".into(), "ETHUSDT".into()])
        )]
    );
}

/// No keys, a key out of range, a named list with no coin, or an offline core: nothing queued.
///
/// Mutation: drop any refusal in `manage_triggers`. An empty list read as every coin arms every
/// slave of the core with one misclick; key 0 or 203 is not a key; an offline core would take the
/// arm whenever it reconnects and open orders then.
#[test]
fn trigger_arm_refuses_bad_keys_no_coin_and_an_offline_core() {
    let mut session = fixture(false, "");
    set_exchange_cancel_state(&mut session, true, false);
    let all = || crate::feed::TriggerCoins::All;
    assert!(session.manage_triggers(CORE, true, &[], all()).is_err());
    assert!(session.manage_triggers(CORE, true, &[0], all()).is_err());
    assert!(session.manage_triggers(CORE, true, &[203], all()).is_err());
    assert!(
        session
            .manage_triggers(
                CORE,
                false,
                &[5],
                crate::feed::TriggerCoins::Named(vec!["  ".into()])
            )
            .is_err()
    );
    set_exchange_cancel_state(&mut session, false, false);
    assert!(session.manage_triggers(CORE, true, &[5], all()).is_err());
    set_exchange_cancel_state(&mut session, true, false);
    session
        .cancel_market_buys(CORE, "SENTINELUSDT".to_string())
        .unwrap();
    let (_, queued, _) = session
        ._attempts
        .recv_timeout(Duration::from_secs(10))
        .expect("the retry loop's second attempt drains the queue");
    let kinds: Vec<_> = queued.iter().map(|q| &q.cmd).collect();
    assert!(
        kinds
            .iter()
            .any(|cmd| matches!(cmd, crate::feed::CoreCmd::CancelMarketBuys { .. })),
        "the sentinel must have been drained: {kinds:?}"
    );
    assert!(
        !kinds
            .iter()
            .any(|cmd| matches!(cmd, crate::feed::CoreCmd::ManageTriggers { .. })),
        "a refused arm must not reach the queue: {kinds:?}"
    );
}

/// An empty market or an offline core gets nothing queued.
///
/// Mutation: drop either refusal in `reset_market_session`. MoonProto sends an empty name as
/// "every market", so one click would reset every coin's session; an offline core would take the
/// reset whenever it reconnects. A sentinel queued afterwards proves the queue was read.
#[test]
fn market_session_reset_refuses_an_empty_market_and_an_offline_core() {
    let mut session = fixture(false, "");
    set_exchange_cancel_state(&mut session, true, false);
    assert!(session.reset_market_session(CORE, "").is_err());
    assert!(session.reset_market_session(CORE, "   ").is_err());
    set_exchange_cancel_state(&mut session, false, false);
    assert!(session.reset_market_session(CORE, "BTCUSDT").is_err());
    session
        .cancel_market_buys(CORE, "SENTINELUSDT".to_string())
        .unwrap();
    let (_, queued, _) = session
        ._attempts
        .recv_timeout(Duration::from_secs(10))
        .expect("the retry loop's second attempt drains the queue");
    let kinds: Vec<_> = queued.iter().map(|q| &q.cmd).collect();
    assert!(
        kinds
            .iter()
            .any(|cmd| matches!(cmd, crate::feed::CoreCmd::CancelMarketBuys { .. })),
        "the sentinel must have been drained: {kinds:?}"
    );
    assert!(
        !kinds
            .iter()
            .any(|cmd| matches!(cmd, crate::feed::CoreCmd::ResetMarketSession { .. })),
        "a refused reset must not reach the queue: {kinds:?}"
    );
}

/// A hide/restore whose rows carry no report database epoch cannot be bound to a database
/// (MoonBot 7.74 F6+ rejects it), so it is refused before reaching the feed with an error the
/// Report panel recognises; a selection with an epoch is queued.
#[test]
fn a_report_hide_without_an_epoch_is_refused_before_sending() {
    let session = fixture(false, "");
    let refused = session
        .set_report_rows_deleted_ids(CORE, 0, true, vec![10, 11])
        .expect_err("epoch 0 must not send");
    assert!(refused.is::<ReportEpochMissing>());
    assert!(
        session
            .hide_report_rows_for_purge(CORE, 0, vec![10])
            .expect_err("purge also requires a checkpoint")
            .is::<ReportEpochMissing>()
    );
    session
        .set_report_rows_deleted_ids(CORE, -7, false, vec![10, 11])
        .expect("a negative epoch is a valid database identity");
    let purge = session
        .hide_report_rows_for_purge(CORE, -7, vec![12])
        .unwrap();
    let (_, queued, _) = session
        ._attempts
        .recv_timeout(Duration::from_secs(10))
        .expect("the retry loop's second attempt drains the queue");
    let sent: Vec<_> = queued
        .iter()
        .filter_map(|q| match &q.cmd {
            crate::feed::CoreCmd::SetReportRowsDeleted {
                epoch,
                deleted,
                awaited,
                ticket,
                ..
            } => Some((*epoch, *deleted, *awaited, *ticket)),
            _ => None,
        })
        .collect();
    // Neither epoch-zero request left, and only the purge has a waiter.
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!((sent[0].0, sent[0].1, sent[0].2), (-7, false, false));
    assert_eq!(sent[1], (-7, true, true, purge));
}

/// Breakage: gating by the version number, or not at all, sends the check to a core that never
/// said it knows it; asking a core that is checking queues the same check twice.
#[test]
fn a_test_build_check_goes_only_to_a_connected_core_that_reports_and_is_idle() {
    use crate::feed::{ConnStatus, CoreTestBuild, CoreTestBuildStatus as Status};
    let mut session = fixture(false, "");
    let report = |status| {
        Some(CoreTestBuild {
            status,
            latest: None,
            error: String::new(),
        })
    };
    for (status, build, sent) in [
        (ConnStatus::Ready, None, false),
        (ConnStatus::Ready, report(Status::Unknown), true),
        (ConnStatus::Ready, report(Status::Ready), true),
        (ConnStatus::Ready, report(Status::Failed), true),
        (ConnStatus::Ready, report(Status::Checking), false),
        (ConnStatus::Connecting, report(Status::Ready), false),
    ] {
        let data = session.store.core_mut(CORE).unwrap();
        data.status = status;
        // A new build that would pass any version gate.
        data.server_version = Some(775);
        data.core_test_build = build.clone();
        assert_eq!(
            session.check_core_test_build(CORE).is_ok(),
            sent,
            "{build:?}"
        );
    }
}

/// The AI access switch is process-wide, so one test walks all of it: off by default and then
/// refusing AI reads by name, on without touching a session, and waking every core's feed.
#[test]
fn the_ai_access_switch_wakes_feeds_and_gates_agent_reads() {
    let mut session = fixture(true, "");
    let (_tx, handle, wakes) = crate::feed::order_gate_test_feed();
    session.sessions.push(CoreSession {
        id: CORE + 1,
        name: "CORE_B".into(),
        group: String::new(),
        conn_sig: 0,
        handle,
    });
    let read = |session: &SessionManager| {
        let deadline = Instant::now() + Duration::from_secs(1);
        let probe = session
            .automation_market_probe(
                CORE + 1,
                crate::automation::markets::MarketProbeKind::Stats,
                deadline,
            )
            .map(|_| ());
        let book = session
            .automation_observe_book(
                CORE + 1,
                "BTCUSDT",
                false,
                1,
                deadline,
                std::sync::Arc::new(|_| {}),
            )
            .map(|_| ());
        [probe, book].map(|result| result.unwrap_err().to_string())
    };
    assert!(read(&session).iter().all(|e| e.contains("AI access")));
    assert!(wakes.try_recv().is_err());

    session.set_ai_access(true);
    assert!(wakes.try_recv().is_ok());
    assert!(read(&session).iter().all(|e| e == "core is not connected"));

    session.set_ai_access(false);
    assert!(wakes.try_recv().is_ok());
    assert!(read(&session).iter().all(|e| e.contains("AI access")));
}

/// A capture's lines land in the terminal's Log panel and file, so an AI may not start the log of
/// a core whose log the user turned off; releasing it stays allowed.
#[test]
fn an_agent_log_capture_cannot_turn_on_a_log_the_user_turned_off() {
    let mut session = fixture(true, "");
    let refused = |session: &SessionManager, on: bool| {
        // The inert feed has no client, which is the next thing the call needs.
        session
            .automation_logs(CORE, on)
            .unwrap_err()
            .to_string()
            .contains("turned off")
    };
    assert!(!refused(&session, true));
    session.sessions[0].handle.log_kept = false;
    assert!(refused(&session, true));
    assert!(!refused(&session, false));
}

/// An outage leaves the command channel open. The dialog must know immediately that no sale
/// was queued, and reconnecting cannot deliver a sale the trader was told did not leave.
#[test]
fn disconnected_sell_refuses_before_queueing() {
    let mut session = fixture(false, "");
    set_exchange_cancel_state(&mut session, false, false);
    let sell = |s: &SessionManager| {
        [
            s.market_sell_position(CORE, "BTCUSDT".into()),
            s.market_sell_token(CORE, "BTCUSDT".into(), 1.0, 100.0),
            s.limit_close_position(CORE, "BTCUSDT".into(), vec![]),
            s.limit_sell_token(CORE, "BTCUSDT".into(), 1.0, 105.0),
        ]
    };
    assert!(sell(&session).iter().all(Result::is_err));
    set_exchange_cancel_state(&mut session, true, false);
    assert!(sell(&session).iter().all(Result::is_ok));
    let (_, queued, _) = session
        ._attempts
        .recv_timeout(Duration::from_secs(10))
        .unwrap();
    assert_eq!(queued.len(), 4);
}

/// An invalid amount neither enters the queue nor reports a successful transfer.
#[test]
fn transfer_requires_finite_positive_quantity() {
    let mut session = fixture(false, "");
    set_exchange_cancel_state(&mut session, false, false);
    let send = |session: &SessionManager, qty| {
        session.transfer_asset(
            CORE,
            "USDT".into(),
            qty,
            WalletKind::Spot,
            WalletKind::Futures,
        )
    };
    assert!(send(&session, 1.25).is_err());
    set_exchange_cancel_state(&mut session, true, false);
    for amount in [f64::NAN, f64::INFINITY, -5.0, 0.0] {
        assert!(send(&session, amount).is_err());
    }
    send(&session, 1.25).unwrap();
    let (_, queued, _) = session
        ._attempts
        .recv_timeout(Duration::from_secs(10))
        .unwrap();
    assert_eq!(queued.len(), 1);
    assert!(matches!(
        queued[0].cmd,
        CoreCmd::TransferAsset { qty: 1.25, .. }
    ));
}
