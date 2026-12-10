//! Command parsing for the Bot API surface.
//!
//! Pairing, navigation, bounded report periods, and report callbacks share typed commands.
//! Command suffixes are accepted only for the configured bot username from `getMe`.

use super::api::{Message, Update};
use super::menu_action::{ControlAction, MenuAction, SettingsAction};
use super::report::{Period, ReportRequest};
use crate::config::telegram_menu::MenuItem;

/// Parsed inbound command, localization-free.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParsedCommand {
    /// Read a page of closed real trades from the terminal's local report replica.
    Report(ReportRequest),
    /// Show the paired chat's welcome message and available next action.
    Start,
    /// Explain navigation without requiring the user to remember `/miniapp`.
    Help,
    MiniApp,
    /// The station's status (`/status`, the station's "Status" button). A terminal's bot has no
    /// station behind it and answers it as a request it cannot run.
    StationStatus,
    /// Update the station from the latest release: the button under its status, shown only while
    /// a newer release carries the station's binary. The request names no version.
    StationUpdate,
    /// Install the station server's Linux updates: the button under its status, shown only while
    /// there is something to install. It carries the revision of the state the chat was shown;
    /// the server's helper refuses it once that state moved on.
    StationLinuxUpdate {
        revision: u64,
    },
    Pair {
        code: String,
    },
    /// Not a known command. Unpaired chats must still see no hint of a terminal behind the bot.
    Unknown,
    /// Known command with an unusable argument (`/pair` with no code).
    InvalidArgument,
    /// A section menu or one of its screens (`m:` callbacks, the Report and Custom buttons).
    Menu(MenuAction),
    /// Plain text that is neither a command nor a keyboard button: the answer to a question the
    /// bot asked the chat (a coin for a blacklist), bounded to [`TEXT_KEEP`] characters. Without
    /// a question waiting it is answered as an unknown command.
    Text(String),
}

/// Longest plain text kept as a [`ParsedCommand::Text`], in Unicode scalars.
pub const TEXT_KEEP: usize = 64;

/// Callback data of the "Update" button under the station's status; outside the report
/// callbacks' `r:` namespace.
pub const STATION_UPDATE_CALLBACK: &str = "station:update";

/// Callback data of the "Update Linux" button under the station's status, before the revision.
const STATION_LINUX_CALLBACK: &str = "station:linux:";

/// The "Update Linux" button's callback data for the Linux state revision the chat is shown.
pub fn station_linux_callback(revision: u64) -> String {
    format!("{STATION_LINUX_CALLBACK}{revision}")
}

/// The Settings section's station-status button as earlier builds encoded it; a message carrying
/// it still answers, as the section's status (with its way back).
const SETTINGS_STATUS_BEFORE: &str = "station:status";

/// Chat-scoped parse result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inbound {
    pub chat_id: i64,
    pub command: ParsedCommand,
}

/// Parse a Bot API update into at most one inbound command.
///
/// Args:
///     update: Decoded message or private sender-matched report callback.
///     bot_username: Username from `getMe`, without a leading `@`. When `None`, any `@suffix` is
///         rejected so a command aimed at another bot cannot run here.
///
/// Returns:
///     `None` when no text exists or callback identity cannot be established.
pub fn parse_update(update: &Update, bot_username: Option<&str>) -> Option<Inbound> {
    if let Some(callback) = &update.callback_query {
        let message = callback.message.as_ref()?;
        if message.chat.kind != "private" || message.chat.id != callback.from.id {
            return None;
        }
        let data = callback.data.as_deref();
        return Some(Inbound {
            chat_id: message.chat.id,
            command: match data {
                Some(STATION_UPDATE_CALLBACK) => ParsedCommand::StationUpdate,
                Some(SETTINGS_STATUS_BEFORE) => {
                    ParsedCommand::Menu(MenuAction::Settings(SettingsAction::StationStatus))
                }
                _ => data
                    .and_then(|data| {
                        let linux = data
                            .strip_prefix(STATION_LINUX_CALLBACK)
                            .and_then(|revision| revision.parse().ok())
                            .map(|revision| ParsedCommand::StationLinuxUpdate { revision });
                        linux
                            .or_else(|| {
                                ReportRequest::parse_callback(data).map(ParsedCommand::Report)
                            })
                            .or_else(|| MenuAction::parse_callback(data).map(ParsedCommand::Menu))
                    })
                    .unwrap_or(ParsedCommand::Unknown),
            },
        });
    }
    update
        .message
        .as_ref()
        .and_then(|message| parse_message(message, bot_username))
}

