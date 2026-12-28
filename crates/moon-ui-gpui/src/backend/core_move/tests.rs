use std::net::Ipv4Addr;

use moon_core::config::{ServerConfig, TransportVersion};
use moon_core::core_move::key_packet::ConnectionPacket;
use moon_remote::core_move::plan::old_core_endpoint;

use super::old_core_target;
use super::worker::old_core_from;

impl super::CoreMoves {
    /// A pending host-key review without contacting the destination or touching the old core.
    pub(crate) fn stage_review(
        &mut self,
        uid: u64,
        version: moon_remote::core_move::CoreVersion,
    ) -> &mut super::MoveJob {
        self.jobs.insert(
            uid,
            super::MoveJob {
                phase: super::MovePhase::Review(moon_remote::setup::HostKey {
                    target: moon_remote::ssh::Target {
                        host: "203.0.113.7".into(),
                        port: 22,
                    },
                    fingerprint: "fixture".into(),
                    changed: false,
                }),
                version,
                lines: Vec::new(),
                cleanup_warning: None,
                auto_start: None,
                orders: None,
                station: None,
                steps: Default::default(),
                old: None,
                started: None,
                answering: false,
                commands: None,
                _task: gpui::Task::ready(()),
            },
        );
        self.jobs.get_mut(&uid).expect("staged move")
    }
}

/// A move must install the chosen build before the old core gives up its exchange.
#[test]
fn move_uses_the_package_picked_for_its_destination() {
    use moon_remote::{core_move::CoreVersion, setup::FirstAccess, ssh::Target};
    let mut form = super::MoveForm {
        version: CoreVersion::default(),
        local: None,
        target: Target {
            host: "203.0.113.7".into(),
            port: 22,
        },
        pin: "pin".into(),
        first: FirstAccess::Password {
            user: "admin".into(),
            password: zeroize::Zeroizing::new("fixture".into()),
        },
        public_ip: Ipv4Addr::new(203, 0, 113, 7),
        dir: "mbcore".into(),
        proto_port: 5160,
        close_password: true,
        egress: None,
    };
    assert_eq!(
        form.install(b"settings", "packet", false, false, None)
            .package_url,
        "https://api.moonbot.pro/files/linux/MoonBot.zip"
    );
    form.version = CoreVersion::Test;
    assert_eq!(
        form.install(b"settings", "packet", false, false, None)
            .package_url,
        "https://api.moonbot.pro/files/latest-linux-test.php"
    );
}

/// A core row `uid` 7 holding `key`, with `address` typed into its Address field.
fn row(key: &str, address: &str) -> ServerConfig {
    let mut server: ServerConfig =
        serde_json::from_value(serde_json::json!({"id": 7, "uid": 7})).unwrap();
    server.key = moon_core::config::Secret::new(key);
    server.endpoint_override = address.into();
    server
}

/// A key exported as MoonBot does when its Moon Proto page names no address.
fn key_without_address() -> String {
    ConnectionPacket::generate(Ipv4Addr::UNSPECIFIED, 5020, TransportVersion::V0)
        .unwrap()
        .export()
        .unwrap()
}

/// The user's report: a core reached through its Address field, its key naming no address. The
/// move read the key alone and stopped with "the core's key names no address"; it must ask the
/// old core where the terminal reaches it.
#[test]
fn a_key_without_an_address_moves_from_the_rows_address() {
    let key = key_without_address();
    let packet = ConnectionPacket::parse(&key).unwrap();
    let before = old_core_endpoint(&packet, None).unwrap_err();
    assert!(
        before.to_string().contains("names no address"),
        "{before:#}"
    );

    let old = old_core_target(&[row(&key, "203.0.113.5:4510")], 7).unwrap();
    let from = old_core_from(&old).unwrap();
    assert_eq!(
        old_core_endpoint(&packet, Some(&from)).unwrap(),
        ("203.0.113.5".to_owned(), 4510)
    );
}

