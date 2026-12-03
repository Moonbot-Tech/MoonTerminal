use super::*;

/// The N6 boundary inside the 7.73 series, the versions on either side, and the forms a core
/// reports without a usable letter.
#[test]
fn only_7_73_n6_and_later_versions_take_the_addressed_path() {
    assert!(addressed_update_supported(Some(773), Some("N6")));
    assert!(addressed_update_supported(Some(773), Some("n12")));
    assert!(addressed_update_supported(Some(774), Some("")));
    assert!(addressed_update_supported(Some(774), None));

    assert!(!addressed_update_supported(Some(773), Some("N5")));
    // The 7.73 release predates the N series that adds the request.
    assert!(!addressed_update_supported(Some(773), Some("")));
    assert!(!addressed_update_supported(Some(773), None));
    assert!(!addressed_update_supported(Some(773), Some("L9")));
    assert!(!addressed_update_supported(Some(773), Some("N")));
    assert!(!addressed_update_supported(Some(772), Some("N9")));
    assert!(!addressed_update_supported(None, Some("N6")));
}

/// The restart request starts four test builds later: N9 must not offer it, N10 and every later
/// version must.
#[test]
fn only_7_73_n10_and_later_versions_restart_on_request() {
    assert!(core_restart_supported(Some(773), Some("N10")));
    assert!(core_restart_supported(Some(773), Some("n11")));
    assert!(core_restart_supported(Some(774), None));

    assert!(!core_restart_supported(Some(773), Some("N9")));
    assert!(!core_restart_supported(Some(773), Some("N6")));
    assert!(!core_restart_supported(Some(773), Some("")));
    assert!(!core_restart_supported(Some(772), Some("N12")));
    assert!(!core_restart_supported(None, Some("N10")));
}

/// The Compact switch is taken from N7: N6 would drop it unanswered, N7 and every later version
/// take it.
#[test]
fn only_7_73_n7_and_later_versions_switch_compact_on_request() {
    assert!(core_extreme_memory_supported(Some(773), Some("N7")));
    assert!(core_extreme_memory_supported(Some(773), Some("N10")));
    assert!(core_extreme_memory_supported(Some(774), None));

    assert!(!core_extreme_memory_supported(Some(773), Some("N6")));
    assert!(!core_extreme_memory_supported(Some(773), Some("")));
    assert!(!core_extreme_memory_supported(Some(772), Some("N9")));
    assert!(!core_extreme_memory_supported(None, Some("N7")));
}
