//! Validation failures retain kinds until the presentation boundary.

use super::{
    core_keys, first_access, picked_core_key, return_listing_proven, returned_listing_proven,
    saved_local_cores, show_journal, show_status, translation_proven,
};
use crate::backend::station::cores_sync;
use moon_core::config::{CoreKeyEntry, Secret};
use moon_core::station_api::ListedCore;
use moon_remote::error::StationError;
use moon_remote::station::bot::BotState;

/// Replacing a retained listing with an unavailable API loses XALPHA's proven grant after a
/// partial removal; a replacement bot or an authoritative empty listing must not inherit it.
#[test]
fn issue_891_stopped_return_retry_preserves_only_the_same_bots_proven_namespace() {
    use crate::backend::station::uid_translation::UidTranslation;
    use moon_core::config::TelegramConfig;
    use moon_core::station_api::Access;
    use moon_remote::station::bot::ReturnedBot;

    let token = Secret::new("synthetic-original");
    let mut config = TelegramConfig::default();
    config.pair_chat(101);
    config.pair_chat(202);
    config.chat_profile_mut(202).core_uids = vec![11];
    let returned = ReturnedBot {
        notifications: None,
        token: token.clone(),
        access: Access::of(&config),
    };
    let here = [cores_sync::LocalCore {
        uid: 1,
        name: "XALPHA".into(),
        address: Some("xalpha.example.invalid:4510".into()),
        key_address: Some("xalpha.example.invalid:4510".into()),
        endpoint_override: String::new(),
        key_fp: "UNIT_01".into(),
    }];
    let retained = [ListedCore {
        uid: 11,
        name: "XALPHA".into(),
        address: here[0].address.clone(),
        key_fp: Some("UNIT_01".into()),
        endpoint_override: Some(String::new()),
    }];
    let listing = super::return_core_listing(&returned, None, Some(&token), &retained);
    let mut pairing = returned.access.clone();
    let mut translation = UidTranslation::new(&here, &listing);
    translation.access(&mut pairing, true);
    assert_eq!(pairing.chat_access[0].core_uids, [1]);
    assert_eq!(translation.unmapped(), 0);

    let replacement = ReturnedBot {
        token: Secret::new("synthetic-replacement"),
        ..returned.clone()
    };
    assert!(super::return_core_listing(&replacement, None, Some(&token), &retained).is_empty());
    assert!(super::return_core_listing(&returned, None, None, &retained).is_empty());
    assert!(super::return_core_listing(&returned, Some(&[]), Some(&token), &retained).is_empty());
    let fresh = [ListedCore {
        uid: 1,
        name: "XBETA".into(),
        address: Some("xbeta.example.invalid:4510".into()),
        ..retained[0].clone()
    }];
    let listing = super::return_core_listing(&returned, Some(&fresh), Some(&token), &retained);
    assert_eq!(listing[0].name, "XBETA");
    let mut pairing = returned.access.clone();
    let mut translation = UidTranslation::new(&here, &listing);
    translation.access(&mut pairing, true);
    assert!(pairing.chat_access[0].core_uids.is_empty());
    assert_eq!(translation.unmapped(), 1);
}

/// Issue #1026: a station that answers but predates the core listing, or one not read at all,
/// used to take a bot hand-over and a manual groups send translated through an empty mapping, so
/// every viewer grant and group membership arrived empty. A payload with uids to translate is
/// refused instead; one with none still goes, and a read listing keeps its explicit partial send.
#[test]
fn issue_1026_translation_without_a_station_listing_refuses_what_it_would_empty() {
    use crate::backend::station::groups_sync::translated_groups;
    use moon_core::config::CoreGroup;

    let here = [cores_sync::LocalCore {
        uid: 1,
        name: "XALPHA".into(),
        address: Some("xalpha.example.invalid:4510".into()),
        key_address: Some("xalpha.example.invalid:4510".into()),
        endpoint_override: String::new(),
        key_fp: "UNIT_01".into(),
    }];
    let group = |cores: Vec<u64>| CoreGroup {
        name: "Group A".into(),
        cores,
    };
    let (_, missing) = translated_groups(&[group(vec![1])], &here, &[]);
    assert!(translation_proven(None, missing).is_err());
    assert!(translation_proven(Some(&[]), missing).is_ok());
    let (_, missing) = translated_groups(&[group(Vec::new())], &here, &[]);
    assert!(translation_proven(None, missing).is_ok());
}

