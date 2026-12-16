//! The order of a switch: the station has to confirm before the terminal's side changes.

use moon_core::station_api::mcp::{AdminRequest, AdminState, GrantInfo};

use super::{AiWay, Step, first, next};

/// A station whose AI access is set up, on or off, with one client connected or none.
fn station(enabled: bool, connected: bool) -> AdminState {
    AdminState {
        configured: true,
        enabled,
        grants: connected
            .then(|| GrantInfo {
                id: "g".into(),
                client_name: "Claude".into(),
                access: Vec::new(),
                created_ms: 0,
                last_access_ms: None,
                requested: None,
            })
            .into_iter()
            .collect(),
        ..AdminState::default()
    }
}

const OFF: AdminRequest = AdminRequest::SetEnabled { enabled: false };
const ON: AdminRequest = AdminRequest::SetEnabled { enabled: true };

/// Regression target: access opened on this computer while a client still reaches the station.
#[test]
fn this_computer_opens_only_after_the_station_closed() {
    let to = AiWay::Computer;
    assert_eq!(first(to, Some(&station(true, true))), OFF);
    assert_eq!(next(to, &OFF, &station(false, false)), Step::Finish);
    // Another page's job took the place of this one: the station is as it was.
    assert_eq!(next(to, &OFF, &station(true, true)), Step::GiveUp);
}

/// What was read when the page opened may be out of date: a station that looked closed is read
/// again, and closed if it is not.
#[test]
fn an_old_reading_is_never_enough() {
    let to = AiWay::Computer;
    assert_eq!(
        first(to, Some(&station(false, false))),
        AdminRequest::Status
    );
    assert_eq!(first(to, None), AdminRequest::Status);
    assert_eq!(
        next(to, &AdminRequest::Status, &station(true, true)),
        Step::Ask(OFF)
    );
}

/// A station where AI access was never set up refuses a change, so none is sent either way.
#[test]
fn a_station_without_ai_access_is_only_read() {
    let never = AdminState::default();
    for to in [AiWay::Computer, AiWay::Station] {
        assert_eq!(first(to, Some(&never)), AdminRequest::Status);
        assert_eq!(next(to, &AdminRequest::Status, &never), Step::Finish);
    }
}

/// Back to the station: it lets clients ask again before this computer closes.
#[test]
fn the_station_is_opened_before_this_computer_closes() {
    let to = AiWay::Station;
    assert_eq!(first(to, Some(&station(false, false))), ON);
    assert_eq!(next(to, &ON, &station(true, false)), Step::Finish);
    assert_eq!(next(to, &ON, &station(false, false)), Step::GiveUp);
}
