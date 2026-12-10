//! The station server's own Linux packages, as the station's root helper keeps them
//! (`moon-station-admin`'s `linux-*` commands): who installs them, what the last check found,
//! where an installation stands, the user's night switch and the journal of what happened.
//!
//! The helper prints the same `linux.<key>=<value>` lines in its `status` (the terminal reads
//! them over SSH) and in a copy in the station's data root (the station's bot reads that), so
//! both read one shape through [`LinuxUpdate::parse`]. A line this build does not know is
//! skipped: a newer helper may say more.

use serde::{Deserialize, Serialize};

/// The prefix of every line this module reads.
const PREFIX: &str = "linux.";

/// The hour the helper installs critical updates at when the user never chose one.
pub const DEFAULT_HOUR: u8 = 4;

/// Who installs the server's packages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinuxOwner {
    /// The station's helper: it checks, installs and reboots.
    Station,
    /// A MoonBot core on the same server runs its own Linux maintenance, which owns APT there;
    /// it is started from the core (the terminal's Core status), and the station installs
    /// nothing itself.
    Moonbot,
    /// No APT on the server (neither Debian nor Ubuntu), or an owner this build does not know.
    #[default]
    None,
}

/// Where the station's own installation stands.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinuxPhase {
    /// Nothing under way.
    #[default]
    Idle,
    /// Packages are being installed; the station keeps running.
    Installing,
    /// The server reboots for what was installed; the station is away until it is back.
    Rebooting,
    /// The last installation finished.
    Done,
    /// The last installation failed; [`LinuxUpdate::detail`] says why.
    Failed,
    /// A phase a newer helper names.
    Other(String),
}

impl LinuxPhase {
    /// The phase of a `phase` value.
    fn parse(value: &str) -> Self {
        match value {
            "idle" => Self::Idle,
            "installing" => Self::Installing,
            "rebooting" => Self::Rebooting,
            "done" => Self::Done,
            "failed" => Self::Failed,
            other => Self::Other(other.to_owned()),
        }
    }
}

/// Who asked for an installation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinuxRequester {
    /// The night switch, at the user's hour.
    Auto,
    /// The terminal's "Update Linux".
    Terminal,
    /// The station bot's "Update Linux".
    Bot,
}

/// What one journal line says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinuxEventKind {
    /// A check found a result other than the one before.
    Checked { count: u32, critical: u32 },
    /// A check failed; the event's detail says why.
    CheckFailed,
    /// An installation began.
    Install(LinuxRequester),
    /// The packages are installed: how many were set up.
    Installed(u32),
    /// The server reboots for them.
    Reboot,
    /// The server came back from that reboot.
    Rebooted,
    /// The installation finished without a reboot.
    Done,
    /// The installation failed; the event's detail says why.
    Failed,
    /// The user changed the night switch.
    Auto { on: bool, hour: u8 },
    /// A start from the bot was refused: `busy`, `stale`, `nothing` or `not-owner`.
    Refused(String),
    /// An event a newer helper names: its word.
    Other(String),
}

/// One journal line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinuxEvent {
    /// Unix seconds, server clock.
    pub at: i64,
    pub kind: LinuxEventKind,
    /// The helper's own words, English, for a failure; empty otherwise.
    pub detail: String,
}

impl LinuxEvent {
    /// The event of a journal line (`<unix time> <event> [detail]`); `None` for a line with no
    /// time.
    fn parse(line: &str) -> Option<Self> {
        let mut words = line.trim().splitn(3, ' ');
        let at = words.next()?.parse().ok()?;
        let code = words.next().unwrap_or_default();
        let rest = words.next().unwrap_or_default().trim();
        let mut args = rest.split_whitespace();
        let mut number = || args.next().and_then(|word| word.parse().ok());
        let kind = match code {
            "checked" => LinuxEventKind::Checked {
                count: number().unwrap_or(0),
                critical: number().unwrap_or(0),
            },
            "check_failed" => LinuxEventKind::CheckFailed,
            "install" => match rest {
                "auto" => LinuxEventKind::Install(LinuxRequester::Auto),
                "terminal" => LinuxEventKind::Install(LinuxRequester::Terminal),
                "bot" => LinuxEventKind::Install(LinuxRequester::Bot),
                other => LinuxEventKind::Other(format!("install {other}")),
            },
            "installed" => LinuxEventKind::Installed(number().unwrap_or(0)),
            "reboot" => LinuxEventKind::Reboot,
            "rebooted" => LinuxEventKind::Rebooted,
            "done" => LinuxEventKind::Done,
            "failed" => LinuxEventKind::Failed,
            "auto" => {
                let mut words = rest.split_whitespace();
                LinuxEventKind::Auto {
                    on: words.next() == Some("yes"),
                    hour: words
                        .next()
                        .and_then(|hour| hour.parse().ok())
                        .unwrap_or(DEFAULT_HOUR),
                }
            }
            "refused" => LinuxEventKind::Refused(rest.to_owned()),
            other => LinuxEventKind::Other(other.to_owned()),
        };
        // Only a failure carries words worth showing; the others' arguments are in `kind`.
        let detail = match kind {
            LinuxEventKind::CheckFailed | LinuxEventKind::Failed => rest.to_owned(),
            _ => String::new(),
        };
        Some(Self { at, kind, detail })
    }
}