/// Issue #1027: a first return whose station listing cannot be read used to remove the bot and
/// save every viewer grant emptied. It must stop before the removal; a retry keeps its retained
/// listing, a fresh empty listing is authoritative, and a removal without return needs none.
#[test]
fn issue_1027_first_return_without_a_listing_refuses_before_removal() {
    let token = Secret::new("synthetic-original");
    assert!(return_listing_proven(true, None, None).is_err());
    assert!(return_listing_proven(true, None, Some(&token)).is_ok());
    assert!(return_listing_proven(true, Some(&[]), None).is_ok());
    assert!(return_listing_proven(false, None, None).is_ok());
}

/// Issue #1038: a retry whose API does not answer used to return a replacement bot found on the
/// station with its viewer grants emptied, because only bot A's namespace was retained. The
/// replacement must be refused before removal; the same bot and a fresh listing still go.
#[test]
fn issue_1038_retry_refuses_a_replacement_bot_without_a_listing() {
    use moon_core::station_api::Access;
    use moon_remote::station::bot::ReturnedBot;

    let retained = Secret::new("synthetic-bot-A");
    let same = ReturnedBot {
        notifications: None,
        token: retained.clone(),
        access: Access::default(),
    };
    let replacement = ReturnedBot {
        notifications: None,
        token: Secret::new("synthetic-bot-B"),
        access: Access::default(),
    };
    let error = returned_listing_proven(&replacement, None, Some(&retained)).unwrap_err();
    assert_eq!(error.to_string(), "the station changed, refresh");
    assert!(returned_listing_proven(&same, None, Some(&retained)).is_ok());
    assert!(returned_listing_proven(&replacement, Some(&[]), Some(&retained)).is_ok());
    assert!(returned_listing_proven(&replacement, Some(&[]), None).is_ok());
}

/// Create saved credentials without reading the vault or contacting a server.
fn install_entry(uid: u64, name: &str, active: bool, key: &str) -> CoreKeyEntry {
    CoreKeyEntry {
        uid,
        name: name.into(),
        active,
        key: Secret::new(key),
        transport: None,
        endpoint_override: String::new(),
    }
}

/// A keyless pick must not block a keyed pick; disabled and unpicked cores must never be sent.
#[test]
fn install_selection_sends_enabled_keys_and_retains_skipped_names() {
    let (keys, skipped) = super::install_core_keys(
        vec![
            install_entry(3, "Ready", true, "synthetic-key"),
            install_entry(5, "Needs key", true, ""),
            install_entry(7, "Disabled", false, "synthetic-disabled-key"),
            install_entry(9, "Not picked", true, "synthetic-unpicked-key"),
        ],
        &[3, 5, 7],
    )
    .unwrap();
    assert_eq!(keys.iter().map(|key| key.uid).collect::<Vec<_>>(), [3]);
    assert_eq!(skipped, ["Needs key"]);

    use moon_core::telegram::notify::CoreScope;
    let mut here = [3, 5, 7, 9].map(|uid| {
        let mut core = cores_sync::local_core(uid, "Demo", &keys[0].key, "");
        core.address = Some(format!("core{uid}.invalid:1000"));
        core
    });
    for uid in [3, 5, 7, 9, 99] {
        let check =
            super::super::uid_translation::check_rules([(11, &CoreScope::Only(vec![uid]))], |id| {
                super::install_rule_target(id, &keys, &here)
            });
        assert_eq!(check.is_ok(), uid == 3);
    }
    here[2].address = here[0].address.clone();
    assert!(!super::install_rule_target(3, &keys, &here));
}

