use super::*;

/// The shape MoonBot's neighbouring line sets, with a reason after the requester's token.
#[test]
fn a_refusal_in_the_neighbouring_line_shape_yields_its_reason() {
    assert_eq!(
        rejection_reason("Srv: SwitchDex rejected from client [0A1B2C3D]: open orders on xyz"),
        Some("open orders on xyz".to_string())
    );
    assert_eq!(
        rejection_reason("SwitchDex REJECTED: position BTC open"),
        Some("position BTC open".to_string())
    );
}

/// A refusal with nothing after the word still reaches the user, as the line itself.
#[test]
fn a_bare_refusal_is_shown_as_the_line() {
    assert_eq!(
        rejection_reason("Srv: SwitchDex rejected"),
        Some("SwitchDex rejected".to_string())
    );
}

/// The accepted request's own log line, a longer identifier and a strategy name that merely
/// contains the letters must not read as a refusal: the store would toast one the core never gave.
#[test]
fn lines_that_only_mention_the_command_are_not_refusals() {
    assert_eq!(
        rejection_reason("Srv: SwitchDex from client [0A1B2C3D]: xyz (idx=2, current=0)"),
        None
    );
    assert_eq!(rejection_reason("TSwitchDexCommand rejected"), None);
    assert_eq!(rejection_reason("MySwitchDex rejected by filter"), None);
    assert_eq!(rejection_reason("SwitchDex rejectedness"), None);
    assert_eq!(rejection_reason("order rejected"), None);
}