/// The Address replaces the key's address, as it does for the live feed: a core that moved off
/// the address its key was copied at is asked where it runs now.
#[test]
fn the_rows_address_wins_over_the_keys() {
    let key =
        ConnectionPacket::generate(Ipv4Addr::new(198, 51, 100, 9), 5020, TransportVersion::V0)
            .unwrap()
            .export()
            .unwrap();
    let from = old_core_from(&old_core_target(&[row(&key, "203.0.113.5")], 7).unwrap()).unwrap();
    assert_eq!(from, "203.0.113.5:5020");
    let from = old_core_from(&old_core_target(&[row(&key, "")], 7).unwrap()).unwrap();
    assert_eq!(from, "198.51.100.9:5020");
}

/// An Address that does not parse is named as such — the feed refuses it too — and not reported
/// as a missing one the user is told to fill in.
#[test]
fn a_broken_address_is_named_not_reported_missing() {
    let error = old_core_target(&[row(&key_without_address(), "203.0.113.5:99999")], 7)
        .unwrap_err()
        .to_string();
    assert!(error.contains("is not an address"), "{error}");
}

/// With no address anywhere the move refuses at once, naming the field to fill — not the
/// localhost the feed falls back to, where a server's core never answers.
#[test]
fn no_address_anywhere_names_the_field_to_fill() {
    let error = old_core_target(&[row(&key_without_address(), "")], 7)
        .unwrap_err()
        .to_string();
    assert!(error.contains("Fill in the Address"), "{error}");
}

/// Same guard as `hotkeys::tests`: moon-core names the move's log target rooted at the BINARY and
/// cannot check it from its own side. A module move or a `[[bin]]` rename would mute every move
/// line under the `warn` baseline again while every gate stayed green.
#[test]
fn the_core_move_log_target_still_matches_this_module() {
    let target = moon_core::diagnostics::CORE_MOVE_TARGET;
    assert!(
        module_path!().starts_with(target),
        "the base filter raises {target:?}, but this module logs as {:?}",
        module_path!()
    );
}

#[test]
fn a_report_feed_needs_one_uninterrupted_session_until_shutdown() {
    let initial = super::ReportStamp {
        incarnation: 4,
        epoch: 3,
        ready: true,
    };
    let stopped = super::ReportStamp {
        ready: false,
        epoch: 4,
        ..initial
    };
    assert!(initial.ended_at_stop(Some(initial), Some(stopped)));
    for lost in [
        None,
        Some(stopped),
        Some(super::ReportStamp {
            incarnation: 5,
            ..initial
        }),
        Some(super::ReportStamp {
            epoch: 4,
            ..initial
        }),
    ] {
        assert!(!initial.ended_at_stop(lost, Some(stopped)));
    }
    assert!(!initial.ended_at_stop(Some(initial), Some(initial)));
    assert!(!initial.ended_at_stop(Some(initial), None));
}

#[test]
fn emulator_sales_hold_shutdown_and_entries_need_separate_attention() {
    let _lang = crate::test_locale::force("en");
    let mut sale = crate::test_support::fixtures::order_row(0, &[]);
    sale.status = "SellSet".into();
    sale.emulator = true;
    let mut bid = crate::test_support::fixtures::order_row(1, &[]);
    bid.status = "BuySet".into();
    bid.emulator = false;
    bid.market_display = "AUSD".into();
    let mut pending = bid.clone();
    pending.pending = true;
    pending.is_short = true;
    pending.market_display = "BUSD".into();
    let note = super::text::orders(Some(&[sale, bid, pending]), Some(false));
    for expected in [
        "Sells 1",
        "entries 1",
        "pending 1",
        "AUSD Long",
        "BUSD Short",
    ] {
        assert!(note.contains(expected), "{note}");
    }
    assert!(note.contains("Cancel entry orders on exit — No"));
    assert!(!super::text::orders(None, None).contains("entries 0"));
    assert!(super::text::orders(None, Some(true)).contains("Cancel entry orders on exit — Yes"));
}

