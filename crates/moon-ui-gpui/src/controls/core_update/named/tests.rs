//! Tests for the build field's target reading.
//!
//! Explicit imports: `super::*` re-exports `gpui::*`, whose `test` shadows the attribute.

use super::typed_target;
use moon_core::feed::UpdateTarget;

/// `typed_target` must send a typed release number as a release and every test-build form as a
/// named build: `7.74` sent as a build name is the 404 a whole fleet sat on.
#[test]
fn a_typed_number_is_a_release_and_a_name_is_a_build() {
    assert_eq!(
        typed_target("7.74"),
        Some(UpdateTarget::ReleaseVersion(774))
    );
    assert_eq!(
        typed_target(" v7.85 "),
        Some(UpdateTarget::ReleaseVersion(785))
    );
    assert_eq!(
        typed_target("MoonBot-N8"),
        Some(UpdateTarget::Named("MoonBot-N8".to_string()))
    );
    assert_eq!(
        typed_target("InstallTestVersion MoonBot-N8 ALL"),
        Some(UpdateTarget::Named("MoonBot-N8".to_string()))
    );
    assert_eq!(
        typed_target("N8"),
        Some(UpdateTarget::Named("N8".to_string()))
    );
    assert_eq!(typed_target("   "), None);
}
