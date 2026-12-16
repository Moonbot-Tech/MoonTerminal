//! When the AI application's turn comes.

use super::{Core, install};
use crate::backend::core_new::NewPhase;

/// An application is never connected for a core that has not come, and an install the user can try
/// again keeps its wish.
#[test]
fn an_application_waits_for_the_core_and_goes_with_it() {
    let stuck = NewPhase::Stuck {
        status: None,
        error: None,
    };
    let failed = NewPhase::Failed {
        reason: String::new(),
    };
    assert_eq!(install(&failed, true, true), Core::Coming);
    assert_eq!(install(&failed, false, true), Core::Gone);
    for local in [true, false] {
        for coming in [&NewPhase::Installing, &stuck, &NewPhase::Unreachable] {
            assert_eq!(install(coming, local, true), Core::Coming, "{coming:?}");
        }
        assert_eq!(install(&NewPhase::Removed, local, true), Core::Gone);
        let here = Core::Here { demo: true };
        assert_eq!(install(&NewPhase::Done, local, true), here);
    }
}
