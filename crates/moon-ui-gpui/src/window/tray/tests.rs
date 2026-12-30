//! When the close leaves the terminal in the tray, and how the menu names what it does.

use moon_core::local_core::State;

use super::{menu_id, parse, runs_on};
use crate::backend::local_core::LocalAct;

/// Silent teardown must not be recorded as the trader closing a preset window.
#[test]
fn tray_reopens_the_preset_with_the_new_group_shell() {
    use crate::shell::presets::tests::windows;
    windows::run(
        concat!(
            module_path!(),
            "::tray_reopens_the_preset_with_the_new_group_shell"
        ),
        |t| {
            let old = windows::before_rebuild(t);
            t.cx.update(|app| {
                app.set_global(super::Tray::default());
                super::hide(&t.backend, app);
            });
            t.cx.run_until_parked();
            t.cx.update(|app| {
                assert!(app.windows().is_empty());
                super::show(&t.backend, app);
            });
            windows::after_rebuild(t, old);
        },
    );
}

/// Catches the close hiding the terminal with nothing left to watch, or quitting over a core that
/// runs on unseen. A core counts unless it is being stopped or removed, or the system said it is
/// stopped while nothing was being done with it.
#[test]
fn the_tray_takes_over_only_for_a_core_that_is_up() {
    let stopped = Ok(State::Stopped);
    let running = Ok(State::Listening);
    let silent = Ok(State::NotListening);
    let unknown = Err("out of reach".to_owned());

    assert!(runs_on([(None, Some(&running))]));
    assert!(runs_on([(None, Some(&silent))]));
    assert!(runs_on([(None, Some(&unknown))]));
    assert!(runs_on([(None, None)]));
    assert!(runs_on([(None, Some(&stopped)), (None, Some(&running))]));
    // Being started: up before the system says so.
    assert!(runs_on([(Some(LocalAct::Start), Some(&stopped))]));

    assert!(!runs_on([(None, Some(&stopped))]));
    // Being stopped: down before the system says so.
    assert!(!runs_on([(Some(LocalAct::Stop), Some(&running))]));
    assert!(!runs_on([(Some(LocalAct::Remove), None)]));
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
