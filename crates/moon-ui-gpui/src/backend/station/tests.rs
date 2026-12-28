//! Bot ownership, Settings draft preservation and station access lifecycle decisions.
use super::{StationJobs, can_restore_bot, job, restore_bot, save_returned_bot};
use crate::test_support::SharedWindowGuard as RestoreWindow;
use moon_core::config::AppConfig;
use moon_core::config::telegram_access::TelegramChatAccess;
use moon_core::config::{Secret, TelegramConfig};
use moon_core::market::trade_replay;
use moon_core::station_api::Access;
use moon_core::station_api::TapeWindow;
use moon_remote::hosts::Host;
use moon_remote::ssh::Target;
use moon_remote::station::access::AddressChange;
use moon_remote::station::bot::ReturnedBot;

/// Supply an isolated destination without contacting the station or reading saved hosts.
fn window_target() -> Target {
    Target {
        host: "synthetic.invalid".into(),
        port: 22,
    }
}

#[test]
fn a_quiet_read_reserves_the_first_button_until_it_starts() {
    use super::Kind;

    let mut station = StationJobs::default();
    let target = window_target();
    station.begin_job(
        Kind::Quiet,
        &job::Job::Status {
            target: target.clone(),
        },
    );
    assert!(!station.busy());
    assert!(station.queue_user(job::Job::Update {
        target: target.clone()
    }));
    assert!(station.busy());
    assert!(!station.queue_user(job::Job::Logs { target }));
    assert_eq!(
        station.running_label,
        Some(job::JobButton::Key("telegram.server.update"))
    );
    station.running = false;
    assert!(matches!(
        station.waiting.take(),
        Some(job::Job::Update { .. })
    ));
    assert!(!station.busy());
}

/// Build the real tape job used by the production admission helper.
fn window_job(tape: TapeWindow) -> job::Job {
    job::Job::Tape {
        target: window_target(),
        tape,
        catchup: None,
        keep: None,
    }
}

/// Supply a bot response with an explicit capability report, including an unsupported station.
fn window_answer(tape: Option<TapeWindow>) -> job::Done {
    let job::Done::Ok {
        bot: Some(mut bot), ..
    } = synthetic_station_answer()
    else {
        unreachable!();
    };
    bot.tape = tape;
    job::Done::Ok {
        transferred: false,
        bot: Some(bot),
    }
}

/// A successful Tape job reports no bot, so the completion must schedule verification.
fn window_ok() -> job::Done {
    job::Done::Ok {
        transferred: false,
        bot: None,
    }
}

/// A failed window write is latched rather than retried immediately from its own end.
fn window_failed() -> job::Done {
    job::Done::Failed {
        kind: "test failure",
        reason: "synthetic timeout".into(),
        station_may_poll: false,
    }
}

/// Automatic zone failures must not refill the failed window write's attempt budget.
#[test]
fn barrier_b6_zone_and_window_failures_stop_alternating() {
    let local = TapeWindow {
        margin_s: 600,
        long_position_min: 30,
    };
    let old = TapeWindow {
        margin_s: 180,
        long_position_min: 5,
    };
    let mut jobs = StationJobs {
        window_reconciled: true,
        ..StationJobs::default()
    };
    jobs.apply_quiet(window_answer(Some(old)));
    let mut writes = 0;
    for _ in 0..8 {
        if jobs.window_step(local).push.is_none() {
            break;
        }
        writes += 1;
        jobs.begin_job(super::Kind::Window, &window_job(local));
        jobs.apply_window(window_failed());
        jobs.begin_job(
            super::Kind::Zone,
            &job::Job::BotState {
                target: window_target(),
            },
        );
        jobs.apply_quiet(window_failed());
    }
    assert!(writes <= 2, "automatic jobs looped {writes} times");
    assert!(jobs.window_step(local).push.is_none());
}

/// An answered old station must disarm reconnect instead of being read every fifteen minutes.
#[test]
fn unsupported_station_disarms_reconnect_after_a_failed_read() {
    let mut jobs = StationJobs {
        known: Some(window_target()),
        ..StationJobs::default()
    };
    jobs.apply_quiet(window_failed());
    assert!(jobs.reconnect_at.is_some());
    jobs.apply_quiet(window_answer(None));
    assert!(jobs.reconnect_at.is_none());
    assert!(!jobs.reconnect_due(i64::MAX));
    jobs.apply_quiet(window_failed());
    assert!(
        jobs.reconnect_at.is_none(),
        "unsupported remains final until the station is forgotten"
    );
}

/// Unrelated completions may retry a write without repeating an unchanged failure in the UI.
#[test]
fn repeated_window_failure_is_logged_once_per_payload() {
    let mut jobs = StationJobs::default();
    let tape = TapeWindow {
        margin_s: 600,
        long_position_min: 30,
    };
    for _ in 0..3 {
        jobs.begin_job(super::Kind::Window, &window_job(tape));
        jobs.apply_window(window_failed());
        jobs.begin_job(super::Kind::Quiet, &window_job(tape));
        jobs.apply_quiet(window_answer(Some(tape)));
    }
    assert_eq!(jobs.lines, ["synthetic timeout"]);
}

/// Losing the component-wise maximum or releasing a latch on its own completion shrinks tape
/// or retries forever; unrelated reads and user work release a failed attempt.
#[test]
fn shared_window_reconciles_once_and_retries_only_after_unrelated_work() {
    use super::Kind;
    let local = TapeWindow {
        margin_s: 180,
        long_position_min: 5,
    };
    let larger = TapeWindow {
        margin_s: 600,
        long_position_min: 10,
    };
    let mixed = TapeWindow {
        margin_s: 600,
        long_position_min: 3,
    };
    let effective = TapeWindow {
        margin_s: 600,
        long_position_min: 5,
    };
    let mut jobs = StationJobs::default();
    jobs.apply_quiet(window_answer(Some(larger)));
    let step = jobs.window_step(local);
    assert_eq!(step.adopt, Some(larger));
    assert_eq!(step.push, None);
    assert!(step.reconciled);

    for unrelated in [Kind::Quiet, Kind::User] {
        let mut jobs = StationJobs::default();
        jobs.apply_quiet(window_answer(Some(mixed)));
        let step = jobs.window_step(local);
        assert_eq!(step.adopt, Some(effective));
        assert_eq!(step.push, Some(effective));
        jobs.begin_job(Kind::Window, &window_job(step.push.unwrap()));
        assert!(!jobs.busy(), "automatic writes must allow queued user work");
        jobs.apply_window(window_failed());
        assert_eq!(jobs.lines, ["synthetic timeout"]);
        assert!(!jobs.pending_refresh);
        assert_eq!(jobs.window_step(effective).push, None);
        let read = job::Job::BotState {
            target: window_target(),
        };
        jobs.begin_job(unrelated, &read);
        jobs.apply_quiet(window_answer(Some(mixed)));
        jobs.running = false;
        assert_eq!(jobs.window_step(effective).push, Some(effective));
        let lower = TapeWindow {
            margin_s: 120,
            long_position_min: 5,
        };
        let step = jobs.window_step(lower);
        assert_eq!(step.adopt, None);
        assert_eq!(step.push, Some(lower));
        jobs.begin_job(Kind::Window, &window_job(lower));
        jobs.apply_window(window_failed());
        let changed = TapeWindow {
            margin_s: 180,
            long_position_min: 5,
        };
        assert_eq!(jobs.window_step(changed).push, Some(changed));
    }
    let mut unsupported = StationJobs::default();
    unsupported.apply_quiet(window_answer(None));
    let step = unsupported.window_step(local);
    assert!(step.adopt.is_none() && step.push.is_none() && !step.reconciled);
}

