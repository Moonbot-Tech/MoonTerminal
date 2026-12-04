//! Ubuntu maintenance of the VPS a Linux core runs on, as the core reports it.
//!
//! The core keeps the host's package-check result and any running maintenance in one revisioned
//! state, and MoonProto retains the newest revision per host (`settings().linux_update`). The
//! operation is HOST-WIDE: several cores on one VPS share one `host_id` and one maintenance run,
//! so a surface draws it per server, not per core.
//!
//! The phase strings and the button rules mirror what the core itself offers: "update" only while
//! nothing runs and the check found packages, "cancel" only during preparation. Installation can
//! restart the cores and reboot the VPS, so nothing past preparation can be stopped.

/// Where the host's maintenance stands, decoded from the core's `phase` string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinuxUpdatePhase {
    /// Nothing runs.
    Idle,
    /// New entries are held and entry orders are being cancelled before installation.
    Preparing,
    /// A cancel was accepted during preparation and is being unwound.
    Cancelling,
    /// Ubuntu packages are being installed.
    Installing,
    /// The VPS is rebooting.
    Rebooting,
    /// The cores are being restarted and checked after installation.
    Restoring,
    /// Installation failed; the core holds entries until it is resolved.
    Failed,
    /// The last maintenance finished and the cores are ready.
    Done,
    /// The core could not set up or read the host's update state at all.
    SetupFailed,
    /// A phase newer than this build, kept verbatim.
    Other(String),
}

impl LinuxUpdatePhase {
    /// Decode the core's phase string; an unknown one is kept rather than guessed.
    pub fn parse(raw: &str) -> Self {
        match raw {
            "" | "idle" => Self::Idle,
            "preparing" => Self::Preparing,
            "cancelling" => Self::Cancelling,
            "installing" => Self::Installing,
            "rebooting" => Self::Rebooting,
            "restoring" => Self::Restoring,
            "failed" => Self::Failed,
            "done" => Self::Done,
            "setup_failed" => Self::SetupFailed,
            other => Self::Other(other.to_string()),
        }
    }

    /// Whether maintenance is under way: entries are held on every core of the host.
    pub fn is_running(&self) -> bool {
        matches!(
            self,
            Self::Preparing
                | Self::Cancelling
                | Self::Installing
                | Self::Rebooting
                | Self::Restoring
                | Self::Failed
        )
    }
}

/// How urgent the available packages are, as the core classified them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinuxUpdateSeverity {
    /// At least one security-critical package.
    Critical,
    /// Packages are available, none of them critical.
    Noncritical,
    /// Packages are available, but their severity could not be determined.
    Unknown,
    /// Nothing to classify.
    None,
}

impl LinuxUpdateSeverity {
    /// Decode the core's severity string; anything unrecognised reads as unknown.
    pub fn parse(raw: &str) -> Self {
        match raw {
            "critical" => Self::Critical,
            "noncritical" => Self::Noncritical,
            "none" | "" => Self::None,
            _ => Self::Unknown,
        }
    }
}

/// One line of the maintenance journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinuxUpdateEvent {
    /// When it happened, unix seconds.
    pub utc: i64,
    /// What happened, in English as the core's helper writes it.
    pub text: String,
}

/// What a button may ask the core to do with the host's maintenance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinuxUpdateAction {
    /// Start maintenance: hold entries, cancel entry orders, install, restart as needed.
    Start,
    /// Cancel maintenance that is still preparing.
    Cancel,
}

/// The host's update status and maintenance, one revision of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinuxUpdateState {
    /// Identity of the VPS. Cores sharing it share one maintenance run.
    pub host_id: String,
    /// The VPS's display name.
    pub host: String,
    /// Revision of this state. A Start or Cancel carries the revision the user saw, and the core
    /// refuses one made against an older state.
    pub revision: i64,
    /// Where maintenance stands.
    pub phase: LinuxUpdatePhase,
    /// Packages the last check found, or `None` before the first check finished.
    pub available: Option<u32>,
    /// How urgent those packages are.
    pub severity: LinuxUpdateSeverity,
    /// When the last check ran, unix seconds, or `None` when it never ran.
    pub checked_utc: Option<i64>,
    /// Why the last package check is incomplete, empty when it is not. Shown beside an older
    /// saved result rather than replacing it.
    pub check_error: String,
    /// Why the severity could not be determined, empty when it could.
    pub severity_error: String,
    /// The current step in the helper's words, e.g. "Waiting for entry cancellations: X".
    pub detail: String,
    /// Names of the cores this maintenance covers.
    pub cores: Vec<String>,
    /// Installation progress in per cent, as the core sends it; empty outside installation.
    pub progress_percent: String,
    /// Installation progress message; empty outside installation.
    pub progress_message: String,
    /// The maintenance journal, oldest first.
    pub events: Vec<LinuxUpdateEvent>,
}

impl LinuxUpdateState {
    /// The one action a surface may offer now, mirroring the core's own rule: cancel while
    /// preparing, start while idle or done and the check found packages, nothing otherwise.
    pub fn offered_action(&self) -> Option<LinuxUpdateAction> {
        match self.phase {
            LinuxUpdatePhase::Preparing => Some(LinuxUpdateAction::Cancel),
            LinuxUpdatePhase::Idle | LinuxUpdatePhase::Done
                if self.available.is_some_and(|n| n > 0) =>
            {
                Some(LinuxUpdateAction::Start)
            }
            _ => None,
        }
    }

    /// Whether this state is a fault worth listing among the core's problems: an incomplete
    /// check, an unknown severity, a failed installation, or a host that cannot be checked.
    pub fn is_problem(&self) -> bool {
        !self.check_error.is_empty()
            || !self.severity_error.is_empty()
            || matches!(
                self.phase,
                LinuxUpdatePhase::Failed | LinuxUpdatePhase::SetupFailed
            )
    }
}

/// Problem kind the core's own problem list reserves for Ubuntu maintenance.
///
/// MoonBot raises this kind on the client side from the same state; a row built from it keeps the
/// same identity so the "seen" marks of the Problems badge cannot collide with another kind.
pub const LINUX_UPDATE_PROBLEM_KIND: u8 = 31;

#[cfg(test)]
mod tests;
