//! Pins for the Control section's screens that need no live session.

use moon_core::session::CoreRunState;
use moon_core::telegram::menu_action::{ControlAction, ControlSwitch, ControlTarget, MenuAction};

use super::{confirm, state_marks, strategies_summary, valid_coin};

/// The checkbox count is never shown as "running": a N12 core's running count rides beside it,
/// and a core that reported none gets the checkbox count alone.
///
/// Mutation: count `checked` as running, or print the running line for an unreported core with
/// a zero — both tell the owner that strategies run when nothing says so. Oracle: the English
/// strings written out by hand.
#[test]
fn strategy_count_keeps_selected_apart_from_running() {
    let _locale = crate::test_locale::force("en");
    assert_eq!(
        strategies_summary(5, Some(2), 12),
        "Checked: 5 of 12, running on the core: 2. Tap a strategy to check or uncheck it."
    );
    assert_eq!(
        strategies_summary(5, None, 12),
        "Checked: 5 of 12. Tap a strategy to check or uncheck it."
    );
}

fn action_of(button: &moon_core::telegram::api::InlineKeyboardButton) -> Option<MenuAction> {
    button
        .callback_data
        .as_deref()
        .and_then(MenuAction::parse_callback)
}

/// A dangerous command must not run on the first press: its confirmation sends the SAME action
/// confirmed, and the way back leads to its card, not to the command.
#[test]
fn a_confirmation_sends_the_same_action_confirmed() {
    let _locale = crate::test_locale::force("en");
    let ask = ControlAction::Run {
        target: ControlTarget::All,
        switch: ControlSwitch::Trading,
        on: false,
        confirmed: false,
    };
    let (_, lines, rows) = confirm("stop?".into(), ask, ControlAction::All);
    assert_eq!(lines, vec!["stop?".to_string()]);
    assert_eq!(
        action_of(&rows[0][0]),
        Some(MenuAction::Control(ControlAction::Run {
            target: ControlTarget::All,
            switch: ControlSwitch::Trading,
            on: false,
            confirmed: true,
        }))
    );
    assert_eq!(
        action_of(&rows[0][1]),
        Some(MenuAction::Control(ControlAction::All))
    );
    let (_, _, rows) = confirm(
        "cancel?".into(),
        ControlAction::CancelAll {
            core: 7,
            confirmed: false,
        },
        ControlAction::Core(7),
    );
    assert_eq!(
        action_of(&rows[0][0]),
        Some(MenuAction::Control(ControlAction::CancelAll {
            core: 7,
            confirmed: true
        }))
    );
}

/// The list shows link and trading at a glance; an unknown trading state is not drawn as paused.
#[test]
fn state_marks_tell_link_and_trading() {
    let mut state = CoreRunState {
        online: true,
        trading: Some(true),
        ..CoreRunState::default()
    };
    assert_eq!(state_marks(&state), "\u{1f7e2}\u{25b6}\u{fe0f}");
    state.online = false;
    state.trading = None;
    assert_eq!(state_marks(&state), "\u{1f534}\u{2754}");
}

/// The answer to "which coin" is written into the core's list as one token: a comma or a space
/// would smuggle several coins (or a broken entry) in at once.
#[test]
fn a_coin_answer_is_one_token() {
    assert!(valid_coin("ADA"));
    assert!(valid_coin("1kBONKPERP"));
    assert!(valid_coin("BTC_RP"));
    assert!(!valid_coin(""));
    assert!(!valid_coin("ADA,BTC"));
    assert!(!valid_coin("ADA BTC"));
    assert!(!valid_coin(&"A".repeat(31)));
}

/// A command is redrawn as the screen it answered with; a press that only shows a screen is not
/// redrawn at all.
#[test]
fn a_command_is_redrawn_as_the_screen_it_answered_with() {
    use super::redrawn_as;
    let run = |target| ControlAction::Run {
        target,
        switch: ControlSwitch::AutoDetect,
        on: true,
        confirmed: false,
    };
    assert_eq!(
        redrawn_as(run(ControlTarget::Core(4))),
        Some(ControlAction::Core(4))
    );
    assert_eq!(
        redrawn_as(run(ControlTarget::All)),
        Some(ControlAction::All)
    );
    assert_eq!(
        redrawn_as(ControlAction::StrategyToggle {
            core: 4,
            id: 9,
            on: false,
            page: 2
        }),
        Some(ControlAction::Strategies { core: 4, page: 2 })
    );
    assert_eq!(
        redrawn_as(ControlAction::CancelAll {
            core: 4,
            confirmed: true
        }),
        Some(ControlAction::Core(4))
    );
    assert_eq!(redrawn_as(ControlAction::Core(4)), None);
    assert_eq!(
        redrawn_as(ControlAction::Strategies { core: 4, page: 0 }),
        None
    );
}