/// Reusing the one-shot prefetch latch or retrying before the deadline loses offline startup
/// recovery; continued failures double the delay and a tape report stops reconnecting.
#[test]
fn shared_window_reconnect_obeys_deadlines_backoff_and_reconciliation() {
    use super::Kind;
    let mut jobs = StationJobs {
        known: Some(window_target()),
        ..StationJobs::default()
    };
    let (read, kind) = jobs.prefetch_read().unwrap();
    jobs.begin_job(kind, &read);
    jobs.running = false;
    jobs.apply_quiet(window_failed());
    let first = jobs.reconnect_at.unwrap();
    assert_eq!(jobs.reconnect_delay_ms, 60_000);
    assert!(jobs.reconnect_read(first - 1).is_none());
    let (read, kind) = jobs.reconnect_read(first).unwrap();
    assert!(kind == Kind::Quiet);
    assert!(jobs.reconnect_read(first).is_none());
    jobs.begin_job(kind, &read);
    jobs.running = false;
    jobs.apply_quiet(window_failed());
    assert_eq!(jobs.reconnect_delay_ms, 120_000);
    let second = jobs.reconnect_at.unwrap();
    let (read, kind) = jobs.reconnect_read(second).unwrap();
    jobs.begin_job(kind, &read);
    let tape = TapeWindow {
        margin_s: 600,
        long_position_min: 10,
    };
    jobs.apply_quiet(window_answer(Some(tape)));
    jobs.running = false;
    assert_eq!(jobs.window_step(tape).push, None);
    assert!(jobs.window_reconciled);
    assert_eq!(jobs.reconnect_at, None);
    assert!(jobs.reconnect_read(i64::MAX).is_none());
    jobs.clear_known(Ok("synthetic forgotten".into()));
    assert!(!jobs.window_reconciled);
    assert_eq!(jobs.window_attempt, None);
    assert_eq!(jobs.reconnect_at, None);
    assert_eq!(jobs.reconnect_delay_ms, 0);

    let mut unsupported = StationJobs {
        known: Some(window_target()),
        ..StationJobs::default()
    };
    for _ in 0..8 {
        unsupported.apply_quiet(window_answer(None));
    }
    assert_eq!(unsupported.reconnect_delay_ms, 0);
    assert!(unsupported.reconnect_at.is_none());
}

/// A stale successful write must not create an endless push/read cycle, while a real
/// acknowledgement updates the shown tape and unrelated work permits a new bounded cycle.
#[test]
fn shared_window_success_verifies_and_bounds_stale_report_retries() {
    use super::Kind;
    let local = TapeWindow {
        margin_s: 600,
        long_position_min: 5,
    };
    let old = TapeWindow {
        margin_s: 180,
        long_position_min: 5,
    };
    for acknowledged in [true, false] {
        let mut jobs = StationJobs {
            known: Some(window_target()),
            window_reconciled: true,
            ..StationJobs::default()
        };
        jobs.apply_quiet(window_answer(Some(old)));
        jobs.outcome = Some(Ok("synthetic user outcome".into()));
        let mut sequence = Vec::new();
        for _ in 0..4 {
            let Some(tape) = jobs.window_step(local).push else {
                break;
            };
            sequence.push("Window");
            jobs.begin_job(Kind::Window, &window_job(tape));
            jobs.apply_window(window_ok());
            assert!(jobs.pending_refresh);
            let (read, kind) = jobs.bot_read().unwrap();
            sequence.push("Quiet");
            jobs.begin_job(kind, &read);
            jobs.apply_quiet(window_answer(Some(if acknowledged { local } else { old })));
        }
        assert_eq!(
            jobs.bot.as_ref().unwrap().tape,
            Some(if acknowledged { local } else { old })
        );
        assert_eq!(jobs.outcome, Some(Ok("synthetic user outcome".into())));
        assert!(!jobs.pending_refresh);
        assert_eq!(jobs.window_step(local).push, None);
        assert_eq!(sequence, ["Window", "Quiet"]);
        if !acknowledged {
            jobs.begin_job(
                Kind::Zone,
                &job::Job::Zone {
                    target: window_target(),
                    zone: "UTC".into(),
                },
            );
            jobs.running = false;
            assert_eq!(jobs.window_step(local).push, None);
            jobs.begin_job(
                Kind::User,
                &job::Job::BotState {
                    target: window_target(),
                },
            );
            jobs.running = false;
            assert_eq!(jobs.window_step(local).push, Some(local));
            let mut retried = Vec::new();
            for _ in 0..4 {
                let Some(tape) = jobs.window_step(local).push else {
                    break;
                };
                retried.push("Window");
                jobs.begin_job(Kind::Window, &window_job(tape));
                jobs.apply_window(window_ok());
                let (read, kind) = jobs.bot_read().unwrap();
                retried.push("Quiet");
                jobs.begin_job(kind, &read);
                jobs.apply_quiet(window_answer(Some(old)));
            }
            assert_eq!(retried, ["Window", "Quiet"]);
            let lowered = TapeWindow {
                margin_s: 120,
                long_position_min: 5,
            };
            let step = jobs.window_step(lowered);
            assert_eq!(step.adopt, None);
            assert_eq!(step.push, Some(lowered));
        }
    }
}

/// Starting the original queued payload would overwrite a newer picker value when a background
/// job ends; execution-time rebuilding must preserve the queued catchup and keep edits.
#[test]
fn queued_tape_rebuild_uses_current_shared_window_without_losing_policy() {
    use super::Kind;
    let _restore = RestoreWindow::take();
    let initial = TapeWindow {
        margin_s: 180,
        long_position_min: 5,
    };
    let current = TapeWindow {
        margin_s: 600,
        long_position_min: 10,
    };
    let keep = moon_core::station_api::TapeKeep {
        max_age_days: 90,
        record_emulator: false,
        tuner_only: Some(true),
        min_tail_s: Some(120),
    };
    let catchup = moon_core::station_api::CatchupSwitches {
        auto: true,
        archives: false,
    };
    let mut jobs = StationJobs::default();
    jobs.begin_job(Kind::Window, &window_job(initial));
    jobs.waiting = Some(job::Job::Tape {
        target: window_target(),
        tape: initial,
        catchup: Some(catchup),
        keep: Some(keep),
    });
    trade_replay::set_margin_s(current.margin_s);
    trade_replay::set_long_position_min(current.long_position_min);
    jobs.apply_window(window_failed());
    let queued = jobs.waiting.take().unwrap();
    let started = queued.with_current_tape_window();
    jobs.begin_job(Kind::User, &started);
    let job::Job::Tape {
        tape,
        catchup: sent_catchup,
        keep: sent_keep,
        ..
    } = started
    else {
        panic!("queued tape job lost")
    };
    assert_eq!(tape, current);
    assert_eq!(sent_catchup, Some(catchup));
    assert_eq!(sent_keep, Some(keep));
}

