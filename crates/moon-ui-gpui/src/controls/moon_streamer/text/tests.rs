use std::net::Ipv4Addr;

use moon_core::feed::{
    CoreMoonStreamer, MoonStreamerDistribution, MoonStreamerListener, MoonStreamerReceiver,
    MoonStreamerReport, MoonStreamerSource,
};

use moon_remote::core_cmds::PortAdmission;

use super::{Tone, parse_server_ip, percent, port_line, status_cell, warns_linux_common};
use crate::backend::core_cmds::StreamPortState;

/// A core receiving from its own server with the link up and distribution off.
fn state() -> CoreMoonStreamer {
    CoreMoonStreamer {
        receive_enabled: true,
        source: MoonStreamerSource::Custom(Ipv4Addr::new(203, 0, 113, 9)),
        last_custom_server: None,
        distribution_enabled: false,
        can_configure: true,
        reception_supported: true,
        fast_charts: true,
        udp_port: 2501,
        receiver: MoonStreamerReceiver {
            online: true,
            trades_per_second: 120,
            packet_loss_percent: 0.34,
            max_packet_loss_percent: 2.0,
            source_users: 3,
            checksum_errors: 0,
        },
        distribution: MoonStreamerDistribution {
            listener: MoonStreamerListener::NotStarted,
            port_ping_seen: false,
            subscribers: 0,
        },
    }
}

/// Breakage: accepting `0.0.0.0` or a broadcast address stores a source no server answers from;
/// rejecting a pasted address with blanks around it refuses a valid one.
#[test]
fn only_a_unicast_ipv4_is_a_server_address() {
    assert_eq!(
        parse_server_ip(" 203.0.113.9 "),
        Some(Ipv4Addr::new(203, 0, 113, 9))
    );
    assert_eq!(parse_server_ip("0.0.0.0"), None);
    assert_eq!(parse_server_ip("255.255.255.255"), None);
    assert_eq!(parse_server_ip("224.0.0.1"), None);
    assert_eq!(parse_server_ip("stream.example.org"), None);
    assert_eq!(parse_server_ip("203.0.113"), None);
}

/// Breakage: printing the raw float shows `0.34000000000000002`, and a NaN from the wire would
/// print as `NaN`.
#[test]
fn a_percentage_prints_one_decimal() {
    assert_eq!(percent(0.34), "0.3");
    assert_eq!(percent(2.0), "2");
    assert_eq!(percent(f64::NAN), "—");
}

/// Breakage: a server that could not open its port would read as healthy because reception is.
#[test]
fn a_failed_server_turns_the_cell_bad() {
    // The cell text goes through `t!()`: the guard warms the dictionary on a large stack and
    // keeps the process-wide locale still while the test reads it.
    let _locale = crate::test_locale::force("en");
    let mut s = state();
    assert_eq!(
        status_cell(&MoonStreamerReport::Full(s)).map(|c| c.0),
        Some(Tone::Good)
    );
    s.distribution_enabled = true;
    s.distribution.listener = MoonStreamerListener::BindFailed;
    let report = MoonStreamerReport::Full(s);
    assert_eq!(status_cell(&report).map(|c| c.0), Some(Tone::Bad));
}

/// Breakage: drawing a core that reports nothing as "off" claims a switch position nobody read,
/// and a receiving core with no traffic must read as broken, not as quiet.
#[test]
fn a_silent_core_has_no_cell_and_a_dead_stream_is_bad() {
    // The cell text goes through `t!()`: the guard warms the dictionary on a large stack and
    // keeps the process-wide locale still while the test reads it.
    let _locale = crate::test_locale::force("en");
    assert_eq!(status_cell(&MoonStreamerReport::Unknown), None);
    let mut s = state();
    s.receiver.online = false;
    assert_eq!(
        status_cell(&MoonStreamerReport::Full(s)).map(|c| c.0),
        Some(Tone::Bad)
    );
}

/// Breakage: warning on the user's own server tells them to leave the right setup, and warning a
/// Windows core calls a desktop a trading server.
#[test]
fn only_a_linux_core_on_the_common_streamer_is_warned() {
    let own = state();
    let mut common = state();
    common.source = MoonStreamerSource::Common;
    assert!(warns_linux_common(&common, true));
    assert!(!warns_linux_common(&common, false));
    assert!(!warns_linux_common(&own, true));
}

/// Breakage: painting an untouched firewall or a missing one as opened, or asking the user to
/// open by hand a port the outside has already reached.
#[test]
fn the_port_line_claims_open_only_when_it_is() {
    let _locale = crate::test_locale::force("en");
    let tone = |admission| {
        port_line(true, &StreamPortState::Done(admission), 2503, false).map(|line| line.0)
    };
    assert_eq!(tone(PortAdmission::Opened), Some(Tone::Good));
    assert_eq!(tone(PortAdmission::AlreadyOpen), Some(Tone::Good));
    assert_eq!(tone(PortAdmission::NoFirewall), Some(Tone::Muted));
    assert_eq!(tone(PortAdmission::OtherFirewall), Some(Tone::Warn));

    let by_hand = port_line(false, &StreamPortState::Idle, 2503, false).unwrap();
    assert!(by_hand.1.contains("2503"), "{}", by_hand.1);
    assert_eq!(port_line(false, &StreamPortState::Idle, 2503, true), None);
}
