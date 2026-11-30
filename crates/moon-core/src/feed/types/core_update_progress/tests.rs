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