/// A tail push sends the shared window, preserves keep choices and retains the retry latch.
#[test]
fn tape_min_tail_job_changes_only_the_supported_floor() {
    use moon_core::station_api::{TapeCatchup, TapeWindow};
    let window = TapeWindow {
        margin_s: 180,
        long_position_min: 5,
    };
    let min_tail_job = |bot: Option<&moon_remote::station::bot::BotState>, target, secs| {
        StationJobs {
            bot: bot.cloned(),
            known: Some(target),
            min_tail_pending: Some(secs),
            ..StationJobs::default()
        }
        .take_min_tail_job(window)
    };
    let target = Target {
        host: "synthetic.invalid".into(),
        port: 22,
    };
    let tape = TapeWindow {
        margin_s: 600,
        long_position_min: 10,
    };
    let mut bot = moon_remote::station::bot::BotState {
        has_token: false,
        stopped: false,
        no_api: false,
        linux: None,
        install_gap: Default::default(),
        bot: None,
        pairing_until: None,
        access: None,
        tape: Some(tape),
        station: Some(Box::new(moon_core::station_api::Status {
            station_version: "synthetic".into(),
            cores_ready: 0,
            cores_total: 0,
            bot: None,
            tape: Some(tape),
            tape_catchup: Some(Box::new(TapeCatchup {
                max_age_days: Some(90),
                record_emulator: Some(false),
                tuner_only: Some(true),
                min_tail_s: Some(60),
                ..TapeCatchup::default()
            })),
            host: None,
            last_update: None,
            auto_update: None,
            terminal: None,
            cores: None,
            core_uid_high_water: None,
            prices_pull: false,
            strategies_sync: false,
            linux: None,
        })),
    };
    let Some(job::Job::Tape {
        target: sent,
        tape: window,
        catchup,
        keep: Some(keep),
    }) = min_tail_job(Some(&bot), target.clone(), 120)
    else {
        panic!("capable station must receive the new floor");
    };
    assert_eq!(sent.addr(), target.addr());
    assert_eq!(
        window,
        TapeWindow {
            margin_s: 180,
            long_position_min: 5
        }
    );
    assert_eq!(catchup, None);
    assert_eq!(
        (
            keep.max_age_days,
            keep.record_emulator,
            keep.tuner_only,
            keep.min_tail_s
        ),
        (90, false, Some(true), Some(120))
    );
    assert!(min_tail_job(Some(&bot), target.clone(), 60).is_none());
    let mut no_tape = bot.clone();
    no_tape.tape = None;
    assert!(min_tail_job(Some(&no_tape), target.clone(), 120).is_none());
    let mut queued = StationJobs {
        running: true,
        known: Some(target.clone()),
        bot: Some(bot.clone()),
        min_tail_pending: Some(120),
        ..StationJobs::default()
    };
    assert!(queued.take_min_tail_job(window).is_none());
    queued.min_tail_pending = Some(180);
    assert!(queued.take_min_tail_job(window).is_none());
    queued.running = false;
    let Some(job::Job::Tape {
        keep: Some(latest), ..
    }) = queued.take_min_tail_job(window)
    else {
        panic!("idle station must take the latest queued floor");
    };
    assert_eq!(latest.min_tail_s, Some(180));
    assert_eq!(queued.min_tail_pending, Some(180));
    queued.apply_quiet(job::Done::Failed {
        kind: "test failure",
        reason: "synthetic timeout".into(),
        station_may_poll: false,
    });
    assert!(queued.outcome.is_none());
    queued.min_tail_pushed = Some(180);
    let check = job::Job::BotState {
        target: window_target(),
    };
    for kind in [super::Kind::Tail, super::Kind::Zone, super::Kind::Groups] {
        queued.begin_job(kind, &check);
        queued.apply_quiet(window_failed());
        assert!(queued.take_min_tail_job(window).is_none());
    }
    queued.min_tail_pending = Some(60);
    assert!(queued.take_min_tail_job(window).is_none());
    queued.min_tail_pending = Some(180);
    assert!(queued.take_min_tail_job(window).is_some());
    queued.min_tail_pushed = Some(180);
    queued.begin_job(super::Kind::Quiet, &check);
    queued.apply_quiet(window_failed());
    assert!(matches!(queued.take_min_tail_job(window),
        Some(job::Job::Tape { keep: Some(keep), .. }) if keep.min_tail_s == Some(180)));
    queued
        .bot
        .as_mut()
        .unwrap()
        .station
        .as_mut()
        .unwrap()
        .tape_catchup
        .as_mut()
        .unwrap()
        .min_tail_s = Some(180);
    assert!(queued.take_min_tail_job(window).is_none());
    assert_eq!(queued.min_tail_pending, None);
    bot.station
        .as_mut()
        .unwrap()
        .tape_catchup
        .as_mut()
        .unwrap()
        .min_tail_s = None;
    assert!(min_tail_job(Some(&bot), target.clone(), 120).is_none());
    assert!(min_tail_job(None, target, 120).is_none());
}

