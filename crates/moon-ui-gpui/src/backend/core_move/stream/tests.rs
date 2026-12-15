use std::net::{IpAddr, Ipv4Addr};

use moon_core::feed::{
    CoreMoonStreamer, MoonStreamerDistribution, MoonStreamerListener, MoonStreamerReceiver,
    MoonStreamerSource,
};

use super::{StaleStream, stale_stream};

const OLD: Ipv4Addr = Ipv4Addr::new(198, 51, 100, 7);
const NEW: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 5);
const ELSEWHERE: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 44);

/// A core taking `source` on stream port `port`, serving its own stream when `serves`.
fn stream(source: MoonStreamerSource, port: u16, serves: bool) -> CoreMoonStreamer {
    CoreMoonStreamer {
        receive_enabled: true,
        source,
        last_custom_server: None,
        distribution_enabled: serves,
        can_configure: true,
        reception_supported: true,
        fast_charts: true,
        udp_port: port,
        receiver: MoonStreamerReceiver {
            online: false,
            trades_per_second: 0,
            packet_loss_percent: 0.0,
            max_packet_loss_percent: 0.0,
            source_users: 0,
            checksum_errors: 0,
        },
        distribution: MoonStreamerDistribution {
            listener: MoonStreamerListener::NotStarted,
            port_ping_seen: false,
            subscribers: 0,
        },
    }
}

/// Run the rule for a move from `OLD` to `new` with no other cores, returning the own address.
fn own(moved: &CoreMoonStreamer, new: Ipv4Addr) -> Option<Ipv4Addr> {
    stale_stream(IpAddr::V4(OLD), Some(IpAddr::V4(new)), moved, []).own
}

/// Breakage: a core left asking its old machine falls silent with nothing on screen saying why;
/// a warning about an address that is right sends the user to change a working setting.
#[test]
fn the_moved_cores_own_address_is_named_only_when_it_is_the_old_machine() {
    let custom = |ip| stream(MoonStreamerSource::Custom(ip), 2503, false);
    assert_eq!(own(&custom(OLD), NEW), Some(OLD));
    assert_eq!(own(&custom(ELSEWHERE), NEW), None);
    // The address means "this machine", and this machine was the old one.
    assert_eq!(
        own(&custom(Ipv4Addr::LOCALHOST), NEW),
        Some(Ipv4Addr::LOCALHOST)
    );
    // Reinstalled on the same machine: every address still holds.
    assert_eq!(own(&custom(OLD), OLD), None);

    // On the common streamer the stored own server is one press away from being used again.
    let mut common = stream(MoonStreamerSource::Common, 2503, false);
    assert_eq!(own(&common, NEW), None);
    common.last_custom_server = Some(OLD);
    assert_eq!(own(&common, NEW), Some(OLD));
}

/// Breakage: naming a core that takes another exchange's stream, or any core when the moved one
/// serves nobody, blames an address another server on that machine still answers at.
#[test]
fn other_cores_are_named_only_when_they_took_the_moved_cores_stream() {
    let at = |ip| stream(MoonStreamerSource::Custom(ip), 2503, false);
    let (asks_old, asks_elsewhere) = (at(OLD), at(ELSEWHERE));
    let other_exchange = stream(MoonStreamerSource::Custom(OLD), 2501, false);
    let common = stream(MoonStreamerSource::Common, 2503, false);
    let local = at(Ipv4Addr::LOCALHOST);
    // Its trades come from the exchange: the stored address is not in use.
    let mut off = at(OLD);
    off.receive_enabled = false;
    let others = [
        ("CORE_A", IpAddr::V4(ELSEWHERE), &asks_old),
        ("CORE_B", IpAddr::V4(OLD), &asks_elsewhere),
        ("CORE_C", IpAddr::V4(ELSEWHERE), &other_exchange),
        ("CORE_D", IpAddr::V4(ELSEWHERE), &common),
        // Loopback on the old machine was the moved core; on another machine it never was.
        ("CORE_E", IpAddr::V4(OLD), &local),
        ("CORE_F", IpAddr::V4(ELSEWHERE), &local),
        ("CORE_G", IpAddr::V4(ELSEWHERE), &off),
    ];
    let run = |serves| {
        let moved = stream(MoonStreamerSource::Common, 2503, serves);
        stale_stream(IpAddr::V4(OLD), Some(IpAddr::V4(NEW)), &moved, others)
    };
    assert_eq!(
        run(true),
        StaleStream {
            own: None,
            others: vec!["CORE_A".into(), "CORE_E".into()],
        }
    );
    assert_eq!(run(false), StaleStream::default());
}
