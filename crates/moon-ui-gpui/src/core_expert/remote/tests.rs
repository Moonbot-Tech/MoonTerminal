use moon_core::feed::{CoreTelegramState, TelegramCmd};

use super::{RemoteBlock, RemoteInvalid, bot_request, name_edited, name_refill};

/// An empty token box keeps the saved token; it must never reach the core as `Some("")`, which
/// moonproto documents as "clear the token".
///
/// Mutation: send the box's text as typed. Saving the own-bot switch with an untouched box would
/// then wipe the trader's token.
#[test]
fn an_empty_token_box_keeps_the_saved_token() {
    assert_eq!(
        bot_request(true, "  ", true),
        Ok(TelegramCmd::SetOutgoingBot {
            own_bot: true,
            token: None,
        })
    );
    assert_eq!(
        bot_request(true, " 123:abc ", false),
        Ok(TelegramCmd::SetOutgoingBot {
            own_bot: true,
            token: Some("123:abc".to_string()),
        })
    );
}

/// Switching the own bot on with no token anywhere is refused before the send.
///
/// Mutation: drop the check. The core would then route every report through a bot it cannot log in
/// as, and the trader learns it only when the channel stays silent.
#[test]
fn an_own_bot_without_any_token_is_refused() {
    assert_eq!(
        bot_request(true, "", false),
        Err(RemoteInvalid::OwnBotNeedsToken)
    );
    // Switching back to the shared bot needs no token.
    assert!(bot_request(false, "", false).is_ok());
}

/// The switch shows the trader's choice until it is saved, and the core's otherwise.
#[test]
fn the_switch_shows_the_pending_choice_over_the_core() {
    let snapshot = CoreTelegramState {
        own_bot: true,
        ..Default::default()
    };
    let mut block = RemoteBlock::default();
    assert!(block.own_bot_shown(Some(&snapshot)));
    block.own_bot = Some(false);
    assert!(!block.own_bot_shown(Some(&snapshot)));
    assert!(!block.own_bot_shown(None));
}

/// The name box follows the core until the trader types, and takes the core's own spelling once a
/// save was confirmed.
///
/// Mutation: refill whenever the box differs from the core. Every push from the core — a PIN, a
/// channel — would then wipe a name being typed.
#[test]
fn the_name_box_follows_the_core_but_keeps_an_unsaved_edit() {
    // Untouched: takes the name, and follows a change made elsewhere.
    assert_eq!(name_refill(None, "", Some("Desk")), Some("Desk".into()));
    assert_eq!(
        name_refill(Some("Desk"), "Desk", Some("Main")),
        Some("Main".into())
    );
    // Being edited, emptied included: left alone.
    assert_eq!(name_refill(Some("Desk"), "Desk_1", Some("Main")), None);
    assert_eq!(name_refill(Some("Desk"), "", Some("Desk")), None);
    assert!(name_edited(Some("Desk"), "", Some("Desk")));
    // Saved (`None`): the core rewrote the underscore, and the box says so.
    assert_eq!(
        name_refill(None, "Desk_1", Some("Desk-1")),
        Some("Desk-1".into())
    );
    // The core came to hold the typed name by itself: nothing is unsaved any more.
    assert!(!name_edited(Some("Desk"), "Main", Some("Main")));
}

/// A core reporting no name empties the box of another core's name, but a snapshot dropped on a
/// reconnect does not touch what is in it.
///
/// Mutation: treat a missing name as an empty one. A short reconnect would then erase the edit.
#[test]
fn a_missing_name_empties_only_a_box_that_owes_a_value() {
    assert_eq!(name_refill(None, "Desk", None), Some(String::new()));
    assert_eq!(name_refill(Some("Desk"), "Desk", None), None);
    assert_eq!(name_refill(Some("Desk"), "Desk_1", None), None);
}
