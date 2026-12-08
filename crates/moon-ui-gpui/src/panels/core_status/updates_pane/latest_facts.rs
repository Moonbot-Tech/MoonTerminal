//! GPUI-free facts for the release and test-build lines above Updates.
//!
//! Release discovery is fleet-wide. Test builds are folded from the panel's visible cores once
//! per snapshot; only the selection-dependent install scope is resolved again for a render.

use std::borrow::Cow;
use std::collections::HashSet;
use std::rc::Rc;

use moon_core::feed::CoreTestBuild;
use moon_core::session::CoreId;

/// The highest release downloaded by a core that is running something older.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::panels::core_status) struct ReleaseLine {
    /// MoonBot build number in the wire's `version * 100` form.
    pub(in crate::panels::core_status) version: u32,
    /// Cores whose own prepared package is this release and is newer than their running build.
    pub(in crate::panels::core_status) downloaded: usize,
}

/// Whether a core that can take a test build is free to update now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::panels::core_status) enum TestAvailability {
    /// The ordinary fleet lane/offer gate accepts the core.
    Available,
    /// A non-terminal update phase already owns the core.
    Updating,
    /// The core is offline, not ready, or has no usable update lane.
    Offline,
}

/// One visible core's test-build discovery and update availability.
pub(in crate::panels::core_status) struct TestCore<'a> {
    /// Stable core identity.
    pub(in crate::panels::core_status) id: CoreId,
    /// Build the core runs, or `None` when unknown.
    pub(in crate::panels::core_status) version: Option<u32>,
    /// Letter of the running build.
    pub(in crate::panels::core_status) suffix: Option<&'a str>,
    /// Retained publisher check, including a previous build kept by a failed check.
    pub(in crate::panels::core_status) discovery: Option<&'a CoreTestBuild>,
    /// Result of the same lane/offer gate the fleet update plan uses.
    pub(in crate::panels::core_status) availability: TestAvailability,
}

/// One distinct advertised build and every visible core it fits.
#[derive(Debug, Clone)]
pub(in crate::panels::core_status) struct TestBuildModel {
    /// Numeric build version, kept because install names contain only the suffix.
    pub(in crate::panels::core_status) version: u32,
    /// Test suffix, also part of the build's identity.
    pub(in crate::panels::core_status) suffix: String,
    /// Build text supplied by MoonProto, such as `7.74 N8`.
    pub(in crate::panels::core_status) display: String,
    /// Install name supplied by MoonProto, such as `MoonBot-N8`.
    pub(in crate::panels::core_status) install_name: String,
    /// Offered visible cores in panel order, with their current lane availability.
    pub(in crate::panels::core_status) offered: Vec<(CoreId, TestAvailability)>,
    /// Offered cores that are free now, precomputed for the no-selection case.
    pub(in crate::panels::core_status) available: Rc<[CoreId]>,
}

/// Why a visible test-build line has no cores its button can command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::panels::core_status) enum TestDisabled {
    /// Every suitable selected core already has an update in flight.
    Updating,
    /// Every suitable selected core is unavailable.
    Offline,
    /// The selection contains no core this build fits.
    NotSelected,
}

/// One test-build row and the exact scope its install button opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::panels::core_status) struct TestBuildLine {
    /// Numeric build version, used to revalidate exactly this advertised build.
    pub(in crate::panels::core_status) version: u32,
    /// Test suffix, used with the version and install name.
    pub(in crate::panels::core_status) suffix: String,
    /// Build text to paint.
    pub(in crate::panels::core_status) display: String,
    /// Name to prefill in the existing named-update dialog.
    pub(in crate::panels::core_status) install_name: String,
    /// Offered, selected, currently free cores in panel order.
    pub(in crate::panels::core_status) cores: Rc<[CoreId]>,
    /// Why `cores` is empty, or `None` when the button is enabled.
    pub(in crate::panels::core_status) disabled: Option<TestDisabled>,
}

/// Everything the optional Updates header draws.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::panels::core_status) struct LatestFacts {
    /// Release line, absent when no core reports a newer prepared package of its own.
    pub(in crate::panels::core_status) release: Option<ReleaseLine>,
    /// One line per distinct test build at least one visible core can take.
    pub(in crate::panels::core_status) tests: Vec<TestBuildLine>,
}