/// An all-keyless install must refuse before setup with the missing core's typed name.
#[test]
fn all_keyless_install_refuses_before_remote_work() {
    let error = super::install_core_keys(vec![install_entry(3, "Needs key", true, "")], &[3])
        .err()
        .unwrap();
    assert_eq!(
        error.downcast_ref::<StationError>(),
        Some(&StationError::CoreWithoutKey("Needs key".into()))
    );
}

/// Missing picks must remain a stale-selection error rather than silently installing a subset.
#[test]
fn missing_install_pick_keeps_its_typed_failure() {
    let error = super::install_core_keys(
        vec![install_entry(3, "Ready", true, "synthetic-key")],
        &[3, 5],
    )
    .err()
    .unwrap();
    assert_eq!(
        error.downcast_ref::<StationError>(),
        Some(&StationError::CoreMissing(5))
    );
}

/// Losing the persisted override in picked/upsert projections would make preview and push disagree.
#[test]
fn persisted_override_survives_station_uid_translation() {
    let entries = [CoreKeyEntry {
        uid: 3,
        name: "Fixture".into(),
        key: Secret::new("synthetic-core-key"),
        transport: None,
        active: true,
        endpoint_override: "Core.Example.Invalid:5020".into(),
    }];
    let picks = [cores_sync::Upsert {
        terminal_uid: 3,
        station_uid: 9,
        add: false,
    }];
    let keys = super::upsert_keys(&entries, &picks).unwrap();
    assert_eq!(keys[0].uid, 9);
    assert_eq!(keys[0].endpoint_override, "Core.Example.Invalid:5020");
    assert_eq!(
        saved_local_cores(&entries, &[3])[0].endpoint_override,
        "Core.Example.Invalid:5020"
    );
}

/// Collect the exact lines the production job would send to Settings.
fn lines(show: impl FnOnce(&mut dyn FnMut(moon_remote::progress::Progress))) -> Vec<String> {
    let mut lines = Vec::new();
    show(&mut |event| {
        if let Some(text) = super::super::text::progress(event) {
            lines.push(text);
        }
    });
    lines
}

/// Returning a formatted string here makes an empty-password form show English in all locales.
#[test]
fn missing_password_and_core_selection_are_typed() {
    let failure = first_access("root".into(), None, None).err().unwrap();
    assert_eq!(
        failure.downcast_ref::<StationError>(),
        Some(&StationError::EmptyPassword)
    );
    let failure = core_keys(&[]).err().unwrap();
    assert_eq!(
        failure.downcast_ref::<StationError>(),
        Some(&StationError::NoCorePicked)
    );
}

/// Flattening lookup errors loses the missing uid or core name needed for recovery guidance.
#[test]
fn missing_and_keyless_cores_fail_before_server_work() {
    let entries = [CoreKeyEntry {
        endpoint_override: String::new(),
        uid: 17,
        name: "Fixture core".into(),
        key: Secret::default(),
        transport: None,
        active: true,
    }];
    let missing = picked_core_key(&entries, 19).err().unwrap();
    assert_eq!(
        missing.downcast_ref::<StationError>(),
        Some(&StationError::CoreMissing(19))
    );
    let keyless = picked_core_key(&entries, 17).err().unwrap();
    assert_eq!(
        keyless.downcast_ref::<StationError>(),
        Some(&StationError::CoreWithoutKey("Fixture core".into()))
    );
    assert!(!format!("{keyless:#}").contains("Secret"));
}

