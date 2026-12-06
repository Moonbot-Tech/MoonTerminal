use std::net::Ipv4Addr;

use super::super::commands::tests::{CORE, fixture};
use super::*;
use crate::feed::{
    CoreMoonStreamer, MoonStreamerDistribution, MoonStreamerListener, MoonStreamerReceiver,
};

/// A full-state core report with the given switches.
fn full(receive: bool, can_configure: bool) -> MoonStreamerReport {
    MoonStreamerReport::Full(CoreMoonStreamer {
        receive_enabled: receive,
        source: MoonStreamerSource::Common,
        last_custom_server: None,
        distribution_enabled: false,
        can_configure,
        reception_supported: true,
        fast_charts: true,
        udp_port: 2501,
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
    })
}

/// Mark the fixture core connected with the given report.
fn set_report(session: &mut SessionManager, report: MoonStreamerReport) {
    let data = session.store.core_mut(CORE).unwrap();
    data.status = ConnStatus::Ready;
    data.moon_streamer = report;
}

/// Breakage: without the shared stamp the block's refresh and the background tick would each ask
/// on every 100 ms coordinator tick, flooding the core with requests.
#[test]
fn a_refresh_waits_out_its_interval() {
    let mut session = fixture(false, "");
    set_report(&mut session, full(true, true));
    assert!(session.refresh_moon_streamer(CORE, 100_000, VIEW_REFRESH_MS));
    assert!(!session.refresh_moon_streamer(CORE, 101_000, VIEW_REFRESH_MS));
    assert!(session.refresh_moon_streamer(CORE, 103_000, VIEW_REFRESH_MS));
}

/// Breakage: polling a core with both switches off asks for counters that cannot move, once per
/// core per interval, across the whole fleet.
#[test]
fn the_background_tick_skips_a_core_that_does_not_use_the_streamer() {
    let mut session = fixture(false, "");
    set_report(&mut session, full(false, true));
    session.tick_moon_streamer(100_000);
    assert_eq!(session.store.core(CORE).unwrap().moon_streamer_polled_ms, 0);

    set_report(&mut session, full(true, true));
    session.tick_moon_streamer(100_000);
    assert_eq!(
        session.store.core(CORE).unwrap().moon_streamer_polled_ms,
        100_000
    );
}

/// Breakage: a switch-only (N1) core given a distribution request, or a core that forbids changes
/// given any change, would be sent a request it drops or refuses.
#[test]
fn requests_the_core_cannot_act_on_are_refused() {
    let mut session = fixture(false, "");
    set_report(&mut session, MoonStreamerReport::Switch(false));
    assert!(
        session
            .moon_streamer(CORE, MoonStreamerCmd::SetReceive(true))
            .is_ok()
    );
    assert!(
        session
            .moon_streamer(CORE, MoonStreamerCmd::SetDistribution(true))
            .is_err()
    );

    set_report(&mut session, full(false, false));
    assert!(
        session
            .moon_streamer(CORE, MoonStreamerCmd::Refresh)
            .is_ok()
    );
    assert!(
        session
            .moon_streamer(CORE, MoonStreamerCmd::SetReceive(true))
            .is_err()
    );

    set_report(&mut session, full(false, true));
    let unspecified = MoonStreamerSource::Custom(Ipv4Addr::UNSPECIFIED);
    assert!(
        session
            .moon_streamer(CORE, MoonStreamerCmd::SetSource(unspecified))
            .is_err()
    );
}
