//! How an AI application stands, in the user's words.

use jiff::tz::TimeZone;
use moon_core::ai_clients::{AiApp, Caveat, Error};
use moon_core::util::display_time::format_short_minute;
use rust_i18n::t;

use super::{Act, AppState};

/// `state` of `app` in one short line.
///
/// Args:
///     zone: The zone times are shown in.
///     now_secs: The current Unix second: today's times go without a date.
pub(crate) fn state(app: AiApp, state: &AppState, zone: &TimeZone, now_secs: i64) -> String {
    let app = app.name();
    match state {
        AppState::Busy => t!("ai_access.state.busy"),
        AppState::Absent => t!("ai_access.state.absent"),
        AppState::Unknown => t!("ai_access.state.unknown"),
        AppState::Confirm => t!("ai_access.state.confirm", app = app),
        AppState::Restart => t!("ai_access.state.restart", app = app),
        AppState::RestartToLeave => t!("ai_access.state.restart_to_leave", app = app),
        AppState::Connected => t!("ai_access.state.connected"),
        AppState::Read(secs) => return read(*secs, zone, now_secs),
        AppState::Elsewhere(_) => t!("ai_access.state.elsewhere"),
        AppState::Foreign => t!("ai_access.state.foreign", app = app),
        AppState::Failed(reason) => return reason.clone(),
    }
    .to_string()
}

/// When an application last read the cores.
pub(crate) fn read(secs: i64, zone: &TimeZone, now_secs: i64) -> String {
    let time = format_short_minute(secs, zone, now_secs);
    t!("ai_access.state.read", time = time).to_string()
}

/// What the user should know of `app` beyond its state, if there is anything: a shortcoming of its
/// own, the other copy it is connected to, or where a connection made in it is removed.
pub(crate) fn note(app: AiApp, state: &AppState) -> Option<String> {
    if let AppState::Elsewhere(path) = state {
        return Some(path.clone());
    }
    if let Some(Caveat::MissingInOrdinaryChats) = app.caveat() {
        return Some(t!("ai_access.note.chatgpt").to_string());
    }
    (app == AiApp::ClaudeDesktop && (state.is_connected() || *state == AppState::Confirm))
        .then(|| t!("ai_access.note.claude_desktop").to_string())
}

/// What did not work with `app` and what to do about it; `act` is `None` where its settings were only
/// read. The reason itself is in the log: it names files and speaks another language.
pub(crate) fn error(app: AiApp, act: Option<Act>, error: &Error) -> String {
    let app = app.name();
    match (error, act) {
        (Error::UnusablePath(_), _) => t!("ai_access.error.path"),
        (Error::NameTaken, _) => t!("ai_access.state.foreign", app = app),
        (Error::TimedOut, _) => t!("ai_access.error.timed_out", app = app),
        (Error::Refused(_) | Error::Local(_), act) => match act {
            Some(Act::Connect) => t!("ai_access.error.connect", app = app),
            Some(Act::Disconnect) => t!("ai_access.error.disconnect", app = app),
            None => t!("ai_access.error.read", app = app),
        },
    }
    .to_string()
}

/// The file an application is installed from by hand was not written; the log says why.
pub(crate) fn no_file() -> String {
    t!("ai_access.error.file").to_string()
}

/// Why no application can be given this terminal to start.
pub(crate) fn no_command(error: &Error) -> String {
    match error {
        Error::UnusablePath(_) => t!("ai_access.error.path"),
        _ => t!("ai_access.error.program"),
    }
    .to_string()
}