/// Retrying a failed save must map raw station UID 1 to terminal XBETA UID 2 exactly once,
/// while both the saved config and an open draft receive XALPHA UID 1 from station UID 11.
#[test]
fn issue_891_return_save_retry_keeps_raw_grants_and_updates_saved_and_draft_configs() {
    use super::{cores_sync, returned_to_terminal};
    use moon_core::config::ServerConfig;
    use moon_core::station_api::ListedCore;

    let key = "sX85BQAAAAD4HMdln7gLXlN0DqD1Qs810ml1VLTx0vkRfwzU9VrjS+XMkD1SzrhZWGd2JDVy92AArwH8gJLfmM/47yuKci+sFrrtNibJShbRnc1HGycnqLRazhICIMdoPAhGryNcv1KZClUCEhH6mRG/Np81EodJlA=="; // gitleaks:allow
    let servers = [(1, "XALPHA"), (2, "XBETA")]
        .into_iter()
        .map(|(uid, name)| {
            let mut server: ServerConfig = serde_json::from_str("{\"id\":1}").unwrap();
            server.uid = uid;
            server.name = name.into();
            server.key = Secret::new(key);
            server.endpoint_override = format!("{name}.example.invalid:4510");
            server.endpoint_to_station = true;
            server
        })
        .collect();
    let mut saved = AppConfig::headless(servers);
    let listing: Vec<_> = cores_sync::trace_cores(&saved)
        .iter()
        .zip([11, 1])
        .map(|(core, uid)| ListedCore {
            uid,
            name: core.name.clone(),
            address: core.address.clone(),
            key_fp: Some(core.key_fp.clone()),
            endpoint_override: Some(core.endpoint_override.clone()),
        })
        .collect();
    let mut access = TelegramConfig::default();
    access.pair_chat(101);
    access.pair_chat(202);
    access.chat_profile_mut(202).core_uids = vec![11, 1, 99];
    let raw = ReturnedBot {
        notifications: Some(std::sync::Arc::default()),
        token: Secret::new("synthetic-returned"),
        access: Access::of(&access),
    };
    let mut draft = Some(saved.clone());
    let (translated, unmapped) = returned_to_terminal(&saved, &raw, &listing);
    assert_eq!(unmapped, 1);
    assert_eq!(translated.access.chat_access[0].core_uids, [1, 2]);
    assert!(
        save_returned_bot(&mut saved, &mut draft, &translated, |_| Err(
            anyhow::anyhow!("synthetic failure")
        ))
        .is_err()
    );
    assert!(saved.telegram.token.is_empty());
    assert!(draft.as_ref().unwrap().telegram.token.is_empty());
    assert_eq!(raw.access.chat_access[0].core_uids, [11, 1, 99]);
    let (translated, unmapped) = returned_to_terminal(&saved, &raw, &listing);
    assert_eq!(unmapped, 1);
    assert!(save_returned_bot(&mut saved, &mut draft, &translated, |_| Ok(())).unwrap());
    for config in [&saved, draft.as_ref().unwrap()] {
        assert_eq!(config.telegram.chat_access[0].core_uids, [1, 2]);
        assert_eq!(config.telegram.owner_chat_id, Some(101));
    }
}

/// Ignoring station presence would start a second bot even without a pending hand-over journal.
/// Removal permits local polling again, but cannot bypass unresolved or unreadable ownership.
#[test]
fn telegram_station_presence_blocks_local_polling_until_removed() {
    let mut jobs = StationJobs {
        known: Some(window_target()),
        ..StationJobs::default()
    };
    assert!(!jobs.holds_bot());
    assert!(!jobs.allows_terminal_bot());
    jobs.clear_known(Ok("synthetic removal".into()));
    assert!(jobs.allows_terminal_bot());
    jobs.pending = Some(super::recovery::Pending::new(&Target {
        host: "synthetic".into(),
        port: 22,
    }));
    assert!(!jobs.allows_terminal_bot());
    jobs.pending = None;
    jobs.journal_unreadable = true;
    assert!(!jobs.allows_terminal_bot());
}

/// #1664: a first install that stopped part way leaves the login saved and no station on the
/// server. Counted as the bot's host, it held the terminal's own bot down and sent the Telegram
/// pages to a station that does not run. A server that does hold a bot token keeps the bot, even
/// with its binary gone; an unread server keeps the old answer; a pending hand-over still wins.
#[test]
fn an_unfinished_install_without_a_bot_leaves_the_bot_to_the_terminal() {
    use moon_remote::station::InstallGap;
    use moon_remote::station::bot::BotState;
    let mut jobs = StationJobs {
        known: Some(window_target()),
        ..StationJobs::default()
    };
    assert!(!jobs.install_unfinished());
    assert!(jobs.station_hosts_bot());
    jobs.bot = Some(BotState {
        stopped: true,
        install_gap: InstallGap {
            binary: true,
            config: true,
        },
        ..BotState::default()
    });
    assert!(jobs.install_unfinished());
    assert!(!jobs.station_hosts_bot());
    assert!(jobs.allows_terminal_bot());
    jobs.bot.as_mut().unwrap().has_token = true;
    assert!(jobs.install_unfinished());
    assert!(jobs.station_hosts_bot());
    assert!(!jobs.allows_terminal_bot());
    jobs.bot.as_mut().unwrap().has_token = false;
    jobs.pending = Some(super::recovery::Pending::new(&Target {
        host: "synthetic".into(),
        port: 22,
    }));
    assert!(!jobs.allows_terminal_bot());
    jobs.pending = None;
    jobs.bot.as_mut().unwrap().install_gap = InstallGap::default();
    assert!(jobs.station_hosts_bot());
    assert!(!jobs.allows_terminal_bot());
}

/// While the saved server's install is unfinished the tuner does not use it (`known_cached` is
/// false), so the tape tick's status read stops too; without a read of its own an install finished
/// from outside — another terminal, or by hand — would stay unnoticed until a Settings page or a
/// restart, the terminal's bot polling and the tuner off the station meanwhile. The tick still
/// schedules a quiet read of the saved server then, on its own interval, and only then.
#[test]
fn an_unfinished_install_is_still_read_again_on_the_tick() {
    use moon_remote::station::InstallGap;
    use moon_remote::station::bot::BotState;
    let target = Target {
        host: "synthetic".into(),
        port: 22,
    };
    let now = 10_000_000;
    let mut jobs = StationJobs {
        known: Some(window_target()),
        bot: Some(BotState {
            stopped: true,
            install_gap: InstallGap {
                binary: true,
                config: true,
            },
            ..BotState::default()
        }),
        bot_read_ms: Some(now - super::UNFINISHED_STATUS_EVERY_MS),
        ..StationJobs::default()
    };
    let (read, kind) = jobs
        .unfinished_read(now)
        .expect("an unfinished install is read again");
    assert!(matches!(read, job::Job::BotState { .. }));
    assert!(kind == super::Kind::Quiet);
    // Asked now: not again within the interval, answered or not.
    assert!(jobs.unfinished_read(now + 1).is_none());
    assert!(
        jobs.unfinished_read(now + super::UNFINISHED_STATUS_EVERY_MS)
            .is_some()
    );
    // A finished install, a running job, or no saved server: no read from here.
    jobs.unfinished_asked_ms = None;
    jobs.running = true;
    assert!(jobs.unfinished_read(now).is_none());
    jobs.running = false;
    jobs.known = None;
    assert!(jobs.unfinished_read(now).is_none());
    jobs.known = Some(target);
    jobs.unfinished_asked_ms = None;
    jobs.bot.as_mut().unwrap().install_gap = InstallGap::default();
    assert!(jobs.unfinished_read(now).is_none());
}

