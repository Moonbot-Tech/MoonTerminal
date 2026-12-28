use super::{NewJob, NewPhase, unique_name};
use gpui::Task;

/// Re-entering the same host must report a retry without saving or overwriting an edited draft.
#[test]
fn address_save_reports_changed_then_unchanged() {
    let mut saved = address_config();
    saved.servers[0].endpoint_override = ":5010".into();
    let mut draft = Some(saved.clone());
    assert!(
        super::save_wizard_address(&mut saved, &mut draft, 42, "203.0.113.24", None, |_| Ok(()))
            .unwrap()
    );
    assert_eq!(saved.servers[0].endpoint_override, "203.0.113.24:5010");
    draft.as_mut().unwrap().servers[0].endpoint_override = "203.0.113.25:6000".into();
    assert!(
        !super::save_wizard_address(&mut saved, &mut draft, 42, "203.0.113.24", None, |_| {
            panic!("unchanged address reached persistence")
        })
        .unwrap()
    );
    assert_eq!(saved.servers[0].endpoint_override, "203.0.113.24:5010");
    assert_eq!(
        draft.unwrap().servers[0].endpoint_override,
        "203.0.113.25:6000"
    );
}

/// Host correction must preserve the exported port and must not acquire station ownership.
#[test]
fn address_save_preserves_key_port_and_open_draft() {
    let mut saved = address_config();
    let mut draft = Some(saved.clone());
    draft.as_mut().unwrap().servers[0].name = "Draft name".into();
    let mut committed = None;
    super::save_wizard_address(
        &mut saved,
        &mut draft,
        42,
        "203.0.113.24",
        None,
        |candidate| {
            committed = Some(candidate.clone());
            Ok(())
        },
    )
    .unwrap();
    for config in [&saved, draft.as_ref().unwrap(), committed.as_ref().unwrap()] {
        let row = &config.servers[0];
        let endpoint = moon_core::config::parse_endpoint_override(&row.endpoint_override).unwrap();
        let target =
            moon_core::config::target_from_key(row.key.expose(), endpoint.as_ref()).unwrap();
        assert_eq!(target.text(), "203.0.113.24:4321");
        assert!(!row.endpoint_to_station);
    }
    assert_eq!(draft.unwrap().servers[0].name, "Draft name");
    assert_eq!(
        saved.servers[0].endpoint_override,
        committed.unwrap().servers[0].endpoint_override
    );
}

/// A host correction must retain a custom override port in both saved config and an edited draft.
#[test]
fn address_save_preserves_existing_override_port() {
    for host in ["203.0.113.24", "core.example", "2001:db8::24"] {
        let mut saved = address_config();
        saved.servers[0].endpoint_override = ":5010".into();
        saved.servers[0].endpoint_to_station = true;
        let mut draft = Some(saved.clone());
        draft.as_mut().unwrap().servers[0].endpoint_override = ":6000".into();
        let mut committed = None;
        super::save_wizard_address(&mut saved, &mut draft, 42, host, None, |candidate| {
            committed = Some(candidate.clone());
            Ok(())
        })
        .unwrap();
        for config in [&saved, draft.as_ref().unwrap(), committed.as_ref().unwrap()] {
            let row = &config.servers[0];
            let endpoint = moon_core::config::parse_endpoint_override(&row.endpoint_override)
                .unwrap()
                .unwrap();
            let target =
                moon_core::config::target_from_key(row.key.expose(), Some(&endpoint)).unwrap();
            assert_eq!(target.port, 5010);
            assert_eq!(target.host.to_string(), host);
            assert!(row.endpoint_to_station);
            assert_eq!(row.endpoint_override, saved.servers[0].endpoint_override);
        }
    }
}

/// Host validation belongs to persistence and must reject a supplied port before saving anything.
#[test]
fn address_save_rejects_invalid_host_before_persistence() {
    for host in [
        "",
        ":5010",
        "203.0.113.24:5010",
        "not a host",
        "203.0.113.999",
    ] {
        let mut saved = address_config();
        let mut draft = Some(saved.clone());
        let error = super::save_wizard_address(&mut saved, &mut draft, 42, host, None, |_| {
            panic!("invalid input reached persistence")
        })
        .unwrap_err();
        assert!(error.is::<super::InvalidWizardAddress>());
        assert!(saved.servers[0].endpoint_override.is_empty());
        assert!(draft.unwrap().servers[0].endpoint_override.is_empty());
    }
}

/// Disk failure must publish neither the replacement address nor an open draft change.
#[test]
fn address_save_failure_publishes_nothing() {
    let mut saved = address_config();
    saved.servers[0].endpoint_to_station = true;
    let mut draft = Some(saved.clone());
    assert!(
        super::save_wizard_address(&mut saved, &mut draft, 42, "203.0.113.24", None, |_| {
            Err(anyhow::anyhow!("synthetic disk failure"))
        })
        .is_err()
    );
    for config in [&saved, draft.as_ref().unwrap()] {
        assert!(config.servers[0].endpoint_override.is_empty());
        assert!(config.servers[0].endpoint_to_station);
    }
}