/// Parse a text message.
///
/// Args:
///     message: Incoming message.
///     bot_username: Configured bot username, if `getMe` has succeeded.
///
/// Returns:
///     `None` when the message has no text.
pub fn parse_message(message: &Message, bot_username: Option<&str>) -> Option<Inbound> {
    let text = message.text.as_deref()?;
    Some(Inbound {
        chat_id: message.chat.id,
        command: parse_text(text, bot_username),
    })
}

/// Parse `/command@bot args` text.
///
/// Args:
///     text: Raw message text.
///     bot_username: Accepted suffix, case-insensitive, without `@`.
///
/// Returns:
///     A typed command; anything else is [`ParsedCommand::Unknown`].
pub fn parse_text(text: &str, bot_username: Option<&str>) -> ParsedCommand {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return ParsedCommand::Unknown;
    }
    let Some(rest) = trimmed.strip_prefix('/') else {
        return ParsedCommand::Unknown;
    };
    let (head, args) = split_head_args(rest);
    if head.is_empty() {
        return ParsedCommand::Unknown;
    }
    let (name, suffix) = split_name_suffix(head);
    if let Some(suffix) = suffix {
        match bot_username {
            Some(expected) if suffix.eq_ignore_ascii_case(expected) => {}
            _ => return ParsedCommand::Unknown,
        }
    }
    let name = name.to_ascii_lowercase();
    match name.as_str() {
        "today" | "day" | "report" if args.is_empty() => {
            ParsedCommand::Report(ReportRequest::preset(Period::Today))
        }
        "hour" => require_no_args(
            args,
            ParsedCommand::Report(ReportRequest::preset(Period::Hour)),
        ),
        "yesterday" => require_no_args(
            args,
            ParsedCommand::Report(ReportRequest::preset(Period::Yesterday)),
        ),
        "month" => require_no_args(
            args,
            ParsedCommand::Report(ReportRequest::preset(Period::Month)),
        ),
        "lastmonth" => require_no_args(
            args,
            ParsedCommand::Report(ReportRequest::preset(Period::LastMonth)),
        ),
        "daily" if args.is_empty() => {
            ParsedCommand::Report(ReportRequest::new(Period::Month, true))
        }
        "report" | "daily" => {
            let dates: Vec<_> = args.split_whitespace().collect();
            if dates.len() != 2 {
                return ParsedCommand::InvalidArgument;
            }
            match ReportRequest::dates(dates[0], dates[1]) {
                Some(request) if name == "daily" => ParsedCommand::Report(ReportRequest {
                    daily: true,
                    by_exchange: false,
                    follow_view: false,
                    ..request
                }),
                Some(request) => ParsedCommand::Report(request),
                None => ParsedCommand::InvalidArgument,
            }
        }
        "start" => require_no_args(args, ParsedCommand::Start),
        "help" => require_no_args(args, ParsedCommand::Help),
        "miniapp" => require_no_args(args, ParsedCommand::MiniApp),
        "status" => require_no_args(args, ParsedCommand::StationStatus),
        "settings" => require_no_args(
            args,
            ParsedCommand::Menu(MenuAction::Settings(SettingsAction::Root)),
        ),
        "control" => require_no_args(
            args,
            ParsedCommand::Menu(MenuAction::Control(ControlAction::Cores(0))),
        ),
        "pair" => parse_pair(args),
        _ => ParsedCommand::Unknown,
    }
}

