//! The words for a key change: one wording for the command window and the core's card.

use moon_core::config::KeyRefusal;
use rust_i18n::t;

use super::{CmdError, KeyJob, KeyPhase, KeyStart};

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
    /// Offer to ask the core's server again which key the core has.
    pub(crate) ask_again: bool,
    /// The change is over, so the notice may be put away.
    pub(crate) over: bool,
}

/// Describe `job`; `station` is whether this terminal has a station set up.
pub(super) fn notice(job: &KeyJob, station: bool) -> KeyNotice {
    let reason = || job.reason.as_ref().map(reason).unwrap_or_default();
    let (tone, title, why) = match &job.phase {
        KeyPhase::Asking { read_only: false } => {
            (KeyTone::Busy, t!("key_change.asking"), String::new())
        }
        KeyPhase::Asking { read_only: true } => {
            (KeyTone::Busy, t!("key_change.reading"), String::new())
        }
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
        KeyPhase::Unread { .. } => (
            KeyTone::Warn,
            t!("key_change.unread"),
            join(&[t!("key_change.unread_why").to_string(), reason()]),
        ),
        KeyPhase::Changed => (
            KeyTone::Ok,
            t!("key_change.changed"),
            join(&[
                t!("key_change.changed_why").to_string(),
                job.station.clone().unwrap_or_default(),
            ]),
        ),
        KeyPhase::Kept if job.on_server => (KeyTone::Warn, t!("key_change.kept"), reason()),
        KeyPhase::Kept => (
            KeyTone::Warn,
            t!("key_change.kept"),
            t!("key_change.kept_why").to_string(),
        ),
        KeyPhase::NotAsked => (KeyTone::Warn, t!("key_change.not_asked"), reason()),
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
        ask_again: matches!(job.phase, KeyPhase::Unread { .. }),
        over: !job.phase.open(),
    }
}

/// Why a change did not start, for the user who asked for it.
pub(crate) fn start_error(error: &KeyStart) -> String {
    match error {
        KeyStart::Refused(KeyRefusal::Unreadable) => t!("key_change.refused.unreadable"),
        KeyStart::Refused(KeyRefusal::NoCurrentKey) => t!("key_change.refused.no_current"),
        KeyStart::Refused(KeyRefusal::SameKey) => t!("key_change.refused.same"),
        KeyStart::Refused(KeyRefusal::OtherCore { name }) => {
            t!("key_change.refused.other_core", core = name)
        }
        KeyStart::Refused(KeyRefusal::OtherEndpoint {
            pasted: Some(pasted),
            core,
        }) => t!("key_change.refused.endpoint", pasted = pasted, core = core),
        KeyStart::Refused(KeyRefusal::OtherEndpoint { pasted: None, .. }) => {
            t!("key_change.refused.no_address")
        }
        KeyStart::Busy => t!("key_change.refused.busy"),
        KeyStart::Inactive => t!("key_change.refused.inactive"),
        KeyStart::NoLogin => t!("core_cmds.error.no_login"),
        KeyStart::Save(reason) => t!("key_change.refused.save", reason = reason),
    }
    .to_string()
}

/// The server's own words, or what kept it from answering.
fn reason(error: &CmdError) -> String {
    match error {
        CmdError::Refused(reason) => reason.clone(),
        CmdError::Ssh(reason) => format!("{}: {reason}", t!("core_cmds.error.ssh")),
        CmdError::NoCore { port } => t!("core_cmds.error.no_core", port = port).to_string(),
        CmdError::NotOurs => t!("core_cmds.error.refused").to_string(),
        CmdError::Timeout => String::new(),
    }
}

/// Join the sentences that say anything.
fn join(parts: &[String]) -> String {
    parts
        .iter()
        .filter(|part| !part.is_empty())
        .cloned()
        .collect::<Vec<_>>()
        .join(" ")
}

/// A phase's name for the log, which says where a change went without any of its data.
pub(super) fn log_name(phase: &KeyPhase) -> &'static str {
    match phase {
        KeyPhase::Asking { read_only: false } => "the server is asked to make a new key",
        KeyPhase::Asking { read_only: true } => "the server is asked which key is active",
        KeyPhase::Unread { .. } => "the server did not say which key is active",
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
        KeyPhase::NotAsked => "the server was not asked, nothing changed",
        KeyPhase::Unsaved { .. } => "the outcome could not be saved",
    }
}
