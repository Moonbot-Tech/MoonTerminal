//! When the close leaves the terminal in the tray, and how the menu names what it does.

use moon_core::local_core::State;

use super::{menu_id, parse, runs_on};
use crate::backend::local_core::LocalAct;

/// Catches the close hiding the terminal with nothing left to watch, or quitting over a core that
/// runs on unseen. A core that lives on counts unless it is being stopped or removed, or the system
/// said it is stopped while nothing was being done with it; one that stops with the terminal never
/// counts, whatever it does.
#[test]
fn the_tray_takes_over_only_for_a_core_that_lives_on_and_is_up() {
    let stopped = Ok(State::Stopped);
    let running = Ok(State::Listening);
    let silent = Ok(State::NotListening);
    let unknown = Err("out of reach".to_owned());

    assert!(runs_on([(true, None, Some(&running))]));
    assert!(runs_on([(true, None, Some(&silent))]));
    assert!(runs_on([(true, None, Some(&unknown))]));
    assert!(runs_on([(true, None, None)]));
    assert!(runs_on([
        (true, None, Some(&stopped)),
        (true, None, Some(&running))
    ]));
    // Being started: up before the system says so.
    assert!(runs_on([(true, Some(LocalAct::Start), Some(&stopped))]));

    assert!(!runs_on([(true, None, Some(&stopped))]));
    // Being stopped: down before the system says so.
    assert!(!runs_on([(true, Some(LocalAct::Stop), Some(&running))]));
    assert!(!runs_on([(true, Some(LocalAct::Remove), None)]));
    assert!(!runs_on([
        (false, None, Some(&running)),
        (false, None, None)
    ]));
    assert!(!runs_on(std::iter::empty()));
}

/// Catches a menu line that does something other than it says: each start and stop line must
/// come back as the same act on the same row, and nothing else may parse as one.
#[test]
fn a_menu_line_comes_back_as_its_act_and_row() {
    for (act, uid) in [(LocalAct::Start, 7_u64), (LocalAct::Stop, u64::MAX)] {
        assert_eq!(parse(&menu_id(act, uid)), Some((act, uid)));
    }
    for other in ["open", "quit", "state:7", "start:", "stop:x", "restart:7"] {
        assert_eq!(parse(other), None, "{other}");
    }
}