/// A missing target still counts as one attempt for this interval.
#[test]
fn an_unfinished_read_without_a_target_waits_its_interval() {
    use moon_remote::station::InstallGap;
    use moon_remote::station::bot::BotState;
    let now = 10_000_000;
    let mut jobs = StationJobs {
        bot: Some(BotState {
            install_gap: InstallGap {
                binary: true,
                config: true,
            },
            ..BotState::default()
        }),
        ..StationJobs::default()
    };
    assert!(jobs.unfinished_read_due(now));
    assert!(jobs.unfinished_read(now).is_none());
    assert!(!jobs.unfinished_read_due(now + 1));
}

/// The tick owns the read: removing its call leaves an unfinished install unread until a Settings
/// page or a restart. The call must precede the check for a usable station.
#[test]
fn the_tape_tick_reads_an_unfinished_install() {
    let source = include_str!("../station.rs");
    let tick = source
        .split("    pub(crate) fn station_tape_tick(")
        .nth(1)
        .unwrap()
        .split("\n    }\n")
        .next()
        .unwrap();
    let read = tick
        .find("self.station.unfinished_read(now_ms)")
        .expect("the tick reads");
    assert!(read < tick.find("if !known_cached()").unwrap());
}

/// Clearing only the token leaves stale ownership/grants; clearing all settings loses Mini App choice.
#[test]
fn telegram_handover_erases_bot_identity_and_preserves_mini_app_choice() {
    let mut config = TelegramConfig {
        token: Secret::new("synthetic-obsolete"),
        authorized_chat_ids: vec![42, 73],
        owner_chat_id: Some(42),
        chat_access: vec![TelegramChatAccess {
            chat_id: 73,
            name: "Synthetic viewer".into(),
            core_uids: vec![9],
        }],
        mini_app_enabled: true,
        ..TelegramConfig::default()
    };
    super::forget_bot(&mut config);
    assert!(config.token.is_empty());
    assert!(config.authorized_chat_ids.is_empty());
    assert!(config.owner_chat_id.is_none());
    assert!(config.chat_access.is_empty());
    assert!(config.mini_app_enabled);
}

/// Overwriting either a saved or unsaved local token discards the user's second bot.
#[test]
fn local_saved_or_draft_bots_block_restoration() {
    let empty = TelegramConfig::default();
    let own = TelegramConfig {
        token: Secret::new("second-synthetic-bot"),
        ..TelegramConfig::default()
    };
    assert!(can_restore_bot(&empty, None));
    assert!(can_restore_bot(&empty, Some(&empty)));
    assert!(!can_restore_bot(&own, None));
    assert!(!can_restore_bot(&own, Some(&empty)));
    assert!(!can_restore_bot(&empty, Some(&own)));
}

/// Omitting Access loses viewer grants; replacing switches loses the terminal preference.
#[test]
fn restored_configs_keep_mini_app_and_all_access() {
    let returned = ReturnedBot {
        notifications: None,
        token: Secret::new("station-synthetic-bot"),
        access: Access {
            authorized_chat_ids: vec![42, 73],
            owner_chat_id: Some(42),
            chat_access: vec![TelegramChatAccess {
                chat_id: 73,
                name: "Observer".into(),
                core_uids: vec![9, 12],
            }],
            ..Access::default()
        },
    };
    let mut saved = TelegramConfig::default();
    let mut draft = TelegramConfig {
        mini_app_enabled: true,
        ..TelegramConfig::default()
    };
    restore_bot(&mut saved, &returned);
    restore_bot(&mut draft, &returned);
    for config in [&saved, &draft] {
        assert_eq!(config.token.expose(), "station-synthetic-bot");
        assert_eq!(config.authorized_chat_ids, [42, 73]);
        assert_eq!(config.owner_chat_id, Some(42));
        assert_eq!(config.chat_access[0].chat_id, 73);
        assert_eq!(config.chat_access[0].name, "Observer");
        assert_eq!(config.chat_access[0].core_uids, [9, 12]);
    }
    assert!(!saved.mini_app_enabled);
    assert!(draft.mini_app_enabled);
}

/// Publishing before disk commit would start an unsaved bot and corrupt an open Settings draft.
#[test]
fn failed_save_leaves_saved_and_draft_bot_fields_unchanged() {
    let mut saved = AppConfig::headless(Vec::new());
    let mut draft = Some(saved.clone());
    draft.as_mut().unwrap().telegram.mini_app_enabled = true;
    let returned = ReturnedBot {
        notifications: None,
        token: Secret::new("synthetic-restored"),
        access: Access::default(),
    };
    let result = save_returned_bot(&mut saved, &mut draft, &returned, |candidate| {
        assert_eq!(candidate.telegram.token.expose(), "synthetic-restored");
        Err(anyhow::anyhow!("synthetic disk failure"))
    });
    assert!(result.is_err());
    assert!(saved.telegram.token.is_empty());
    assert!(draft.as_ref().unwrap().telegram.token.is_empty());
    assert!(draft.as_ref().unwrap().telegram.mini_app_enabled);
}

/// Skipping the draft update after saving lets a later Settings Save erase the restored bot.
#[test]
fn committed_return_updates_both_configs_after_save() {
    let mut saved = AppConfig::headless(Vec::new());
    let mut draft = Some(saved.clone());
    draft.as_mut().unwrap().telegram.mini_app_enabled = true;
    let returned = ReturnedBot {
        notifications: None,
        token: Secret::new("synthetic-restored"),
        access: Access {
            authorized_chat_ids: vec![42],
            owner_chat_id: Some(42),
            chat_access: Vec::new(),
            ..Access::default()
        },
    };
    let committed = std::cell::Cell::new(false);
    assert!(
        save_returned_bot(&mut saved, &mut draft, &returned, |candidate| {
            assert_eq!(candidate.telegram.authorized_chat_ids, [42]);
            committed.set(true);
            Ok(())
        })
        .unwrap()
    );
    assert!(committed.get());
    for config in [&saved, draft.as_ref().unwrap()] {
        assert_eq!(config.telegram.token.expose(), "synthetic-restored");
        assert_eq!(config.telegram.owner_chat_id, Some(42));
    }
    assert!(!saved.telegram.mini_app_enabled);
    assert!(draft.as_ref().unwrap().telegram.mini_app_enabled);
}

/// Rechecking only the job-start snapshot overwrites a local bot saved while SSH was running.
#[test]
fn local_bot_created_during_ssh_is_never_saved_over() {
    let mut saved = AppConfig::headless(Vec::new());
    let mut draft = Some(saved.clone());
    draft.as_mut().unwrap().telegram.token = Secret::new("new-local-bot");
    let returned = ReturnedBot {
        notifications: None,
        token: Secret::new("synthetic-station"),
        access: Access::default(),
    };
    assert!(
        !save_returned_bot(&mut saved, &mut draft, &returned, |_| panic!(
            "must not save over a local bot"
        ))
        .unwrap()
    );
    assert!(saved.telegram.token.is_empty());
    assert_eq!(
        draft.as_ref().unwrap().telegram.token.expose(),
        "new-local-bot"
    );
}

