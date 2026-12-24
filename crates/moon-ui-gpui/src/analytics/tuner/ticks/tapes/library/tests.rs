use super::{EngineState, Trouble};

/// Every state but "ready" has a sentence; a button stands where a press can move it on, and
/// none where pressing again would end the same.
#[test]
fn a_state_that_holds_the_page_back_says_why() {
    crate::test_locale::warm();
    let states = [
        (EngineState::Opening, false),
        (EngineState::NotInstalled, true),
        (EngineState::Downloading(40), false),
        (EngineState::Failed(Trouble::Network), true),
        (EngineState::Failed(Trouble::Damaged), true),
        (EngineState::Failed(Trouble::Unsupported), false),
    ];
    for (state, pressable) in states {
        assert!(state.sentence().is_some_and(|text| !text.is_empty()));
        assert_eq!(state.action().is_some(), pressable, "{state:?}");
    }
    assert_eq!(EngineState::Ready.sentence(), None);
}