/// Suppressing helper tokens must not suppress stopped/no-API Status feedback in Station.
#[test]
fn status_without_api_still_reaches_settings() {
    let _locale = crate::test_locale::force("en");
    let stopped = BotState {
        stopped: true,
        ..BotState::default()
    };
    assert_eq!(
        lines(|say| show_status(&stopped, say)),
        ["The service on the server is stopped."]
    );
    let old = BotState {
        no_api: true,
        ..BotState::default()
    };
    let shown = lines(|say| show_status(&old, say));
    assert!(shown[0].contains("Update the service"));
}

/// Prefixing journal entries with station.detail makes every requested row wrap into noisy prose.
#[test]
fn requested_journal_preserves_raw_lines_without_detail_prefixes() {
    let _locale = crate::test_locale::force("en");
    let shown = lines(|say| show_journal("synthetic journal entry\nsecond entry", say));
    assert_eq!(
        shown,
        [
            "Station journal:",
            "synthetic journal entry",
            "second entry"
        ]
    );
}

/// An excluded synthetic uid must not participate in matching or inflate a fresh uid allocation.
#[test]
fn excluded_persisted_keys_do_not_raise_allocated_uids() {
    let all = [3, 1000].map(|uid| CoreKeyEntry {
        endpoint_override: String::new(),
        uid,
        name: format!("Core {uid}"),
        key: Secret::new("synthetic-fixture"),
        transport: None,
        active: true,
    });
    let here = saved_local_cores(&all, &[3]);
    assert_eq!(here.iter().map(|core| core.uid).collect::<Vec<_>>(), [3]);
    let listing = [ListedCore {
        endpoint_override: None,
        uid: 3,
        name: "Other address".into(),
        address: Some("198.51.100.9:4510".into()),
        key_fp: None,
    }];
    let rows = cores_sync::reconcile(&here, &listing, None);
    assert_eq!(cores_sync::bulk(&rows)[0].station_uid, 4);
    assert!(saved_local_cores(&all, &[]).is_empty());
}

/// Treating reinstall picks as unconditional adds refuses an existing address or overwrites a uid.
#[test]
fn install_reconciles_existing_addresses_and_preserves_station_only_cores() {
    // Frozen TESTKEY V1 export from the endpoint contract fixture.
    let key = "sX85BQAAAAD4HMdln7gLXlN0DqD1Qs810ml1VLTx0vkRfwzU9VrjS+XMkD1SzrhZWGd2JDVy92AArwH8gJLfmM/47yuKci+sFrrtNibJShbRnc1HGycnqLRazhICIMdoPAhGryNcv1KZClUCEhH6mRG/Np81EodJlA=="; // gitleaks:allow
    let keys = [3, 5].map(|uid| moon_remote::station::CoreKey {
        endpoint_override: String::new(),
        uid,
        name: format!("Local {uid}"),
        transport: None,
        key: Secret::new(key),
    });
    let address = moon_core::station_api::core_address(keys[0].key.expose(), "");
    assert!(address.is_some());
    let listing = [
        ListedCore {
            endpoint_override: None,
            uid: 9,
            name: "Old name".into(),
            address,
            key_fp: None,
        },
        ListedCore {
            endpoint_override: None,
            uid: 5,
            name: "Station only".into(),
            address: Some("198.51.100.9:4510".into()),
            key_fp: None,
        },
    ];
    assert_eq!(
        super::install_changes(&keys[..1], Some(&listing), None).unwrap(),
        [cores_sync::Upsert {
            terminal_uid: 3,
            station_uid: 9,
            add: false,
        }]
    );
    assert_eq!(
        super::install_changes(&keys[1..], Some(&listing[1..]), None).unwrap(),
        [cores_sync::Upsert {
            terminal_uid: 5,
            station_uid: 6,
            add: true,
        }]
    );
    assert_eq!(
        super::install_changes(&keys[..1], None, None).unwrap(),
        [cores_sync::Upsert {
            terminal_uid: 3,
            station_uid: 3,
            add: true,
        }]
    );
}

fn synthetic_target() -> moon_remote::ssh::Target {
    moon_remote::ssh::Target {
        host: "synthetic.invalid".into(),
        port: 22,
    }
}