/// The server's packages as the helper last told.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinuxUpdate {
    pub owner: LinuxOwner,
    /// Raised by every change of the state: an action is sent with the revision its user saw,
    /// and the helper refuses it once the state moved on.
    pub revision: u64,
    pub phase: LinuxPhase,
    /// Packages an upgrade would install; `None` before the first check.
    pub count: Option<u32>,
    /// How many of them come from a security pocket.
    pub critical: u32,
    /// When the last check finished, Unix seconds; `None` before the first.
    pub checked: Option<i64>,
    /// Why the last check failed; empty when it did not. The counts are then the check before.
    pub check_error: String,
    /// Why the last installation failed; empty otherwise.
    pub detail: String,
    /// What is installed asks for a reboot that has not happened yet.
    pub reboot: bool,
    /// The night switch: critical updates installed, and the server rebooted, at [`Self::hour`].
    pub auto: bool,
    /// The hour of the night switch, 0..=23, in the server's own time.
    pub hour: u8,
    /// The server's time zone, as `date` names it: `UTC +0000`.
    pub zone: String,
    /// The journal's last lines, oldest first.
    pub events: Vec<LinuxEvent>,
}

impl Default for LinuxUpdate {
    /// The state before anything was read: no owner, nothing checked, the switch at its default.
    fn default() -> Self {
        Self {
            owner: LinuxOwner::None,
            revision: 0,
            phase: LinuxPhase::Idle,
            count: None,
            critical: 0,
            checked: None,
            check_error: String::new(),
            detail: String::new(),
            reboot: false,
            auto: true,
            hour: DEFAULT_HOUR,
            zone: String::new(),
            events: Vec::new(),
        }
    }
}

impl LinuxUpdate {
    /// The state in `text` — a helper's `status` or its published copy — read from its
    /// `linux.<key>=<value>` lines; other lines are skipped. `None` when it names no owner: a
    /// helper older than this, which keeps no Linux state.
    pub fn parse(text: &str) -> Option<Self> {
        let mut state = Self::default();
        let mut owned = false;
        for line in text.lines() {
            let Some((key, value)) = line.strip_prefix(PREFIX).and_then(|l| l.split_once('='))
            else {
                continue;
            };
            let value = value.trim();
            match key {
                "owner" => {
                    owned = true;
                    state.owner = match value {
                        "station" => LinuxOwner::Station,
                        "moonbot" => LinuxOwner::Moonbot,
                        _ => LinuxOwner::None,
                    };
                }
                "revision" => state.revision = value.parse().unwrap_or(0),
                "phase" => state.phase = LinuxPhase::parse(value),
                // -1 before the first check.
                "count" => state.count = value.parse().ok(),
                "critical" => state.critical = value.parse().unwrap_or(0),
                "checked" => state.checked = value.parse().ok().filter(|&at: &i64| at > 0),
                "check_error" => state.check_error = value.to_owned(),
                "detail" => state.detail = value.to_owned(),
                "reboot" => state.reboot = value == "yes",
                "auto" => state.auto = value != "no",
                "hour" => {
                    state.hour = value
                        .parse()
                        .ok()
                        .filter(|&hour| hour < 24)
                        .unwrap_or(DEFAULT_HOUR)
                }
                "zone" => state.zone = value.to_owned(),
                "event" => state.events.extend(LinuxEvent::parse(value)),
                _ => {}
            }
        }
        owned.then_some(state)
    }

    /// An installation is under way: the station is installing, or the server rebooting.
    pub fn busy(&self) -> bool {
        matches!(self.phase, LinuxPhase::Installing | LinuxPhase::Rebooting)
    }

    /// Whether "Update Linux" may be offered: the station owns the packages, nothing is under
    /// way, and there is something to install or a reboot to make — the helper's own rule
    /// (`linux_start`), so a button it would refuse is not shown.
    pub fn startable(&self) -> bool {
        self.owner == LinuxOwner::Station
            && !self.busy()
            && !matches!(self.phase, LinuxPhase::Other(_))
            && (self.count.is_some_and(|count| count > 0) || self.reboot)
    }
}

#[cfg(test)]
mod tests;
