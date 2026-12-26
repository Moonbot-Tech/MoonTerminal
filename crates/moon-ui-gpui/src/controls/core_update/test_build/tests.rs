use moon_core::feed::{CoreTestBuild, CoreTestBuildStatus, CoreTestBuildVersion};

use super::{ScopeCore, TestBuildNote, TestBuildOffer};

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

fn offered(suffix: &str) -> CoreTestBuildVersion {
    build(CoreTestBuildStatus::Ready, Some(suffix), "")
        .latest
        .unwrap()
}

/// Fold cores given as (discovery, version, letter), connected and numbered from 1 in order.
fn fold_offer<'a>(
    cores: impl IntoIterator<Item = (Option<&'a CoreTestBuild>, Option<u32>, Option<&'a str>)>,
) -> TestBuildOffer {
    super::fold_offer(
        (1..)
            .zip(cores)
            .map(|(id, (build, version, suffix))| ScopeCore {
                id,
                can_check: build.is_some_and(|build| build.status != CoreTestBuildStatus::Checking),
                build,
                version,
                suffix,
            }),
    )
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
    assert_eq!(release.note, None);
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
    assert_eq!(
        offer.note,
        Some(TestBuildNote::Failed("HTTP 503".to_string()))
    );
    assert_eq!(offer.builds, vec![offered("N8")]);
}

#[test]
fn a_failure_wins_over_nothing_new_from_another_core() {
    let failed = build(CoreTestBuildStatus::Failed, None, "HTTP 503");
    let none = build(CoreTestBuildStatus::Ready, None, "");
    let offer = fold_offer([
        (Some(&none), Some(772), Some("")),
        (Some(&failed), Some(772), Some("")),
    ]);
    assert_eq!(
        offer.note,
        Some(TestBuildNote::Failed("HTTP 503".to_string()))
    );
}

#[test]
fn no_test_build_published_says_nothing_new() {
    let none = build(CoreTestBuildStatus::Ready, None, "");
    let offer = fold_offer([
        (Some(&none), Some(772), Some("")),
        (None, Some(772), Some("")),
    ]);
    assert!(offer.builds.is_empty());
    assert_eq!(offer.note, Some(TestBuildNote::NoneNew));
}

#[test]
fn every_core_already_on_the_latest_says_nothing_new() {
    let n8 = build(CoreTestBuildStatus::Ready, Some("N8"), "");
    let offer = fold_offer([
        (Some(&n8), Some(773), Some("N8")),
        (Some(&n8), Some(774), Some("")),
    ]);
    assert_eq!(offer.note, Some(TestBuildNote::NoneNew));
}

#[test]
fn an_unknown_version_beside_an_advertised_build_claims_nothing() {
    let n8 = build(CoreTestBuildStatus::Ready, Some("N8"), "");
    let offer = fold_offer([(Some(&n8), None, None)]);
    assert_eq!(offer.note, None);
}

#[test]
fn nothing_reported_or_not_checked_yet_draws_no_note() {
    let unknown = build(CoreTestBuildStatus::Unknown, None, "");
    assert_eq!(fold_offer([(None, Some(772), Some(""))]).note, None);
    assert_eq!(
        fold_offer([(Some(&unknown), Some(772), Some(""))]).note,
        None
    );
}

#[test]
fn checking_is_reported_only_while_nothing_is_offered() {
    let checking = build(CoreTestBuildStatus::Checking, None, "");
    let none = build(CoreTestBuildStatus::Ready, None, "");
    let n8 = build(CoreTestBuildStatus::Ready, Some("N8"), "");
    assert_eq!(
        fold_offer([
            (Some(&checking), Some(772), Some("")),
            (Some(&none), Some(772), Some(""))
        ])
        .note,
        Some(TestBuildNote::Checking)
    );
    let mixed = fold_offer([
        (Some(&checking), Some(772), Some("")),
        (Some(&n8), Some(772), Some("")),
    ]);
    assert_eq!(mixed.note, None);
}

/// Breakage: offering the check only beside a build or a note leaves a capable core that has
/// nothing to show yet with no way to be asked; asking a core that reports no discovery sends a
/// request its build does not know.
#[test]
fn the_check_asks_every_core_that_reports_and_no_other() {
    let unknown = build(CoreTestBuildStatus::Unknown, None, "");
    let failed = build(CoreTestBuildStatus::Failed, None, "HTTP 503");
    let offer = fold_offer([
        (Some(&unknown), Some(773), Some("N8")),
        (None, Some(772), Some("")),
        (Some(&failed), Some(773), Some("N9")),
    ]);
    assert_eq!(offer.check, vec![1, 3]);
    assert!(!offer.checking);

    let old = fold_offer([(None, Some(772), Some(""))]);
    assert!(old.check.is_empty() && !old.checking);
}

/// Breakage: a second press while the only core is checking would queue the same check again;
/// dropping the button instead would move the field's row under the pointer.
#[test]
fn a_running_check_leaves_nobody_to_ask_but_keeps_the_button() {
    let checking = build(CoreTestBuildStatus::Checking, Some("N8"), "");
    let ready = build(CoreTestBuildStatus::Ready, Some("N8"), "");
    let alone = fold_offer([(Some(&checking), Some(772), Some(""))]);
    assert!(alone.check.is_empty() && alone.checking);
    let mixed = fold_offer([
        (Some(&checking), Some(772), Some("")),
        (Some(&ready), Some(772), Some("")),
    ]);
    assert_eq!(mixed.check, vec![2]);
}

#[test]
fn one_install_name_shows_the_newest_offered_version_in_either_order() {
    let older = build(CoreTestBuildStatus::Ready, Some("N8"), "");
    let mut newer = older.clone();
    let n8 = newer.latest.as_mut().unwrap();
    n8.version = 774;
    n8.display = "7.74 N8".into();
    let other = build(CoreTestBuildStatus::Ready, Some("A1"), "");
    for pair in [[&older, &newer], [&newer, &older]] {
        let offer = fold_offer(
            pair.into_iter()
                .chain([&other])
                .map(|build| (Some(build), Some(772), Some(""))),
        );
        assert_eq!(offer.builds.len(), 2);
        assert_eq!(offer.builds[0].display, "7.74 N8");
        assert_eq!(offer.builds[0].install_name, "MoonBot-N8");
        assert_eq!(offer.builds[1].install_name, "MoonBot-A1");
    }
}