/// Reintroducing the local-only station_begin shortcut after a failed save can start a second
/// poller: server-token actions remain available between attempts. This binary-only owner cannot
/// be constructed without the production host, so check its dispatch boundary as source text.
#[test]
fn bot_off_retries_never_publish_locally_before_dispatching_server_work() {
    let source = include_str!("../station.rs");
    let begin = source.split("    fn station_begin(").nth(1).unwrap();
    let begin = begin.split("    fn station_next(").next().unwrap();
    assert!(!begin.contains("self.station_apply_returned()"));
    assert!(!begin.contains("self.telegram.resume("));
}

/// Retaining queued work, listings or confirmation state applies the old station to a new one.
#[test]
fn losing_a_known_station_cancels_queued_work_and_fingerprint_consent() {
    let mut jobs = StationJobs {
        cores_seen: Some(Some(Vec::new())),
        cores_result: Some("old result".into()),
        cores_job: true,
        pending_refresh: true,
        needs_old_admin: true,
        waiting: Some(job::Job::Status {
            target: Target {
                host: "old".into(),
                port: 22,
            },
        }),
        address_change: Some(AddressChange {
            source: Host {
                addr: "old:22".into(),
                fingerprint: "SHA256:old".into(),
                admin: Some("moon".into()),
                key_login: None,
            },
            target: Target {
                host: "new".into(),
                port: 22,
            },
            fingerprint: "SHA256:new".into(),
        }),
        finished: 7,
        ..StationJobs::default()
    };
    jobs.clear_known(Ok("removed".into()));
    assert!(!jobs.pending_refresh);
    assert!(jobs.cores_seen.is_none() && jobs.cores_result.is_none());
    assert!(!jobs.cores_job);
    assert!(jobs.waiting.is_none() && jobs.address_change.is_none());
    assert!(!jobs.needs_old_admin);
    assert_eq!(
        jobs.finished, 7,
        "the UI still needs the job-end counter to observe the lost station"
    );
}

/// Regression tripwire: omitting preflight recreates secrets after a completed removal whose local forget failed.
#[test]
fn explicit_core_writes_and_removals_require_a_configured_station() {
    let jobs = include_str!("job.rs").split("fn run(").nth(1).unwrap();
    for (arm, next, operation) in [
        (
            "Job::Cores {",
            "Job::CoresRemove",
            "station::push_cores_with_add_flags(",
        ),
        (
            "        Job::CoresRemove {",
            "Job::Tape",
            "station::remove_cores(",
        ),
    ] {
        let sync = jobs.split(arm).nth(1).unwrap().split(next).next().unwrap();
        let refusal = sync.find("RemovalError::NotConfigured").unwrap();
        assert!(sync[..refusal].contains("script::value(&status, \"config\") != Some(\"yes\")"));
        assert!(refusal < sync.find(operation).unwrap());
    }
}

/// A restarting service reports no Status; discarding the listing would erase comparison state.
#[test]
fn bot_reads_without_station_status_preserve_the_last_core_listing() {
    let mut jobs = StationJobs::default();
    let mut bot = moon_remote::station::bot::BotState {
        has_token: false,
        stopped: false,
        no_api: false,
        linux: None,
        install_gap: Default::default(),
        bot: None,
        pairing_until: None,
        access: None,
        tape: None,
        station: None,
    };
    jobs.observe_bot(bot.clone());
    assert!(jobs.cores_seen.is_none());
    bot.station = Some(Box::new(moon_core::station_api::Status {
        station_version: "synthetic".into(),
        core_uid_high_water: Some(7),
        prices_pull: false,
        strategies_sync: false,
        linux: None,
        cores_total: 0,
        cores_ready: 0,
        cores: Some(Vec::new()),
        bot: None,
        tape: None,
        host: None,
        tape_catchup: None,
        last_update: None,
        auto_update: None,
        terminal: None,
    }));
    jobs.observe_bot(bot.clone());
    assert_eq!(jobs.cores_seen, Some(Some(Vec::new())));
    assert_eq!(jobs.core_uid_high_water, Some(7));
    bot.station = None;
    jobs.observe_bot(bot.clone());
    assert_eq!(jobs.cores_seen, Some(Some(Vec::new())));
    assert_eq!(jobs.core_uid_high_water, Some(7));
    bot.station = Some(Box::new(moon_core::station_api::Status {
        station_version: "old".into(),
        core_uid_high_water: None,
        prices_pull: false,
        strategies_sync: false,
        linux: None,
        cores_total: 0,
        cores_ready: 0,
        cores: None,
        bot: None,
        tape: None,
        host: None,
        tape_catchup: None,
        last_update: None,
        auto_update: None,
        terminal: None,
    }));
    jobs.observe_bot(bot);
    assert_eq!(jobs.cores_seen, Some(None));
    assert_eq!(jobs.core_uid_high_water, None);
}

/// Dropping either ownership marker permits Forget/Remove to discard the only recovery route.
#[test]
fn pending_or_unreadable_handover_blocks_access_changes() {
    let clear = StationJobs::default();
    assert!(clear.access_refusal().is_none());
    let pending = StationJobs {
        pending: Some(super::recovery::Pending::new(&Target {
            host: "original".into(),
            port: 22,
        })),
        ..StationJobs::default()
    };
    assert!(pending.access_refusal().is_some());
    let unreadable = StationJobs {
        journal_unreadable: true,
        ..StationJobs::default()
    };
    assert!(unreadable.access_refusal().is_some());
}

/// Ignoring the retained snapshot redirects a failed bot-return retry to a different server.
#[test]
fn returned_bot_blocks_access_changes_until_recovered() {
    let mut jobs = StationJobs {
        returned: Some(ReturnedBot {
            notifications: None,
            token: Secret::new("synthetic-retained"),
            access: Access::default(),
        }),
        ..StationJobs::default()
    };
    assert!(jobs.access_refusal().is_some());
    jobs.returned = None;
    assert!(jobs.access_refusal().is_none());
}

/// Removing the execution-time guard lets a queued removal bypass a newly retained snapshot;
/// omitting the Forget guard discards access even when its inline confirmation became stale.
#[test]
fn queued_access_changes_and_forgetting_recheck_recovery_state() {
    let jobs = include_str!("../station.rs");
    let begin = jobs
        .split("    fn station_begin(")
        .nth(1)
        .unwrap()
        .split("    fn station_next(")
        .next()
        .unwrap();
    assert!(begin.find("job.changes_access()").unwrap() < begin.find("job::start(job,").unwrap());
    assert!(begin.contains("self.station.access_refusal()"));
    let view = include_str!("../../settings/telegram/server_bot.rs");
    let forget = view
        .split("    pub(super) fn server_bot_forget(")
        .nth(1)
        .unwrap()
        .split("    ///")
        .next()
        .unwrap();
    assert!(
        forget.find("station.access_refusal()").unwrap() < forget.find("hosts.forget(").unwrap()
    );
    let host = Host {
        addr: "old:22".into(),
        fingerprint: "SHA256:old".into(),
        admin: Some("moon".into()),
        key_login: None,
    };
    assert!(
        job::Job::Remove {
            source: host.clone()
        }
        .changes_access()
    );
    assert!(
        job::Job::AddressProbe {
            source: host,
            target: Target {
                host: "new".into(),
                port: 22
            }
        }
        .changes_access()
    );
    assert!(
        !job::Job::BotOff {
            target: Target {
                host: "old".into(),
                port: 22
            },
            restore: true,
            recovered: None
        }
        .changes_access()
    );
}

