use super::*;

/// A receiving core with every precondition met and the link up.
fn receiving() -> CoreMoonStreamer {
    CoreMoonStreamer {
        receive_enabled: true,
        source: MoonStreamerSource::Custom(Ipv4Addr::new(203, 0, 113, 9)),
        last_custom_server: Some(Ipv4Addr::new(203, 0, 113, 9)),
        distribution_enabled: false,
        can_configure: true,
        reception_supported: true,
        fast_charts: true,
        udp_port: 2501,
        receiver: MoonStreamerReceiver {
            online: true,
            trades_per_second: 120,
            packet_loss_percent: 0.3,
            max_packet_loss_percent: 1.5,
            source_users: 4,
            checksum_errors: 0,
        },
        distribution: MoonStreamerDistribution {
            listener: MoonStreamerListener::NotStarted,
            port_ping_seen: false,
            subscribers: 0,
        },
    }
}

/// Breakage: checking the link before the preconditions reports an unsupported exchange as a
/// silent server, and sends the reader to the wrong place.
#[test]
fn a_blocked_precondition_outranks_the_offline_link() {
    let mut state = receiving();
    state.receiver.online = false;
    state.reception_supported = false;
    assert_eq!(state.reception(), MoonStreamerReception::Unsupported);

    state.reception_supported = true;
    state.fast_charts = false;
    assert_eq!(state.reception(), MoonStreamerReception::NeedsFastCharts);

    state.fast_charts = true;
    assert_eq!(state.reception(), MoonStreamerReception::Silent);
}

/// Breakage: reading the link instead of the switch would call a switched-off core with stale
/// traffic "online", or a switched-on one "off".
#[test]
fn the_switch_decides_off_and_the_link_decides_online() {
    let mut state = receiving();
    assert_eq!(
        state.reception(),
        MoonStreamerReception::Online {
            trades_per_second: 120,
            packet_loss_percent: 0.3,
        }
    );
    state.receive_enabled = false;
    assert_eq!(state.reception(), MoonStreamerReception::Off);
}

/// Breakage: a distributing core that does not receive would drop out of the periodic refresh,
/// and its subscriber count would freeze.
#[test]
fn a_distributing_core_is_in_use_without_reception() {
    let mut state = receiving();
    state.receive_enabled = false;
    assert!(!MoonStreamerReport::Full(state).in_use());
    state.distribution_enabled = true;
    assert!(MoonStreamerReport::Full(state).in_use());
    assert!(MoonStreamerReport::Switch(true).in_use());
    assert!(!MoonStreamerReport::Unknown.in_use());
}
