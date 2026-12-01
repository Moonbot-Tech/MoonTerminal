use moon_core::feed::{CoreTestBuild, CoreTestBuildStatus, CoreTestBuildVersion};

use super::{OfferedBuild, fold_offer};

fn build(status: CoreTestBuildStatus, suffix: Option<&str>, error: &str) -> CoreTestBuild {
    CoreTestBuild {
        status,
        latest: suffix.map(|suffix| CoreTestBuildVersion {
            version: 773,
            suffix: suffix.to_string(),
            display: format!("7.73 {suffix}"),
            install_name: format!("MoonBot-{suffix}"),
        }),
        error: error.to_string(),
    }
}

fn offered(suffix: &str) -> OfferedBuild {
    OfferedBuild {
        display: format!("7.73 {suffix}"),
        install_name: format!("MoonBot-{suffix}"),
    }
}

#[test]
fn a_core_already_on_the_build_is_not_offered_it_but_a_release_core_is() {
    let n8 = build(CoreTestBuildStatus::Ready, Some("N8"), "");
    let on_it = fold_offer([(Some(&n8), Some(773), Some("N8"))]);
    assert!(on_it.builds.is_empty());
    let release = fold_offer([
        (Some(&n8), Some(773), Some("N8")),
        (Some(&n8), Some(773), Some("")),
    ]);
    assert_eq!(release.builds, vec![offered("N8")]);
}

#[test]
fn a_core_with_no_known_version_or_a_newer_one_offers_nothing() {
    let n8 = build(CoreTestBuildStatus::Ready, Some("N8"), "");
    let offer = fold_offer([(Some(&n8), None, None), (Some(&n8), Some(774), Some(""))]);
    assert!(offer.builds.is_empty());
}

#[test]
fn one_button_per_distinct_build_in_scope_order() {
    let n8 = build(CoreTestBuildStatus::Ready, Some("N8"), "");
    let n7 = build(CoreTestBuildStatus::Ready, Some("N7"), "");
    let offer = fold_offer([
        (Some(&n8), Some(772), Some("")),
        (Some(&n7), Some(772), Some("")),
        (Some(&n8), Some(772), Some("")),
    ]);
    assert_eq!(offer.builds, vec![offered("N8"), offered("N7")]);
}

#[test]
fn a_failed_check_is_reported_and_keeps_its_earlier_build() {
    let failed = build(CoreTestBuildStatus::Failed, Some("N8"), " HTTP 503 ");
    let offer = fold_offer([(Some(&failed), Some(772), Some(""))]);
    assert_eq!(offer.failed.as_deref(), Some("HTTP 503"));
    assert_eq!(offer.builds, vec![offered("N8")]);
    assert!(!offer.checking);
}

#[test]
fn no_test_build_published_is_neither_a_failure_nor_a_check() {
    let none = build(CoreTestBuildStatus::Ready, None, "");
    let offer = fold_offer([
        (Some(&none), Some(772), Some("")),
        (None, Some(772), Some("")),
    ]);
    assert!(offer.builds.is_empty() && offer.failed.is_none() && !offer.checking);
}

#[test]
fn checking_is_reported_only_while_nothing_is_offered() {
    let checking = build(CoreTestBuildStatus::Checking, None, "");
    let n8 = build(CoreTestBuildStatus::Ready, Some("N8"), "");
    assert!(fold_offer([(Some(&checking), Some(772), Some(""))]).checking);
    let mixed = fold_offer([
        (Some(&checking), Some(772), Some("")),
        (Some(&n8), Some(772), Some("")),
    ]);
    assert!(!mixed.checking);
}
