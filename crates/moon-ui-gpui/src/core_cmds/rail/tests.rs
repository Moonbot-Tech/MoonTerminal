//! Server state and the core's command wrapper must prevent unsafe navigation actions.

use super::available;
use crate::backend::core_cmds::MenuForm;
use moon_remote::core_cmds::Cmd;

/// A core without its wrapper, or one not located yet, must never offer configuration mutations;
/// a core with it offers them whoever installed it.
#[test]
fn wrapper_and_service_state_gate_commands() {
    let settings = [
        Cmd::SwitchExchange,
        Cmd::ApiKeys,
        Cmd::ConnectionKey,
        Cmd::MoonProtoAddress,
        Cmd::UpdateCore,
    ];
    for form in [MenuForm::NoWrapper, MenuForm::Checking] {
        for cmd in settings {
            assert!(!available(form, None, cmd));
        }
        for cmd in [Cmd::Status, Cmd::RetryLogin] {
            assert_eq!(available(form, None, cmd), form == MenuForm::Checking);
            assert!(available(MenuForm::Managed, None, cmd));
        }
        for cmd in [
            Cmd::Log,
            Cmd::Restart,
            Cmd::Stop,
            Cmd::Start,
            // Bound through the core's systemd unit: a core without its wrapper can be bound too.
            Cmd::Egress,
        ] {
            assert!(available(form, None, cmd));
            assert!(!available(MenuForm::NoLogin, None, cmd));
        }
    }
    for cmd in settings {
        assert!(available(MenuForm::Managed, None, cmd));
    }
    assert!(!available(MenuForm::Managed, Some(true), Cmd::Start));
    assert!(available(MenuForm::Managed, Some(false), Cmd::Start));
    for cmd in [Cmd::Stop, Cmd::Restart] {
        assert!(!available(MenuForm::Managed, Some(false), cmd));
        assert!(available(MenuForm::Managed, Some(true), cmd));
    }
}
