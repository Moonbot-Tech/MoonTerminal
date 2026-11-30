//! Progress of an addressed core update (MoonBot 7.73 N6+) and the rule that picks that path.
//!
//! An addressed update (`settings().request_core_update`) updates only the connected core and is
//! correlated by a request UID: the core answers the requester with `CoreUpdateResult.reply_to`
//! and keeps the current stage in its runtime state for every terminal. Older cores ignore that
//! request without a word, so the terminal sends it only where the build proves it acts on it, and
//! keeps the coordinated `request_release_update` / `request_version_update` everywhere else.

/// Stage of an addressed update, as the core reports it in its runtime state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoreUpdateStage {
    /// The core is downloading the requested package.
    Downloading,
    /// The package is on the VPS and the core is preparing to install it. A package already on
    /// the VPS skips straight here.
    Preparing,
    /// The core is shutting down to let the installer run.
    Closing,
    /// The update failed; [`CoreUpdateProgress::error`] carries the core's own text.
    Failed,
}

/// The core's retained progress of its latest addressed update.
///
/// One value per core process: a later request replaces it, and a restarted process starts
/// without one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreUpdateProgress {
    /// UID of the request this progress belongs to. It may be another terminal's request.
    pub request_uid: u64,
    pub stage: CoreUpdateStage,
    /// The core's reason for [`CoreUpdateStage::Failed`]; empty for every other stage.
    pub error: String,
}

/// The build that first answers an addressed update: MoonBot 7.73 N6.
const ADDRESSED_SERIES_VERSION: u32 = 773;
/// Letter of the 7.73 test series, and the first number in it that acts on the request.
const ADDRESSED_SERIES_LETTER: char = 'N';
const ADDRESSED_SERIES_FIRST: u32 = 6;

/// Whether this core build acts on an addressed update.
///
/// MoonProto offers no capability flag for it, and the runtime-state tail that carries the stage
/// appears only after the first addressed update, so the reported build is the only signal. Each
/// MoonBot version runs one lettered test series whose number only grows (7.71 R1..R3, 7.72
/// L2..L9, 7.73 N2..N6, read from this terminal's own update history), and its release reports an
/// empty letter. N6 is the first build of the 7.73 series that answers, and every later version
/// does. Anything this rule does not recognise falls back to the coordinated command, whose worst
/// case is an update without stages rather than a request the core drops.
///
/// Args:
///     version: `ServerInfo::server_version`, `773` for 7.73.
///     suffix: `ServerInfo::version_suffix`, `Some("N6")` for a test build, `Some("")` for a
///         release, `None` when the core reported no letter.
///
/// Returns:
///     `true` for 7.73 N6 and later, and for any version after 7.73.
pub fn addressed_update_supported(version: Option<u32>, suffix: Option<&str>) -> bool {
    let Some(version) = version else {
        return false;
    };
    if version > ADDRESSED_SERIES_VERSION {
        return true;
    }
    if version < ADDRESSED_SERIES_VERSION {
        return false;
    }
    let Some(suffix) = suffix.map(str::trim) else {
        return false;
    };
    let mut chars = suffix.chars();
    let letter_matches = chars
        .next()
        .is_some_and(|c| c.eq_ignore_ascii_case(&ADDRESSED_SERIES_LETTER));
    letter_matches
        && chars
            .as_str()
            .parse::<u32>()
            .is_ok_and(|number| number >= ADDRESSED_SERIES_FIRST)
}

#[cfg(test)]
mod tests;
