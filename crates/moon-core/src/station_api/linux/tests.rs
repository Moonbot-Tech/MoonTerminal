use super::*;

/// What the helper's `status` prints for a station that found updates: the Linux lines among the
/// helper's own, which must be skipped.
const STATUS: &str = "active=active\n\
bin=0123\n\
linux_update=yes\n\
linux.owner=station\n\
linux.revision=17\n\
linux.phase=idle\n\
linux.count=7\n\
linux.critical=2\n\
linux.checked=1765400000\n\
linux.check_error=\n\
linux.detail=\n\
linux.boot=\n\
linux.since=0\n\
linux.auto_day=\n\
linux.auto=no\n\
linux.hour=3\n\
linux.reboot=no\n\
linux.zone=UTC +0000\n\
linux.event=1765390000 install terminal\n\
linux.event=1765390100 failed E: Could not get lock /var/lib/dpkg/lock-frontend\n\
linux.event=1765400000 checked 7 2\n";

/// The terminal reads every field the helper prints; a key read into the wrong field (or
/// dropped) shows the user another server's state.
#[test]
fn reads_the_helpers_status() {
    let state = LinuxUpdate::parse(STATUS).expect("the status names an owner");
    assert_eq!(state.owner, LinuxOwner::Station);
    assert_eq!(state.revision, 17);
    assert_eq!(state.phase, LinuxPhase::Idle);
    assert_eq!(state.count, Some(7));
    assert_eq!(state.critical, 2);
    assert_eq!(state.checked, Some(1_765_400_000));
    assert!(!state.auto);
    assert_eq!(state.hour, 3);
    assert_eq!(state.zone, "UTC +0000");
    assert_eq!(
        state.events,
        vec![
            LinuxEvent {
                at: 1_765_390_000,
                kind: LinuxEventKind::Install(LinuxRequester::Terminal),
                detail: String::new(),
            },
            LinuxEvent {
                at: 1_765_390_100,
                kind: LinuxEventKind::Failed,
                detail: "E: Could not get lock /var/lib/dpkg/lock-frontend".into(),
            },
            LinuxEvent {
                at: 1_765_400_000,
                kind: LinuxEventKind::Checked {
                    count: 7,
                    critical: 2
                },
                detail: String::new(),
            },
        ]
    );
}

/// A helper older than the Linux commands prints no owner: the terminal must say "update the
/// helper", not show an unchecked server as one with nothing to install.
#[test]
fn an_older_helper_has_no_state() {
    assert_eq!(LinuxUpdate::parse("active=active\nbin=0123\n"), None);
}

/// Before the first check the helper prints `count=-1` and `checked=0`: that is "not checked
/// yet", never "0 updates, checked in 1970".
#[test]
fn an_unchecked_server_has_no_count() {
    let state = LinuxUpdate::parse("linux.owner=station\nlinux.count=-1\nlinux.checked=0\n")
        .expect("owner");
    assert_eq!(state.count, None);
    assert_eq!(state.checked, None);
    assert!(!state.startable());
}

/// An absent switch is on at 04: the helper's own default, so the terminal shows what the server
/// will actually do tonight.
#[test]
fn the_switch_defaults_to_on_at_four() {
    let state = LinuxUpdate::parse("linux.owner=station\nlinux.hour=25\n").expect("owner");
    assert!(state.auto);
    assert_eq!(state.hour, 4);
}

/// The button follows the helper's own refusal rule (`linux_start`): offered only for the
/// station's packages, with nothing under way and something to install or a reboot to make.
#[test]
fn update_is_offered_only_where_the_helper_would_start_it() {
    let base = LinuxUpdate::parse(STATUS).expect("owner");
    assert!(base.startable());
    let busy = LinuxUpdate {
        phase: LinuxPhase::Installing,
        ..base.clone()
    };
    assert!(!busy.startable());
    let rebooting = LinuxUpdate {
        phase: LinuxPhase::Rebooting,
        ..base.clone()
    };
    assert!(!rebooting.startable());
    let nothing = LinuxUpdate {
        count: Some(0),
        ..base.clone()
    };
    assert!(!nothing.startable());
    let reboot_only = LinuxUpdate {
        count: Some(0),
        reboot: true,
        ..base.clone()
    };
    assert!(reboot_only.startable());
    let moonbot = LinuxUpdate {
        owner: LinuxOwner::Moonbot,
        ..base
    };
    assert!(!moonbot.startable());
}

/// A MoonBot core's maintenance owns the packages: the helper prints only the owner, and the
/// state must say so rather than fail to parse.
#[test]
fn a_moonbot_server_is_read_as_such() {
    let state = LinuxUpdate::parse("linux.owner=moonbot\n").expect("owner");
    assert_eq!(state.owner, LinuxOwner::Moonbot);
    assert_eq!(state.count, None);
}