/// The zone is pushed while a station that knows the bot's settings reports another zone; never
/// to one that predates them or has not been read.
#[test]
fn the_zone_is_pushed_to_a_station_that_takes_it() {
    let current = Access {
        bot: Some(Default::default()),
        zone: Some("UTC".into()),
        ..Access::default()
    };
    assert!(super::zone_push_due(Some(&current), "Europe/Moscow"));
    assert!(!super::zone_push_due(Some(&current), "UTC"));
    let old = Access {
        bot: None,
        ..current.clone()
    };
    assert!(!super::zone_push_due(Some(&old), "Europe/Moscow"));
    assert!(!super::zone_push_due(None, "Europe/Moscow"));
    let mut jobs = StationJobs {
        bot: Some(moon_remote::station::bot::BotState {
            access: Some(current),
            ..Default::default()
        }),
        ..Default::default()
    };
    jobs.zone_pushed = Some("Europe/Moscow".into());
    let check = job::Job::BotState {
        target: window_target(),
    };
    jobs.begin_job(super::Kind::Tail, &check);
    jobs.apply_quiet(window_failed());
    assert!(!jobs.zone_due("Europe/Moscow"));
    assert!(!jobs.zone_due("UTC"));
    assert!(jobs.zone_due("Europe/Moscow"));
    for kind in [super::Kind::Quiet, super::Kind::Recovery] {
        jobs.zone_pushed = Some("Europe/Moscow".into());
        jobs.pending_refresh = true;
        jobs.begin_job(kind, &check);
        jobs.apply_quiet(window_failed());
        assert!(!jobs.zone_due("Europe/Moscow"));
        jobs.begin_job(kind, &check);
        jobs.apply_quiet(window_failed());
        assert!(jobs.zone_due("Europe/Moscow"));
    }
}

/// A synthetic station's answer to a bot read: a running bot with two paired chats, their
/// notification rows, the bot's menu and layout settings, one listed core and a tape window.
fn synthetic_station_answer() -> job::Done {
    let access = Access {
        authorized_chat_ids: vec![42, 73],
        owner_chat_id: Some(42),
        bot: Some(Default::default()),
        notify: Some(
            [(42, Default::default()), (73, Default::default())]
                .into_iter()
                .collect(),
        ),
        ..Access::default()
    };
    let bot = moon_remote::station::bot::BotState {
        has_token: true,
        stopped: false,
        no_api: false,
        linux: None,
        install_gap: Default::default(),
        bot: None,
        pairing_until: None,
        access: Some(access),
        tape: Some(moon_core::station_api::TapeWindow {
            margin_s: 30,
            long_position_min: 60,
        }),
        station: Some(Box::new(moon_core::station_api::Status {
            station_version: "synthetic".into(),
            core_uid_high_water: Some(1),
            prices_pull: false,
            strategies_sync: false,
            linux: None,
            cores_total: 1,
            cores_ready: 1,
            cores: Some(vec![moon_core::station_api::ListedCore {
                uid: 1,
                name: "Synthetic core".into(),
                address: None,
                key_fp: None,
                endpoint_override: None,
            }]),
            bot: None,
            tape: None,
            host: None,
            tape_catchup: None,
            last_update: None,
            auto_update: None,
            terminal: None,
        })),
    };
    job::Done::Ok {
        transferred: false,
        bot: Some(bot),
    }
}

/// Dropping the startup read (or gating it on an opened page) brings back Settings opening on
/// «state not received yet» / «0 chats» / «reading station cores»; repeating it per tick polls
/// the station; firing it without a station sends SSH work nowhere.
#[test]
fn startup_prefetch_fills_station_pages_once_and_never_without_a_station() {
    let station = Target {
        host: "synthetic".into(),
        port: 22,
    };
    let mut sent = Vec::new();
    let mut jobs = StationJobs {
        known: Some(station.clone()),
        ..StationJobs::default()
    };
    for _ in 0..3 {
        if let Some((read, kind)) = jobs.prefetch_read() {
            sent.push((read, kind));
        }
    }
    assert_eq!(sent.len(), 1, "the startup read is attempted exactly once");
    let (read, kind) = sent.pop().unwrap();
    assert!(kind == super::Kind::Quiet);
    assert!(matches!(read, job::Job::BotState { target } if target.addr() == station.addr()));

    // The fake station answers; nothing in Settings was opened.
    jobs.apply_quiet(synthetic_station_answer());
    let bot = jobs.bot.as_ref().expect("bot status populated");
    assert!(bot.has_token);
    let access = bot.access.as_ref().expect("chats populated");
    assert_eq!(access.authorized_chat_ids, vec![42, 73]);
    assert_eq!(access.notify.as_ref().map(|n| n.len()), Some(2));
    assert!(access.bot.is_some(), "menu and message layout populated");
    assert!(bot.tape.is_some(), "tape window populated");
    assert_eq!(
        jobs.cores_seen.as_ref().map(|c| c.as_ref().map(Vec::len)),
        Some(Some(1))
    );
    assert!(jobs.bot_error.is_none());

    let mut unconfigured = StationJobs::default();
    assert!(unconfigured.prefetch_read().is_none());
    unconfigured.known = Some(station);
    assert!(
        unconfigured.prefetch_read().is_none(),
        "latched after the first try"
    );
}

/// A failed startup read records its reason for the page, and never touches the user's outcome.
#[test]
fn a_failed_startup_read_stays_quiet() {
    let mut jobs = StationJobs::default();
    jobs.apply_quiet(job::Done::Failed {
        kind: "test failure",
        reason: "synthetic timeout".into(),
        station_may_poll: false,
    });
    assert_eq!(jobs.bot_error.as_deref(), Some("synthetic timeout"));
    assert!(jobs.outcome.is_none());
    assert!(jobs.lines.is_empty());
}

