//! The station server's Linux packages, told to the owner chats as it happens — what the core's
//! own bot does for its server: a check that found updates (with how to install them), an
//! installation the night switch or the terminal began, its end (installed, rebooted, failed) and
//! a request from the chat the helper refused.
//!
//! The source is the helper's journal in its published state ([`TgHost::linux_state`]). A relay
//! of what happens now, not a history: the first read starts at the newest line, and a line older
//! than [`MAX_AGE_S`] is passed over. Not tied to the chats' notification switches: it is the
//! owner's server, and these are the server's own messages, like the answer to "Status".

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use moon_core::config::telegram_access::TelegramReportAccess;
use moon_core::station_api::linux::{LinuxEvent, LinuxEventKind, LinuxRequester, LinuxUpdate};
use moon_core::telegram::runtime::{NotifyStore, push_outbox};

use crate::TgHost;
use crate::html::escape;
use crate::t;

/// How often the published state is read: the helper's events are minutes apart.
pub(crate) const READ_EVERY: Duration = Duration::from_secs(10);

/// A journal line older than this is history: the station was away when it happened.
const MAX_AGE_S: i64 = 6 * 3600;

/// Tell the owner chats what the server's Linux journal gained since the last read. Called on
/// every owner tick; reads the state at most every [`READ_EVERY`].
///
/// Args:
///     host: The station: its published Linux state, the pairing and the cursor.
///     store: Notifications file the messages are queued in.
///     now_utc: Current UTC Unix seconds.
pub(crate) fn run(host: &mut dyn TgHost, store: &Arc<Mutex<NotifyStore>>, now_utc: i64) {
    if host
        .state()
        .linux_read_at
        .is_some_and(|at| at.elapsed() < READ_EVERY)
    {
        return;
    }
    host.state_mut().linux_read_at = Some(Instant::now());
    let Some(linux) = host.linux_state() else {
        return;
    };
    let fresh = drain(&mut host.state_mut().linux_cursor, &linux.events);
    let texts: Vec<String> = fresh
        .iter()
        .filter(|event| now_utc.saturating_sub(event.at) <= MAX_AGE_S)
        .filter_map(|event| notice(event, &linux))
        .collect();
    if texts.is_empty() {
        return;
    }
    let telegram = &host.config().telegram;
    let owners: Vec<i64> = telegram
        .authorized_chat_ids
        .iter()
        .copied()
        .filter(|&chat| telegram.report_access(chat) == Some(TelegramReportAccess::Owner))
        .collect();
    if owners.is_empty() {
        return;
    }
    let mut guard = super::tick::lock_store(store);
    let mut batch =
        moon_core::telegram::notify::NotificationBatch::new(&guard.file, &[], &[], None);
    for chat in owners {
        for text in &texts {
            push_outbox(&mut batch.file, chat, text.clone(), None, now_utc);
        }
    }
    if let Err(error) = guard.update_notifications(batch.finish()) {
        log::warn!("telegram Linux notices not queued: {error}");
    }
}

/// The journal lines after `cursor`, which moves to the newest. The first read (`None`) gives
/// nothing. A cursor no longer among the lines (the journal shown moved past it) gives the lines
/// after its time.
fn drain(cursor: &mut Option<Option<LinuxEvent>>, events: &[LinuxEvent]) -> Vec<LinuxEvent> {
    let newest = events.last().cloned();
    let fresh = match cursor.take() {
        None => Vec::new(),
        Some(None) => events.to_vec(),
        Some(Some(seen)) => match events.iter().rposition(|event| *event == seen) {
            Some(at) => events[at + 1..].to_vec(),
            None => events
                .iter()
                .filter(|event| event.at > seen.at)
                .cloned()
                .collect(),
        },
    };
    *cursor = Some(newest);
    fresh
}

/// The message for one journal line, as escaped HTML; `None` for a line the chat is not told:
/// a check that found nothing or failed (the status shows it), the chat's own request (it was
/// answered), the installation's intermediate steps and a change of the switch.
fn notice(event: &LinuxEvent, linux: &LinuxUpdate) -> Option<String> {
    let text = match &event.kind {
        LinuxEventKind::Checked { count, critical } if *count > 0 => {
            let found = match critical {
                0 => t!("telegram.station.linux_found", count = count),
                critical => t!(
                    "telegram.station.linux_found_critical",
                    count = count,
                    critical = critical
                ),
            };
            let next = match (linux.auto, *critical > 0) {
                (true, true) => t!(
                    "telegram.station.linux_found_tonight",
                    hour = format!("{:02}:00", linux.hour),
                    zone = linux.zone
                ),
                _ => t!("telegram.station.linux_found_how"),
            };
            format!("\u{1f427} {found}\n{next}")
        }
        LinuxEventKind::Install(LinuxRequester::Auto) => {
            format!("\u{1f427} {}", t!("telegram.station.linux_auto_started"))
        }
        LinuxEventKind::Install(LinuxRequester::Terminal) => {
            format!(
                "\u{1f427} {}",
                t!("telegram.station.linux_terminal_started")
            )
        }
        LinuxEventKind::Rebooted => format!("\u{2705} {}", t!("telegram.station.linux_rebooted")),
        LinuxEventKind::Done => format!("\u{2705} {}", t!("telegram.station.linux_done")),
        LinuxEventKind::Failed => format!(
            "\u{26a0}\u{fe0f} {}\n{}",
            t!("telegram.station.linux_failed_notice"),
            t!("station.detail", detail = event.detail)
        ),
        LinuxEventKind::Refused(why) => format!(
            "\u{26a0}\u{fe0f} {}",
            t!("telegram.station.linux_refused", reason = refusal(why))
        ),
        _ => return None,
    };
    Some(escape(&text))
}

/// Why the helper refused the chat's request, in words.
fn refusal(token: &str) -> String {
    match token {
        "stale" => t!("telegram.station.linux_refused_stale"),
        "busy" => t!("telegram.station.linux_refused_busy"),
        "nothing" => t!("telegram.station.linux_refused_nothing"),
        "not-owner" => t!("telegram.station.linux_moonbot"),
        other => return other.to_owned(),
    }
    .to_string()
}

#[cfg(test)]
mod tests;
