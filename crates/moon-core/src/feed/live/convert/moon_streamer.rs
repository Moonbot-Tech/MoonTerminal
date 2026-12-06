//! Moon Streamer projections between moonproto and the terminal's own types.

use crate::feed::{
    CoreMoonStreamer, MoonStreamerDistribution, MoonStreamerListener, MoonStreamerReceiver,
    MoonStreamerReport, MoonStreamerSource,
};

/// Project what the runtime report says about Moon Streamer.
///
/// The full state wins over the switch: an N2 core sends both, and the full state carries the same
/// reception switch with everything behind it. `moon_stream_enabled` is `None` on every core before
/// 7.73 N1 and `moon_streamer` is omitted before N2 (`RuntimeStateCommand`'s own docs).
pub(in crate::feed::live) fn moon_streamer_from_proto(
    s: &moonproto::RuntimeStateCommand,
) -> MoonStreamerReport {
    if let Some(state) = s.moon_streamer.as_ref() {
        MoonStreamerReport::Full(moon_streamer_state_from_proto(state))
    } else if let Some(on) = s.moon_stream_enabled {
        MoonStreamerReport::Switch(on)
    } else {
        MoonStreamerReport::Unknown
    }
}

/// Project the N2 state, keeping only what the terminal shows.
fn moon_streamer_state_from_proto(s: &moonproto::state::MoonStreamerState) -> CoreMoonStreamer {
    use moonproto::state::MoonStreamerListenerStatus as L;
    CoreMoonStreamer {
        receive_enabled: s.receive_enabled,
        source: moon_streamer_source_from_proto(s.source),
        last_custom_server: s.last_custom_server,
        distribution_enabled: s.distribution_enabled,
        can_configure: s.can_configure,
        reception_supported: s.reception_supported,
        fast_charts: s.fast_charts,
        udp_port: s.udp_port,
        receiver: MoonStreamerReceiver {
            online: s.receiver.online,
            trades_per_second: s.receiver.trades_per_second,
            packet_loss_percent: s.receiver.packet_loss_percent,
            max_packet_loss_percent: s.receiver.max_packet_loss_percent,
            source_users: s.receiver.source_users,
            checksum_errors: s.receiver.checksum_errors,
        },
        distribution: MoonStreamerDistribution {
            listener: match s.distribution.listener_status {
                L::NotStarted => MoonStreamerListener::NotStarted,
                L::Listening => MoonStreamerListener::Listening,
                L::BindFailed => MoonStreamerListener::BindFailed,
                L::Unknown(code) => MoonStreamerListener::Unknown(code),
            },
            port_ping_seen: s.distribution.port_ping_seen,
            subscribers: s.distribution.subscribers,
        },
    }
}

/// Project a source from the wire.
pub(in crate::feed::live) fn moon_streamer_source_from_proto(
    source: moonproto::state::MoonStreamerSource,
) -> MoonStreamerSource {
    match source {
        moonproto::state::MoonStreamerSource::Common => MoonStreamerSource::Common,
        moonproto::state::MoonStreamerSource::Custom(ip) => MoonStreamerSource::Custom(ip),
    }
}

/// The wire form of a source the terminal asks for.
pub(in crate::feed::live) fn moon_streamer_source_to_proto(
    source: MoonStreamerSource,
) -> moonproto::state::MoonStreamerSource {
    match source {
        MoonStreamerSource::Common => moonproto::state::MoonStreamerSource::Common,
        MoonStreamerSource::Custom(ip) => moonproto::state::MoonStreamerSource::Custom(ip),
    }
}
