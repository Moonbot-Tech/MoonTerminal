//! What the card of a core on this computer offers, and what its questions name.

use moon_core::local_core::State;

use super::{LocalCard, NAMED_COINS, held_text};
use crate::backend::local_core::{Exposure, LocalAct};

/// A card that saw the core in `state`.
fn card(state: Result<State, String>, busy: Option<LocalAct>) -> LocalCard {
    LocalCard {
        seen: Some(state),
        busy,
        stops: false,
    }
}

/// A core that runs but does not answer still has to be stoppable; one out of reach, or one that
/// something is being done with, is offered nothing.
#[test]
fn the_card_offers_what_can_be_done_now() {
    assert_eq!(
        card(Ok(State::Stopped), None).offers(),
        Some(LocalAct::Start)
    );
    for running in [State::Listening, State::NotListening] {
        assert_eq!(card(Ok(running), None).offers(), Some(LocalAct::Stop));
    }
    assert_eq!(card(Err("out of reach".into()), None).offers(), None);
    assert_eq!(
        card(Ok(State::Listening), Some(LocalAct::Stop)).offers(),
        None
    );
}

/// Nothing held adds nothing to the question; a long list is cut, and its count is not.
#[test]
fn a_question_names_a_few_coins_and_counts_all() {
    let _locale = crate::test_locale::force("en");
    let held = |positions: Vec<String>, orders| held_text(Some(Exposure { positions, orders }));
    assert!(held(Vec::new(), 0).is_empty());

    let coins: Vec<String> = (0..NAMED_COINS + 2).map(|n| format!("COIN{n}")).collect();
    let lines = held(coins, 3);
    assert_eq!(lines.len(), 2);
    assert!(lines[0].contains("7") && lines[0].contains("COIN4…"));
    assert!(!lines[0].contains("COIN5"));
    assert!(lines[1].contains('3'));
    // A core the terminal is not connected to is never said to hold nothing.
    assert_eq!(held_text(None).len(), 1);
}