/// Fold prepared packages into the single release line.
///
/// `Some(0)` and `None` are unknown, a package only counts against its own core's running build,
/// and only cores meeting that same rule at the highest version contribute to the count.
///
/// Args:
///     cores: Per-core `(running build, prepared release)` pairs from the whole fleet.
///
/// Returns:
///     The highest qualifying release and its downloaded-core count.
pub(in crate::panels::core_status) fn release_line(
    cores: impl IntoIterator<Item = (Option<u32>, Option<u32>)>,
) -> Option<ReleaseLine> {
    let mut newest: Option<(u32, usize)> = None;
    for (running, prepared) in cores {
        let Some(prepared) = prepared
            .filter(|prepared| *prepared > 0 && running.is_some_and(|running| *prepared > running))
        else {
            continue;
        };
        match &mut newest {
            Some((version, count)) if *version == prepared => *count += 1,
            Some((version, count)) if *version < prepared => {
                *version = prepared;
                *count = 1;
            }
            Some(_) => {}
            None => newest = Some((prepared, 1)),
        }
    }
    newest.map(|(version, downloaded)| ReleaseLine {
        version,
        downloaded,
    })
}

/// Fold visible cores into one offer per distinct installable test build.
///
/// The retained `latest` is read regardless of check status, so a failed refresh keeps showing its
/// previous result without adding an error line. A core already on the build, on a higher build, or
/// with an unknown version offers nothing through `CoreTestBuildVersion::offered_to`.
///
/// Args:
///     cores: Visible cores in panel order.
///
/// Returns:
///     Distinct build offers in first-seen order, with their available-core scopes.
pub(in crate::panels::core_status) fn fold_test_builds(
    cores: &[TestCore<'_>],
) -> Vec<TestBuildModel> {
    let mut builds: Vec<TestBuildModel> = Vec::new();
    for core in cores {
        let Some(latest) = core.discovery.and_then(|build| build.latest.as_ref()) else {
            continue;
        };
        if !latest.offered_to(core.version, core.suffix) {
            continue;
        }
        let position = builds
            .iter()
            .position(|build| {
                build.version == latest.version
                    && build.suffix == latest.suffix
                    && build.install_name == latest.install_name
            })
            .unwrap_or_else(|| {
                builds.push(TestBuildModel {
                    version: latest.version,
                    suffix: latest.suffix.clone(),
                    display: latest.display.clone(),
                    install_name: latest.install_name.clone(),
                    offered: Vec::new(),
                    available: Rc::from([]),
                });
                builds.len() - 1
            });
        builds[position].offered.push((core.id, core.availability));
    }
    for build in &mut builds {
        build.available = build
            .offered
            .iter()
            .filter_map(|(id, availability)| {
                (*availability == TestAvailability::Available).then_some(*id)
            })
            .collect::<Vec<_>>()
            .into();
    }
    builds
}

/// Resolve the header's test rows for the current core-row selection.
///
/// With no selection this reuses each offer's precomputed available scope. With a selection it
/// walks only the offered cores, preserving panel order; cores outside the visible offer can never
/// enter the dialog. A zero-count row stays visible and carries the reason its button is disabled.
///
/// Args:
///     release: Fleet release line, already folded.
///     builds: Visible test-build offers, already folded.
///     selected: Selected core ids; empty means the whole visible scope.
///
/// Returns:
///     The complete optional header model.
pub(in crate::panels::core_status) fn latest_facts(
    release: Option<ReleaseLine>,
    builds: &[TestBuildModel],
    selected: &HashSet<CoreId>,
) -> LatestFacts {
    let selecting = !selected.is_empty();
    let tests = builds
        .iter()
        .map(|build| {
            let offered: Cow<'_, [(CoreId, TestAvailability)]> = if selecting {
                Cow::Owned(
                    build
                        .offered
                        .iter()
                        .copied()
                        .filter(|(id, _)| selected.contains(id))
                        .collect(),
                )
            } else {
                Cow::Borrowed(&build.offered)
            };
            let cores: Rc<[CoreId]> = if selecting {
                offered
                    .iter()
                    .filter_map(|(id, availability)| {
                        (*availability == TestAvailability::Available).then_some(*id)
                    })
                    .collect::<Vec<_>>()
                    .into()
            } else {
                build.available.clone()
            };
            let disabled = if !cores.is_empty() {
                None
            } else if selecting && offered.is_empty() {
                Some(TestDisabled::NotSelected)
            } else if offered
                .iter()
                .any(|(_, availability)| *availability == TestAvailability::Updating)
            {
                Some(TestDisabled::Updating)
            } else {
                Some(TestDisabled::Offline)
            };
            TestBuildLine {
                version: build.version,
                suffix: build.suffix.clone(),
                display: build.display.clone(),
                install_name: build.install_name.clone(),
                cores,
                disabled,
            }
        })
        .collect();
    LatestFacts { release, tests }
}

#[cfg(test)]
mod tests;