/// The status is read again for Entry/Exit's refused rows an hour after the newer of the last
/// read and the last attempt: a station that does not answer must not be asked on every tick.
/// A status neither read nor asked for is due at once: a failed startup read must not leave the
/// refusals with nothing to lift them.
#[test]
fn the_tape_status_is_reread_hourly_and_a_failed_attempt_waits_too() {
    const HOUR: i64 = 3_600_000;
    let read = 10_000;
    assert!(!super::tape_status_due(read + HOUR - 1, Some(read), None));
    assert!(super::tape_status_due(read + HOUR, Some(read), None));
    // An attempt half an hour ago that brought nothing: wait for its own hour.
    let asked = read + HOUR + HOUR / 2;
    assert!(!super::tape_status_due(
        asked + HOUR - 1,
        Some(read),
        Some(asked)
    ));
    assert!(super::tape_status_due(
        asked + HOUR,
        Some(read),
        Some(asked)
    ));
    // A newer read by anyone — Settings, a station job — restarts the wait.
    let fresh = asked + 1_000;
    assert!(!super::tape_status_due(
        asked + HOUR,
        Some(fresh),
        Some(asked)
    ));
    // Never read: due at once, then an hour after the attempt.
    assert!(super::tape_status_due(0, None, None));
    assert!(!super::tape_status_due(asked + HOUR - 1, None, Some(asked)));
    assert!(super::tape_status_due(asked + HOUR, None, Some(asked)));
}

/// The terminal's release goes to a station that updates itself and knows an older terminal or
/// none; a station holding this release or a newer one, or one without the switch, is left alone.
#[test]
fn terminal_version_is_due_only_where_it_raises_the_station_ceiling() {
    let v = |tag: &str| moon_core::update::ReleaseVersion::parse(tag).unwrap();
    let status = |auto: Option<bool>, terminal: Option<&str>| moon_core::station_api::Status {
        station_version: "v0.69.0".into(),
        core_uid_high_water: None,
        prices_pull: false,
        strategies_sync: false,
        linux: None,
        cores_total: 0,
        cores_ready: 0,
        cores: None,
        bot: None,
        tape: None,
        host: None,
        tape_catchup: None,
        last_update: None,
        auto_update: auto,
        terminal: Some(Box::new(moon_core::station_api::TerminalHold {
            version: terminal.map(Into::into),
            waits_for: None,
        })),
    };
    let own = v("v0.69.2");
    assert!(super::terminal_version_due(&status(Some(true), None), own));
    assert!(super::terminal_version_due(
        &status(Some(false), Some("v0.69.1")),
        own
    ));
    assert!(super::terminal_version_due(
        &status(Some(true), Some("junk")),
        own
    ));
    assert!(!super::terminal_version_due(
        &status(Some(true), Some("v0.69.2")),
        own
    ));
    assert!(
        !super::terminal_version_due(&status(Some(true), Some("v0.70.0")), own),
        "a newer terminal's version stays"
    );
    assert!(
        !super::terminal_version_due(&status(None, None), own),
        "a station older than the automatic update never updates by itself"
    );
}

/// Just updated, the terminal asks an older station to follow at once; a station on this release
/// or a newer one, an unreadable version, or a terminal that did not just update asks nothing.
#[test]
fn a_just_updated_terminal_requests_the_station_update_only_upwards() {
    let v = |tag: &str| moon_core::update::ReleaseVersion::parse(tag).unwrap();
    let status = |version: &str| moon_core::station_api::Status {
        station_version: version.into(),
        core_uid_high_water: None,
        prices_pull: false,
        strategies_sync: false,
        linux: None,
        cores_total: 0,
        cores_ready: 0,
        cores: None,
        bot: None,
        tape: None,
        host: None,
        tape_catchup: None,
        last_update: None,
        auto_update: Some(true),
        terminal: None,
    };
    let own = v("v0.70.0");
    assert!(super::station_update_due(
        true,
        &status("v0.69.2 (abc1234)"),
        own
    ));
    assert!(!super::station_update_due(
        false,
        &status("v0.69.2 (abc1234)"),
        own
    ));
    assert!(!super::station_update_due(
        true,
        &status("v0.70.0 (abc1234)"),
        own
    ));
    assert!(
        !super::station_update_due(true, &status("v0.71.0 (abc1234)"), own),
        "never a downgrade"
    );
    assert!(!super::station_update_due(
        true,
        &status("dev (abc1234)"),
        own
    ));
    let mut off = status("v0.69.2 (abc1234)");
    off.auto_update = Some(false);
    assert!(
        !super::station_update_due(true, &off, own),
        "a station switched to button-only updates is not updated behind the user's back"
    );
}

#[test]
fn a_failed_host_read_never_releases_the_bot_or_forgets_the_station() {
    let mut jobs = super::StationJobs::default();
    jobs.apply_target(Err(anyhow::anyhow!("busy")));
    assert!(!jobs.allows_terminal_bot());
    jobs.known = Some(window_target());
    jobs.apply_target(Err(anyhow::anyhow!("busy")));
    assert_eq!(jobs.known.as_ref().unwrap().addr(), window_target().addr());
    assert!(!jobs.allows_terminal_bot());
    jobs.apply_target(Ok(None));
    assert!(jobs.allows_terminal_bot());
}

#[test]
fn returning_rules_keeps_the_local_cursor_and_rejects_a_pending_message() {
    use moon_core::telegram::notify::{NotifyFile, Pending};
    use moon_remote::station::bot::ChatRules;

    let dir = std::env::temp_dir().join(format!(
        "station-return-{}-{}",
        std::process::id(),
        moon_core::util::time::now_unix_ms_i64()
    ));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("notifications.json");
    let mut local = NotifyFile {
        ack_sequence: 42,
        ..Default::default()
    };
    local.chats.insert(8, Default::default());
    let previous = local.chats.entry(7).or_default();
    previous.ledger.trades_enabled_utc = Some(80);
    previous.ledger.charts.enabled_utc = Some(90);
    previous.ledger.seen.insert(4, [(1, 100)].into());
    previous.ledger.charts.seen.insert(4, [(2, 110)].into());
    local.save(&path).unwrap();
    let mut rows = ChatRules::from([(7, Default::default())]);
    let current = rows.get_mut(&7).unwrap();
    current.ledger.trades_enabled_utc = Some(80);
    current.ledger.charts.enabled_utc = Some(90);
    let mut map = super::uid_translation::UidTranslation::new(&[], &[]);
    super::save_returned_rules(&path, &rows, &mut map).unwrap();
    let saved = NotifyFile::load(&path).unwrap();
    assert_eq!(saved.chats.len(), 1);
    assert_eq!(saved.chats[&7].ledger, local.chats[&7].ledger);
    rows.get_mut(&7).unwrap().ledger.trades_enabled_utc = Some(130);
    rows.get_mut(&7).unwrap().ledger.charts.enabled_utc = None;
    super::save_returned_rules(&path, &rows, &mut map).unwrap();
    let mut saved = NotifyFile::load(&path).unwrap();
    assert_eq!(saved.chats, rows);
    assert_eq!(saved.ack_sequence, 42);
    saved.outbox.push(Pending {
        id: 1,
        chat: 7,
        ..Default::default()
    });
    saved.save(&path).unwrap();
    assert!(super::save_returned_rules(&path, &ChatRules::new(), &mut map).is_err());
    assert_eq!(NotifyFile::load(&path).unwrap(), saved);
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
