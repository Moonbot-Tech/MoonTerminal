use super::*;

/// Only a confirmed Compact core with a listed catalog narrows. A full core, a core whose mode is
/// unknown (an older build never reports it), and a Compact core whose list has not arrived yet
/// all keep the provider's catalog — refusing them would block orders the core can take.
#[test]
fn only_a_listed_compact_core_narrows_its_providers_catalog() {
    assert!(narrows(Some(true), 400));
    assert!(!narrows(Some(true), 0), "list not arrived yet");
    assert!(!narrows(Some(false), 400), "a full core");
    assert!(
        !narrows(None, 400),
        "mode unknown: an older build is a full core"
    );
}