fn synthetic_host() -> moon_remote::hosts::Host {
    moon_remote::hosts::Host {
        addr: "synthetic.invalid:22".into(),
        fingerprint: "SHA256:synthetic".into(),
        admin: Some("moon".into()),
        key_login: None,
    }
}

fn synthetic_setup() -> moon_remote::setup::Setup {
    moon_remote::setup::Setup {
        target: synthetic_target(),
        first: None,
        legacy_admin_password: None,
        station: moon_remote::setup::StationBinary::Keep,
        host_key: None,
    }
}

/// Pointing a job at another control's label would tell the user the wrong button is running:
/// "Status" while the service update holds every button, or "Revoke all chats" while a
/// notification save does.
#[test]
fn station_tape_job_button_names_the_control_that_starts_it() {
    use std::collections::BTreeMap;

    use moon_core::config::Secret;
    use moon_core::station_api::{Access, ChatNotifyRow, TapeWindow};
    use moon_remote::station::BotChange;

    use super::{BotPlan, CoreStart, Job, JobButton};

    let target = synthetic_target();
    let tape = TapeWindow {
        margin_s: 30,
        long_position_min: 5,
    };
    let upsert = |add: bool| cores_sync::Upsert {
        terminal_uid: 1,
        station_uid: 2,
        add,
    };
    let mut notify = BTreeMap::new();
    notify.insert(7, ChatNotifyRow::default());
    let cases = [
        (
            Job::Update {
                target: target.clone(),
            },
            false,
            JobButton::Key("telegram.server.update"),
        ),
        (
            Job::Status {
                target: target.clone(),
            },
            false,
            JobButton::Key("telegram.server.status"),
        ),
        (
            Job::Resetup {
                setup: synthetic_setup(),
                cores: Vec::new(),
            },
            false,
            JobButton::Key("telegram.server.resetup"),
        ),
        (
            Job::Logs {
                target: target.clone(),
            },
            false,
            JobButton::Key("telegram.server.logs"),
        ),
        (
            Job::Tape {
                target: target.clone(),
                tape,
                catchup: None,
                keep: None,
            },
            false,
            JobButton::Key("telegram.server.tape_set"),
        ),
        (
            Job::InstallProbe {
                target: target.clone(),
            },
            false,
            JobButton::Key("telegram.server.install"),
        ),
        (
            Job::Install {
                setup: synthetic_setup(),
                cores: vec![1],
                bot: BotPlan::Keep,
            },
            false,
            JobButton::Key("telegram.server.install_confirm"),
        ),
        (
            Job::AddressProbe {
                source: synthetic_host(),
                target: target.clone(),
            },
            false,
            JobButton::Key("telegram.server.address_probe"),
        ),
        (
            Job::AddressChange {
                change: moon_remote::station::access::AddressChange {
                    source: synthetic_host(),
                    target: target.clone(),
                    fingerprint: "SHA256:synthetic".into(),
                },
            },
            false,
            JobButton::Key("telegram.server.address_confirm"),
        ),
        (
            Job::Remove {
                source: synthetic_host(),
            },
            false,
            JobButton::Key("telegram.server.remove"),
        ),
        (
            Job::Bot {
                target: target.clone(),
                bot: BotPlan::Keep,
            },
            false,
            JobButton::Key("telegram.server.move_bot"),
        ),
        (
            Job::BotOff {
                target: target.clone(),
                restore: false,
                recovered: None,
            },
            false,
            JobButton::Key("telegram.server.bot_off"),
        ),
        (
            Job::ServerToken {
                target: target.clone(),
                token: Secret::new("synthetic-token"),
                change: BotChange::default(),
            },
            false,
            JobButton::Key("telegram.server.token_set"),
        ),
        (
            Job::ServerToken {
                target: target.clone(),
                token: Secret::new("synthetic-token"),
                change: BotChange::default(),
            },
            true,
            JobButton::Key("telegram.server.token_replace"),
        ),
        (
            Job::BotState {
                target: target.clone(),
            },
            false,
            JobButton::Key("telegram.server.refresh"),
        ),
        (
            Job::PairIssue {
                target: target.clone(),
            },
            false,
            JobButton::Key("telegram.pair_new"),
        ),
        (
            Job::Access {
                target: target.clone(),
                base: Access::default(),
                access: Access::default(),
                edits: true,
            },
            false,
            JobButton::Key("telegram.server.access_apply"),
        ),
        (
            Job::Access {
                target: target.clone(),
                base: Access::default(),
                access: Access {
                    notify: Some(notify),
                    ..Access::default()
                },
                edits: false,
            },
            false,
            JobButton::Key("telegram.notify_editor.save"),
        ),
        (
            Job::Access {
                target: target.clone(),
                base: Access::default(),
                access: Access::default(),
                edits: false,
            },
            false,
            JobButton::Key("telegram.pair_reset"),
        ),
        (
            Job::MiniApp {
                target: target.clone(),
                on: true,
            },
            false,
            JobButton::Key("telegram.server.mini_app"),
        ),
        (
            Job::AutoUpdate {
                target: target.clone(),
                on: false,
            },
            false,
            JobButton::Key("telegram.server.auto_update"),
        ),
        (
            Job::Groups {
                target: target.clone(),
                groups: Vec::new(),
            },
            false,
            JobButton::Key("telegram.server.groups_send"),
        ),
        (
            Job::Cores {
                target: target.clone(),
                upsert: vec![upsert(true)],
                eligible: vec![1],
                started: CoreStart::Add,
            },
            false,
            JobButton::Key("telegram.server.cores_add"),
        ),
        (
            Job::Cores {
                target: target.clone(),
                upsert: vec![upsert(false)],
                eligible: vec![1],
                started: CoreStart::Name,
            },
            false,
            JobButton::Key("telegram.server.cores_name"),
        ),
        (
            Job::Cores {
                target: target.clone(),
                upsert: vec![upsert(false)],
                eligible: vec![1],
                started: CoreStart::Key,
            },
            false,
            JobButton::Key("telegram.server.cores_key"),
        ),
        (
            Job::Cores {
                target: target.clone(),
                upsert: vec![upsert(true)],
                eligible: vec![1],
                started: CoreStart::Bulk,
            },
            false,
            JobButton::CoresAll(1),
        ),
        (
            Job::Cores {
                target: target.clone(),
                upsert: vec![upsert(false), upsert(true)],
                eligible: vec![1],
                started: CoreStart::Bulk,
            },
            false,
            JobButton::CoresAll(2),
        ),
        (
            Job::CoresRemove {
                target: target.clone(),
                uids: vec![2],
                names: vec!["Synthetic".into()],
                addresses: vec![None],
                eligible: vec![1],
            },
            false,
            JobButton::Key("telegram.server.cores_remove_confirm"),
        ),
        (
            Job::Zone {
                target: target.clone(),
                zone: "UTC".into(),
            },
            false,
            JobButton::Background,
        ),
    ];
    for (job, has_token, expected) in cases {
        assert_eq!(JobButton::of(&job, has_token), expected);
    }
    assert_eq!(JobButton::Background.text(), "");
}

#[test]
fn first_login_defaults_to_root_in_both_forms() {
    let _locale = crate::test_locale::force("en");
    use moon_remote::setup::FirstAccess;
    let access = |login: &str| {
        first_access(
            login.into(),
            Some(zeroize::Zeroizing::new("example".into())),
            None,
        )
    };
    for (login, expected) in [("", "root"), ("  ", "root"), (" admin ", "admin")] {
        assert!(
            matches!(access(login), Ok(FirstAccess::Password { user, .. }) if user == expected)
        );
    }
    assert!(access("ad min").is_err());
}
