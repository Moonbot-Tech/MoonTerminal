//! Progress of an addressed core update (MoonBot 7.73 N6+), the rule that picks that path, and
//! the same build rule for the process restart request (7.73 N10+).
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

/// The 7.73 version and the letter of its test series, where both addressed requests appeared.
const SERIES_VERSION: u32 = 773;
const SERIES_LETTER: char = 'N';
/// First 7.73 test build that answers an addressed update: N6.
const ADDRESSED_SERIES_FIRST: u32 = 6;
/// First 7.73 test build that restarts its own process on request: N10.
const RESTART_SERIES_FIRST: u32 = 10;
/// First 7.73 test build that switches its extreme RAM savings (Compact) mode on request: N7.
const EXTREME_MEMORY_SERIES_FIRST: u32 = 7;
/// First 7.73 test build that serves a strategy's saved edit history: N11.
const STRATEGY_HISTORY_SERIES_FIRST: u32 = 11;
/// First 7.73 test build that moves one position's stop-loss alone and confirms it: N11.
const STOP_LOSS_SERIES_FIRST: u32 = 11;
/// First 7.73 test build that serves a closed trade's saved chart by `ReportUID`: N12.
const REPORT_CHART_SERIES_FIRST: u32 = 12;
/// First 7.73 test build that refuses a Hyperliquid deployer switch while it still holds orders
/// or a position on the current deployer: N13 (MoonBot core commit c96a094, after N12).
const DEX_SWITCH_SERIES_FIRST: u32 = 13;
/// First build that hands over its whole strategy list on request: test build L7 of 7.72. Another
/// version and another letter than the N series above.
const STRATEGIES_SNAPSHOT_FIRST: (u32, char, u32) = (772, 'L', 7);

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
    series_build_at_least(version, suffix, ADDRESSED_SERIES_FIRST)
}

/// Whether this core build restarts its own process on request (moonproto
/// `settings().request_core_restart()`, MoonBot 7.73 N10, Windows and Linux systemd).
///
/// The same build rule as [`addressed_update_supported`], one series step later. An older core
/// decodes the request as a bare UI command no handler takes, so the press would do nothing and
/// the row would wait for a restart that never comes; the button is therefore offered only where
/// the build proves the request is understood.
///
/// Args:
///     version: `ServerInfo::server_version`, `773` for 7.73.
///     suffix: `ServerInfo::version_suffix`, `Some("N10")` for a test build.
///
/// Returns:
///     `true` for 7.73 N10 and later, and for any version after 7.73.
pub fn core_restart_supported(version: Option<u32>, suffix: Option<&str>) -> bool {
    series_build_at_least(version, suffix, RESTART_SERIES_FIRST)
}

/// Whether this core build takes a request to switch its extreme RAM savings (Compact) mode
/// (moonproto `settings().set_extreme_memory_mode()`, MoonBot 7.73 N7).
///
/// The same build rule as [`core_restart_supported`]. An older core drops the request without an
/// answer, so the switch is offered only where the build proves it is understood. Taking it does
/// not mean the core can act on it: only a Linux core running as a systemd service saves the mode
/// and restarts, and any other core answers with a refusal the terminal shows.
///
/// Args:
///     version: `ServerInfo::server_version`, `773` for 7.73.
///     suffix: `ServerInfo::version_suffix`, `Some("N7")` for a test build.
///
/// Returns:
///     `true` for 7.73 N7 and later, and for any version after 7.73.
pub fn core_extreme_memory_supported(version: Option<u32>, suffix: Option<&str>) -> bool {
    series_build_at_least(version, suffix, EXTREME_MEMORY_SERIES_FIRST)
}

/// Whether this core build serves a closed trade's saved chart (moonproto
/// `reports().request_chart()`, MoonBot 7.73 N12).
///
/// The same build rule as [`core_restart_supported`]. An older core stays silent on the request,
/// and moonproto turns that silence into a timeout only after its pending window, so a trade
/// window would spend that window captioned as asking for nothing; the request is therefore sent
/// only where the build proves it is understood.
///
/// Args:
///     version: `ServerInfo::server_version`, `773` for 7.73.
///     suffix: `ServerInfo::version_suffix`, `Some("N12")` for a test build.
///
/// Returns:
///     `true` for 7.73 N12 and later, and for any version after 7.73.
pub fn report_chart_supported(version: Option<u32>, suffix: Option<&str>) -> bool {
    series_build_at_least(version, suffix, REPORT_CHART_SERIES_FIRST)
}