/// Resolve exact application-localized reply labels in every supported language.
///
/// Labels are keyed by menu item id (`button_{id}_{locale}`, with `_emoji_` and `_legacy_emoji_`
/// variants), so a keyboard installed before the menu changed — or in another language — still
/// resolves. This is parsing only: the runtime still checks private-chat identity and
/// authorization. Slash commands never become button clicks, even if a supplied label resembles
/// a command.
///
/// Args:
///     text: Incoming text, trimmed before matching.
///     labels: Reply-button aliases keyed by button name, style, and `Language::ALL` code.
///
/// Returns:
///     The command for an exact supplied alias, or [`ParsedCommand::Unknown`] on a miss.
pub fn parse_reply_button(
    text: &str,
    labels: &std::collections::BTreeMap<String, String>,
) -> ParsedCommand {
    let text = text.trim();
    if text.is_empty() || text.starts_with('/') {
        return ParsedCommand::Unknown;
    }
    let buttons = MenuItem::ALL
        .into_iter()
        .map(|item| (item.id(), button_command(item)))
        // The old "Home" button opened today's report through /start.
        .chain(std::iter::once(("home", ParsedCommand::Start)))
        // The keyboard's former Mini App button: the chat's menu button opens the app now.
        .chain(std::iter::once(("miniapp", ParsedCommand::MiniApp)));
    for (name, command) in buttons {
        for locale in crate::config::Language::ALL.map(crate::config::Language::code) {
            if [
                format!("button_{name}_{locale}"),
                format!("button_{name}_emoji_{locale}"),
                format!("button_{name}_legacy_emoji_{locale}"),
            ]
            .iter()
            .any(|key| labels.get(key).is_some_and(|label| label == text))
            {
                return command;
            }
        }
    }
    ParsedCommand::Unknown
}

/// What a reply-keyboard button of `item` asks for. Only a station's labels carry Status; a
/// terminal's never match it.
pub fn button_command(item: MenuItem) -> ParsedCommand {
    match item {
        MenuItem::Today => ParsedCommand::Report(ReportRequest::preset(Period::Today)),
        MenuItem::Yesterday => ParsedCommand::Report(ReportRequest::preset(Period::Yesterday)),
        MenuItem::Month => ParsedCommand::Report(ReportRequest::preset(Period::Month)),
        MenuItem::LastMonth => ParsedCommand::Report(ReportRequest::preset(Period::LastMonth)),
        MenuItem::Daily => ParsedCommand::Report(ReportRequest::new(Period::Month, true)),
        MenuItem::Custom => ParsedCommand::Menu(MenuAction::Custom {
            month: None,
            from: None,
        }),
        MenuItem::Help => ParsedCommand::Help,
        MenuItem::Status => ParsedCommand::StationStatus,
        MenuItem::Report => ParsedCommand::Menu(MenuAction::Report),
        MenuItem::Settings => ParsedCommand::Menu(MenuAction::Settings(SettingsAction::Root)),
        MenuItem::Control => ParsedCommand::Menu(MenuAction::Control(ControlAction::Cores(0))),
    }
}

#[cfg(test)]
mod tests;

/// Split a command remainder into its first token and trimmed trailing arguments.
fn split_head_args(rest: &str) -> (&str, &str) {
    match rest.split_once(char::is_whitespace) {
        Some((head, args)) => (head, args.trim()),
        None => (rest, ""),
    }
}

/// Split an optional Telegram bot-username suffix from a command head.
fn split_name_suffix(head: &str) -> (&str, Option<&str>) {
    match head.split_once('@') {
        Some((name, suffix)) => (name, Some(suffix)),
        None => (head, None),
    }
}

/// Preserve `command` only when no trailing arguments were supplied.
fn require_no_args(args: &str, command: ParsedCommand) -> ParsedCommand {
    if args.is_empty() {
        command
    } else {
        ParsedCommand::InvalidArgument
    }
}

/// Parse the required single pairing code argument.
fn parse_pair(args: &str) -> ParsedCommand {
    if args.is_empty() || args.split_whitespace().nth(1).is_some() {
        return ParsedCommand::InvalidArgument;
    }
    ParsedCommand::Pair {
        code: args.to_string(),
    }
}
