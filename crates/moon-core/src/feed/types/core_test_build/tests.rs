use super::*;

fn n8() -> CoreTestBuildVersion {
    CoreTestBuildVersion {
        version: 773,
        suffix: "N8".to_string(),
        display: "7.73 N8".to_string(),
        install_name: "MoonBot-N8".to_string(),
    }
}

#[test]
fn a_core_already_on_the_build_is_not_offered_it() {
    assert!(!n8().offered_to(Some(773), Some("N8")));
    assert!(!n8().offered_to(Some(773), Some(" n8 ")));
}

#[test]
fn a_release_another_letter_or_an_older_version_is_offered_it() {
    assert!(n8().offered_to(Some(773), Some("")));
    assert!(n8().offered_to(Some(773), Some("N7")));
    assert!(n8().offered_to(Some(773), None));
    assert!(n8().offered_to(Some(772), Some("N8")));
}

#[test]
fn a_newer_core_or_one_with_no_known_version_is_not_offered_it() {
    assert!(!n8().offered_to(Some(774), Some("")));
    assert!(!n8().offered_to(None, Some("")));
    assert!(!n8().offered_to(None, None));
}