/// Whether this core build serves a strategy's saved edit history (moonproto
/// `strategies().request_history()`, MoonBot 7.73 N11).
///
/// The same build rule and the same reason as [`report_chart_supported`]: an older core stays
/// silent, and the request would only wait out moonproto's pending window.
///
/// Args:
///     version: `ServerInfo::server_version`, `773` for 7.73.
///     suffix: `ServerInfo::version_suffix`, `Some("N11")` for a test build.
///
/// Returns:
///     `true` for 7.73 N11 and later, and for any version after 7.73.
pub fn strategy_history_supported(version: Option<u32>, suffix: Option<&str>) -> bool {
    series_build_at_least(version, suffix, STRATEGY_HISTORY_SERIES_FIRST)
}

/// Whether this core build moves one position's stop-loss alone and confirms it (moonproto
/// `orders().set_stop_loss()`, MoonBot 7.73 N11).
///
/// The same build rule as [`core_restart_supported`]. An older core drops the request, so the stop
/// would stay where it was while the trader reads an unknown outcome; such a core keeps the whole
/// stop-settings write, which it does act on.
///
/// Args:
///     version: `ServerInfo::server_version`, `773` for 7.73.
///     suffix: `ServerInfo::version_suffix`, `Some("N11")` for a test build.
///
/// Returns:
///     `true` for 7.73 N11 and later, and for any version after 7.73.
pub fn stop_loss_confirm_supported(version: Option<u32>, suffix: Option<&str>) -> bool {
    series_build_at_least(version, suffix, STOP_LOSS_SERIES_FIRST)
}

/// Whether this core build may be offered a Hyperliquid deployer switch (moonproto
/// `settings().switch_dex()`, MoonBot 7.73 N13).
///
/// Every MoonBot that speaks MoonProto takes the command, but only N13 and later refuse it while
/// orders or a position remain on the current deployer. An older core switches regardless and
/// leaves that position on a deployer no strategy watches any more, so the terminal offers the
/// switch only where the build proves the core guards it.
///
/// Args:
///     version: `ServerInfo::server_version`, `773` for 7.73.
///     suffix: `ServerInfo::version_suffix`, `Some("N13")` for a test build.
///
/// Returns:
///     `true` for 7.73 N13 and later, and for any version after 7.73.
pub fn dex_switch_supported(version: Option<u32>, suffix: Option<&str>) -> bool {
    series_build_at_least(version, suffix, DEX_SWITCH_SERIES_FIRST)
}

/// Whether this core build answers a request for its complete strategy list (moonproto
/// `strategies().request_snapshot()`, MoonBot 7.72 L7).
///
/// This gate is a safety, not a convenience: some older Linux builds CRASH on an Engine request
/// they do not know, so the request is never sent to find out. A build this rule does not
/// recognise counts as unsupported.
///
/// Args:
///     version: `ServerInfo::server_version`, `772` for 7.72.
///     suffix: `ServerInfo::version_suffix`, `Some("L7")` for a test build.
///
/// Returns:
///     `true` for 7.72 L7 and later, and for any version after 7.72.
pub fn strategies_snapshot_supported(version: Option<u32>, suffix: Option<&str>) -> bool {
    build_at_least(version, suffix, STRATEGIES_SNAPSHOT_FIRST)
}

/// Whether the reported build is 7.73 test build `first` or newer, or any version after 7.73.
///
/// The 7.73 release (`Some("")`), a missing letter and another letter all predate the N series
/// and answer `false`: the only builds of 7.73 that carry the addressed requests are its N tests.
fn series_build_at_least(version: Option<u32>, suffix: Option<&str>, first: u32) -> bool {
    build_at_least(version, suffix, (SERIES_VERSION, SERIES_LETTER, first))
}

/// Whether the reported build is the named test build of its version or newer, or any later
/// version.
///
/// Args:
///     version: `ServerInfo::server_version`.
///     suffix: `ServerInfo::version_suffix`.
///     first: The first build that qualifies: version, series letter and number in the series.
fn build_at_least(
    version: Option<u32>,
    suffix: Option<&str>,
    (first_version, letter, first): (u32, char, u32),
) -> bool {
    let Some(version) = version else {
        return false;
    };
    if version > first_version {
        return true;
    }
    if version < first_version {
        return false;
    }
    let Some(suffix) = suffix.map(str::trim) else {
        return false;
    };
    let mut chars = suffix.chars();
    let letter_matches = chars
        .next()
        .is_some_and(|c| c.eq_ignore_ascii_case(&letter));
    letter_matches
        && chars
            .as_str()
            .parse::<u32>()
            .is_ok_and(|number| number >= first)
}

#[cfg(test)]
mod tests;
