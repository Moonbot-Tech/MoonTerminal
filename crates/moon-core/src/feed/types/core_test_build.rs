//! The latest test build a core reports for its own platform (MoonBot 7.73 N8+).
//!
//! The core checks its publisher at startup and hourly and keeps the result; moonproto delivers it
//! as `settings().test_update` with `SettingsEvent::TestUpdateChanged`. Discovery never installs
//! anything: the terminal only offers the advertised build's name, and installing it stays the
//! ordinary named update.

/// Where the core's last test-build check stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoreTestBuildStatus {
    /// The core has not checked yet.
    Unknown,
    /// A check is running; [`CoreTestBuild::latest`] keeps the previous result meanwhile.
    Checking,
    /// The last check succeeded; [`CoreTestBuild::latest`] `None` means no test build is
    /// published for this core's platform.
    Ready,
    /// The last check failed; [`CoreTestBuild::error`] carries the core's text. This is never
    /// "no test build": the previous [`CoreTestBuild::latest`] is retained.
    Failed,
}

/// One published test build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreTestBuildVersion {
    /// Version multiplied by 100: 773 for 7.73.
    pub version: u32,
    /// The test letter and number, such as `N8`.
    pub suffix: String,
    /// What a button shows, as moonproto spells it: `7.73 N8`.
    pub display: String,
    /// The exact name a named update installs, as moonproto spells it: `MoonBot-N8`.
    pub install_name: String,
}

impl CoreTestBuildVersion {
    /// Whether this build is worth offering to a core that reports the given build.
    ///
    /// The advertised build is the latest PUBLISHED one, not a promise that it is newer than the
    /// connected core (moonproto `docs/ui.md`, "Latest test build"), so the core's own build has
    /// to be compared first. Not offered:
    /// - when the core's version is unknown -- the store drops it on every departure from Ready,
    ///   and without it nothing can be compared;
    /// - to a core on a higher version number, which the publisher has not caught up with yet:
    ///   the button would downgrade it;
    /// - to a core already on this very build, which needs no reinstalling.
    ///
    /// A release of the same version reports an empty letter, so it is a different build and is
    /// offered. Letters within one version are not ordered: only the number is.
    ///
    /// Args:
    ///     version: The core's reported version, multiplied by 100, when it reported one.
    ///     suffix: The core's reported build letter, when it reported one.
    ///
    /// Returns:
    ///     `true` when the core can take this build.
    pub fn offered_to(&self, version: Option<u32>, suffix: Option<&str>) -> bool {
        let Some(version) = version else {
            return false;
        };
        if version > self.version {
            return false;
        }
        let same_letter = suffix.is_some_and(|s| s.trim().eq_ignore_ascii_case(&self.suffix));
        !(version == self.version && same_letter)
    }
}

/// The core's retained test-build discovery state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreTestBuild {
    pub status: CoreTestBuildStatus,
    /// The last successfully discovered build, kept while checking and after a failed check.
    pub latest: Option<CoreTestBuildVersion>,
    /// The core's reason for [`CoreTestBuildStatus::Failed`]; empty otherwise.
    pub error: String,
}

#[cfg(test)]
mod tests;