/// Frozen synthetic MoonProto V1 export carries port 4321, independently of override code.
fn address_config() -> moon_core::config::AppConfig {
    let mut row = crate::settings::connections::table::new_server_row(
        1,
        "CORE_A".into(),
        moon_core::config::servers::default_group(),
        "sX85BQAAAAD4HMdln7gLXlN0DqD1Qs810ml1VLTx0vkRfwzU9VrjS+XMkD1SzrhZWGd2JDVy92AArwH8gJLfmM/47yuKci+sFrrtNibJShbRnc1HGycnqLRazhICIMdoPAhGryNcv1KZClUCEhH6mRG/Np81EodJlA==",
        [0, 0, 0],
    );
    row.uid = 42;
    moon_core::config::AppConfig::headless(vec![row])
}

#[test]
fn a_taken_name_gets_the_first_free_number() {
    let taken = ["mbcore", "mbcore 2", "BB1"];
    assert_eq!(unique_name("mbcore", taken.iter().copied()), "mbcore 3");
    assert_eq!(unique_name("mbnew", taken.iter().copied()), "mbnew");
}

impl NewJob {
    /// A Windows recovery prompt whose worker channel is read by the test.
    #[cfg(windows)]
    pub(crate) fn local_review(
        version: super::CoreVersion,
    ) -> (Self, std::sync::mpsc::Receiver<super::NewCommand>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut job = Self::fixture(NewPhase::ExistingLocal { port: 5160 });
        job.local = true;
        job.version = version;
        job.commands = Some(tx);
        (job, rx)
    }

    /// Stage a wizard phase without a worker or filesystem effects.
    pub(crate) fn fixture(phase: NewPhase) -> Self {
        job(phase).expect("fixture")
    }
}

/// Build a backend job with no worker or filesystem effects for reset-path tests.
fn job(phase: NewPhase) -> Option<NewJob> {
    Some(NewJob {
        version: Default::default(),
        phase,
        local: false,
        lines: Vec::new(),
        status: None,
        exchanges: Vec::new(),
        running: Vec::new(),
        public_ip: String::new(),
        proto_port: 0,
        dir: None,
        uid: None,
        demo: false,
        archive: false,
        row_kept: false,
        row_error: None,
        commands: None,
        _task: Task::ready(()),
    })
}

/// A core hands its key out in a fresh packet every time; comparing the texts would add a second
/// row for a restored core and rewrite a row after every exchange switch for nothing.
#[test]
fn one_key_in_two_packets_is_one_key() {
    use moon_core::config::TransportVersion;
    use moon_core::core_move::key_packet::ConnectionPacket;
    let address = std::net::Ipv4Addr::new(203, 0, 113, 24);
    let key = ConnectionPacket::generate(address, 3312, TransportVersion::V0).unwrap();
    let (first, second) = (key.export().unwrap(), key.export().unwrap());
    assert_ne!(first, second, "a packet carries fresh stamps");
    assert!(super::same_connection_key(&first, &second));
    let other = ConnectionPacket::generate(address, 3312, TransportVersion::V0).unwrap();
    assert!(!super::same_connection_key(
        &first,
        &other.export().unwrap()
    ));
    assert!(super::same_connection_key(" not a packet ", "not a packet"));
    assert!(!super::same_connection_key(&first, "not a packet"));
}

#[test]
fn the_first_saved_exit_follows_the_wizard_even_with_an_earlier_draft_connection() {
    use crate::settings::connections::table::new_server_row;
    use moon_core::config::{AppConfig, GroupExitSettings};
    let row = |name: &str, group: &str| new_server_row(1, name.into(), group.into(), "", [0; 3]);
    let mut saved = AppConfig::headless(vec![]);
    saved.newcomer_exit_pending = true;
    let mut unsaved = saved.clone();
    unsaved.servers.push(row("A", "desk"));
    saved.servers.push(row("B", "default"));
    saved.persistence_snapshot().unwrap();
    for edited in [false, true] {
        let mut preview = unsaved.clone();
        let expected = if edited {
            let exit = &mut preview.group_mut("default").trade.exit;
            exit.take_profit_pct = 2.0;
            *exit
        } else {
            GroupExitSettings::newcomer()
        };
        super::mirror_wizard_row(&mut preview, &saved, &saved.servers[0]);
        preview.persistence_snapshot().unwrap();
        assert_eq!(
            preview.group("desk").trade.exit,
            GroupExitSettings::default()
        );
        assert_eq!(preview.group("default").trade.exit, expected);
    }
}

/// Localized context cannot change the underlying timeout category or expose its text.
#[test]
fn same_failure_in_two_languages() {
    for text in ["Server unavailable", "Servidor no disponible"] {
        let error =
            anyhow::Error::new(moon_remote::error::StationError::ConnectTimeout).context(text);
        assert_eq!(super::failure_kind(&error), "SSH connection timeout");
    }
}