#[test]
fn a_queued_start_reply_cannot_overrule_cancellation_or_restart_the_move() {
    use crate::test_support::fixtures;
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::a_queued_start_reply_cannot_overrule_cancellation_or_restart_the_move"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend_with_cores(1, cx));
                use super::{Command, Event, FailOutcome, MovePhase};
                use std::{cell::Cell, rc::Rc, sync::mpsc};
                app.update(|cx| {
                    backend.update(cx, |b, cx| {
                        let uid = b.config.servers[0].uid;
                        let before = b.config.servers[0].endpoint_override.clone();
                        assert!(b.station.known.is_none());
                        let address = "192.0.2.45:3355";
                        // A private data directory does not isolate the OS credential store.
                        let writes = Rc::new(Cell::new(0));
                        let attempts = writes.clone();
                        b.core_moves.save = Some(Box::new(move |candidate| {
                            candidate.persistence_snapshot()?;
                            let row = &candidate.servers[0];
                            assert_eq!(row.endpoint_override, address);
                            assert!(row.endpoint_to_station);
                            attempts.set(attempts.get() + 1);
                            anyhow::ensure!(attempts.get() > 1, "disk full");
                            Ok(())
                        }));
                        let started = || Event::Started {
                            address: address.to_owned(),
                            interrupted: "both copies retained".to_owned(),
                        };
                        let (_worker, events) = mpsc::channel();
                        let (commands, replies) = mpsc::channel();
                        b.core_move_track(
                            uid,
                            Default::default(),
                            MovePhase::Running,
                            Some(commands),
                            events,
                            cx,
                        );
                        assert!(b.core_moves.in_progress());
                        drop(replies);
                        b.core_move_command(uid, Command::Cancel, cx);
                        b.core_move_event(uid, started(), cx);
                        assert!(matches!(
                            b.core_moves.get(uid).unwrap().phase,
                            MovePhase::Cancelled(_)
                        ));
                        assert!(!b.core_moves.in_progress());
                        assert_eq!(b.config.servers[0].endpoint_override, before);
                        assert!(!b.config.servers[0].endpoint_to_station);
                        b.retry_move_switch(uid, cx);
                        assert_eq!(b.config.servers[0].endpoint_override, before);
                        assert!(!b.config.servers[0].endpoint_to_station);
                        assert_eq!(writes.get(), 0);
                        assert!(b.core_moves.get(uid).unwrap().station.is_none());

                        let (_worker, events) = mpsc::channel();
                        let (commands, _replies) = mpsc::channel();
                        b.core_move_track(
                            uid,
                            Default::default(),
                            MovePhase::Running,
                            Some(commands),
                            events,
                            cx,
                        );
                        b.core_move_event(uid, started(), cx);
                        let job = b.core_moves.get(uid).unwrap();
                        let MovePhase::Failed {
                            reason,
                            outcome: FailOutcome::NotSwitched { address: target },
                        } = &job.phase
                        else {
                            panic!("expected a retryable save failure, got {:?}", job.phase);
                        };
                        assert_eq!(reason, "disk full");
                        assert_eq!(target, address);
                        assert_eq!(writes.get(), 1);
                        assert_eq!(b.config.servers[0].endpoint_override, before);
                        assert!(!b.config.servers[0].endpoint_to_station);
                        assert!(job.station.is_none());

                        b.retry_move_switch(uid, cx);
                        let job = b.core_moves.get(uid).unwrap();
                        assert!(
                            matches!(job.phase, MovePhase::Done { .. }),
                            "{:?}",
                            job.phase
                        );
                        assert_eq!(writes.get(), 2);
                        assert_eq!(b.config.servers[0].endpoint_override, address);
                        assert!(b.config.servers[0].endpoint_to_station);
                        assert_eq!(
                            job.station.as_deref(),
                            Some(rust_i18n::t!("core_move.station.none").as_ref())
                        );
                        b.station.hosts_unreadable = true;
                        b.station_follow_core(uid, cx);
                        assert_eq!(
                            b.core_moves.get(uid).unwrap().station.as_deref(),
                            Some(rust_i18n::t!("telegram.server.records_unreadable").as_ref())
                        );
                    })
                });
            });
        },
    );
}
