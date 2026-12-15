//! The words for a key change: one wording for the command window and the core's card.

use moon_core::config::NoReplacement;
use rust_i18n::t;

use super::{KeyJob, KeyPhase, KeyStart};

/// How a change reads at a glance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyTone {
    Busy,
    Ok,
    Warn,
}

/// A key change as a window shows it. It carries no key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KeyNotice {
    pub(crate) tone: KeyTone,
    pub(crate) title: String,
    pub(crate) why: String,
    /// Offer to send the new key to the station, which lost the core with the old one.
    pub(crate) to_station: bool,
    /// The change is over, so the notice may be put away.
    pub(crate) over: bool,
}

/// Describe `job`; `off` is whether its core is switched off here, `station` whether this terminal
/// has a station set up.
pub(super) fn notice(job: &KeyJob, off: bool, station: bool) -> KeyNotice {
    let (tone, title, why) = match &job.phase {
        KeyPhase::Sent { .. } | KeyPhase::Trying { .. } if off => (
            KeyTone::Warn,
            t!("key_change.paused"),
            t!("key_change.paused_why").to_string(),
        ),
        KeyPhase::Sent { .. } => (
            KeyTone::Busy,
            t!("key_change.sent"),
            t!("key_change.trying_why").to_string(),
        ),
        KeyPhase::Trying { turns: 0, .. } => (
            KeyTone::Busy,
            t!("key_change.trying"),
            t!("key_change.trying_why").to_string(),
        ),
        KeyPhase::Trying { turns: 1, .. } => (
            KeyTone::Busy,
            t!("key_change.trying_old"),
            t!("key_change.trying_why").to_string(),
        ),
        KeyPhase::Trying { .. } => (
            KeyTone::Warn,
            t!("key_change.undecided"),
            t!("key_change.undecided_why").to_string(),
        ),
        KeyPhase::Changed => (
            KeyTone::Ok,
            t!("key_change.changed"),
            match &job.station {
                Some(station) => format!("{} {station}", t!("key_change.changed_why")),
                None => t!("key_change.changed_why").to_string(),
            },
        ),
        KeyPhase::Kept => (
            KeyTone::Warn,
            t!("key_change.kept"),
            t!("key_change.kept_why").to_string(),
        ),
        KeyPhase::Unsaved { reason, .. } => (
            KeyTone::Warn,
            t!("key_change.unsaved"),
            t!("key_change.unsaved_why", reason = reason).to_string(),
        ),
    };
    KeyNotice {
        tone,
        title: title.to_string(),
        why,
        to_station: station
            && job.phase == KeyPhase::Changed
            && (job.station.is_none() || job.station_failed),
        over: !job.phase.open(),
    }
}

/// Why a change did not start, for the user who asked for it.
pub(super) fn start_error(error: &KeyStart) -> String {
    match error {
        KeyStart::Busy => t!("key_change.refused.busy"),
        KeyStart::Moving => t!("key_change.refused.moving"),
        KeyStart::Updating => t!("key_change.refused.updating"),
        KeyStart::Offline => t!("key_change.refused.offline"),
        KeyStart::NoKey(NoReplacement::Unreadable) => t!("key_change.refused.unreadable"),
        KeyStart::NoKey(NoReplacement::Ipv6) => t!("key_change.refused.ipv6"),
        KeyStart::NoKey(NoReplacement::Random(reason)) | KeyStart::Save(reason) => {
            t!("key_change.refused.save", reason = reason)
        }
    }
    .to_string()
}

/// A phase's name for the log, which says where a change went without any of its data.
pub(super) fn log_name(phase: &KeyPhase) -> &'static str {
    match phase {
        KeyPhase::Sent { .. } => "the core is asked to take the new key",
        KeyPhase::Trying {
            key: super::Which::Replacement,
            ..
        } => "dialing the new key",
        KeyPhase::Trying {
            key: super::Which::Confirmed,
            ..
        } => "dialing the previous key",
        KeyPhase::Changed => "the core takes the new key",
        KeyPhase::Kept => "the core still takes the previous key",
        KeyPhase::Unsaved { .. } => "the outcome could not be saved",
    }
}
