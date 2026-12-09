//! Unit tests for the optional Updates header facts.

use std::collections::HashSet;

use moon_core::feed::{CoreTestBuild, CoreTestBuildStatus, CoreTestBuildVersion};

use super::{
    LatestFacts, TestAvailability, TestBuildModel, TestCore, TestDisabled, fold_test_builds,
    latest_facts, release_line,
};

/// A publisher result with one retained build, independently of the check's current status.
fn discovery(status: CoreTestBuildStatus, suffix: &str) -> CoreTestBuild {
    discovery_at(status, 774, suffix)
}

/// A publisher result at a chosen numeric version and suffix.
fn discovery_at(status: CoreTestBuildStatus, version: u32, suffix: &str) -> CoreTestBuild {
    CoreTestBuild {
        status,
        latest: Some(CoreTestBuildVersion {
            version,
            suffix: suffix.to_string(),
            display: format!("{}.{} {suffix}", version / 100, version % 100),
            install_name: format!("MoonBot-{suffix}"),
        }),
        error: "publisher unavailable".to_string(),
    }
}

/// A visible core carrying one discovery result and a chosen lane state.
fn core<'a>(
    id: u64,
    version: Option<u32>,
    suffix: Option<&'a str>,
    discovered: Option<&'a CoreTestBuild>,
    availability: TestAvailability,
) -> TestCore<'a> {
    TestCore {
        id,
        version,
        suffix,
        discovery: discovered,
        availability,
    }
}

/// The release line must use each core's OWN prepared package, not another core's or a global
/// release assumption. Dropping the own-newer comparison would advertise old and unknown packages.
#[test]
fn release_line_requires_own_prepared_newer_and_counts_only_the_highest() {
    let line = release_line([
        (Some(771), None),
        (Some(772), Some(0)),
        (Some(772), Some(771)),
        (Some(772), Some(773)),
        (Some(771), Some(774)),
        (Some(773), Some(774)),
        (None, Some(775)),
    ])
    .expect("two cores prepared 7.74");
    assert_eq!(line.version, 774);
    assert_eq!(line.downloaded, 2);
    assert_eq!(
        release_line([(Some(774), Some(774)), (Some(774), None)]),
        None
    );
}

/// A build nobody can take has no row, while a failed check keeps its previous offer and no error
/// row. Keying rows by install name also folds two cores advertising the same build into one.
#[test]
fn test_lines_include_only_offerable_distinct_builds() {
    let n8 = discovery(CoreTestBuildStatus::Ready, "N8");
    let n7 = discovery(CoreTestBuildStatus::Failed, "N7");
    let cores = [
        core(
            1,
            Some(774),
            Some("N8"),
            Some(&n8),
            TestAvailability::Available,
        ),
        core(2, Some(775), None, Some(&n8), TestAvailability::Available),
        core(3, None, None, Some(&n8), TestAvailability::Available),
        core(4, Some(773), None, Some(&n8), TestAvailability::Available),
        core(5, Some(773), None, Some(&n8), TestAvailability::Offline),
        core(
            6,
            Some(774),
            Some(""),
            Some(&n7),
            TestAvailability::Updating,
        ),
    ];
    let builds = fold_test_builds(&cores);
    assert_eq!(builds.len(), 2);
    assert_eq!(builds[0].install_name, "MoonBot-N8");
    assert_eq!(builds[0].offered.len(), 2);
    assert_eq!(builds[0].available.as_ref(), &[4]);
    assert_eq!(builds[1].install_name, "MoonBot-N7");
    assert_eq!(builds[1].offered, [(6, TestAvailability::Updating)]);
}

/// Install names omit the numeric version, so 7.73 N8 and 7.74 N8 must remain separate rows and
/// scopes. Folding by `MoonBot-N8` alone would show one version and install the other on its cores.
#[test]
fn same_install_name_at_different_versions_keeps_distinct_rows() {
    let old = discovery_at(CoreTestBuildStatus::Ready, 773, "N8");
    let new = discovery_at(CoreTestBuildStatus::Ready, 774, "N8");
    let cores = [
        core(1, Some(772), None, Some(&old), TestAvailability::Available),
        core(2, Some(772), None, Some(&new), TestAvailability::Available),
    ];
    let builds = fold_test_builds(&cores);
    assert_eq!(builds.len(), 2);
    assert_eq!(builds[0].version, 773);
    assert_eq!(builds[0].offered, [(1, TestAvailability::Available)]);
    assert_eq!(builds[1].version, 774);
    assert_eq!(builds[1].offered, [(2, TestAvailability::Available)]);
}

/// A hand-built offer keeps the selection tests independent of publisher folding.
fn offer(availabilities: &[(u64, TestAvailability)]) -> TestBuildModel {
    let offered = availabilities.to_vec();
    let available = offered
        .iter()
        .filter_map(|(id, availability)| {
            (*availability == TestAvailability::Available).then_some(*id)
        })
        .collect::<Vec<_>>()
        .into();
    TestBuildModel {
        version: 774,
        suffix: "N8".to_string(),
        display: "7.74 N8".to_string(),
        install_name: "MoonBot-N8".to_string(),
        offered,
        available,
    }
}

/// The count and dialog scope must be the same offered + free + selected cores. Counting all
/// offered cores would send the dialog to cores that are offline or already updating.
#[test]
fn install_count_and_scope_honour_lane_availability_and_selection() {
    let builds = [offer(&[
        (1, TestAvailability::Available),
        (2, TestAvailability::Offline),
        (3, TestAvailability::Updating),
        (4, TestAvailability::Available),
    ])];
    let facts = latest_facts(None, &builds, &HashSet::new());
    assert_eq!(facts.tests[0].cores.as_ref(), &[1, 4]);
    assert_eq!(facts.tests[0].disabled, None);

    let facts = latest_facts(None, &builds, &HashSet::from([2, 3, 4, 99]));
    assert_eq!(facts.tests[0].cores.as_ref(), &[4]);
    assert_eq!(facts.tests[0].disabled, None);
}

/// Zero-count rows stay visible and explain why no install can open: updating, offline, and not
/// selected are different remedies and must not collapse into one generic disabled tooltip.
#[test]
fn zero_count_rows_carry_their_disabled_reason() {
    let updating = [offer(&[(1, TestAvailability::Updating)])];
    let offline = [offer(&[(1, TestAvailability::Offline)])];
    let available = [offer(&[(1, TestAvailability::Available)])];
    assert_eq!(
        latest_facts(None, &updating, &HashSet::new()).tests[0].disabled,
        Some(TestDisabled::Updating)
    );
    assert_eq!(
        latest_facts(None, &offline, &HashSet::new()).tests[0].disabled,
        Some(TestDisabled::Offline)
    );
    assert_eq!(
        latest_facts(None, &available, &HashSet::from([99])).tests[0].disabled,
        Some(TestDisabled::NotSelected)
    );
}

/// No newer prepared release and no offerable test build means the caller draws no header at all.
#[test]
fn no_source_produces_no_header_facts() {
    assert_eq!(
        latest_facts(None, &[], &HashSet::new()),
        LatestFacts::default()
    );
}
