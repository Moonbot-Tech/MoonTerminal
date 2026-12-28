//! The station's bot seen from the terminal: hand the terminal's bot over, and read how the
//! station's bot is doing — from the station's control API (`super::api`), with whether the
//! station holds a token from the helper's `status`.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::error::StationError;
use crate::progress::{Progress, Step};
use anyhow::Context;
use moon_core::config::Secret;
use moon_core::station_api::{Access, Answer, BotStatus, Request, Status, TapeWindow};
use moon_core::telegram::TelegramStatus;
use moon_core::telegram::notify::{ChatNotify, NotifyFile};

use super::{BotChange, admin_conn, api, current_helper_status, edit_config, with_telegram};
use crate::script::{self, STEP_TIMEOUT};
use crate::ssh::Target;

/// Actual saved rows, including each chat's report view and delivery ledger.
pub type ChatRules = BTreeMap<i64, ChatNotify>;

/// Only a handover carries these rows. The regular Access API stays small.
#[derive(serde::Serialize)]
struct Pairing<'a> {
    #[serde(flatten)]
    access: &'a Access,
    notification_chats: &'a ChatRules,
}

/// A recovered bot; credentials never appear in progress or error text.
#[derive(Clone)]
pub struct ReturnedBot {
    pub token: Secret,
    pub access: Access,
    /// Present only after the stopped read. Shared with the retained removal retry.
    pub notifications: Option<Arc<ChatRules>>,
}

/// Typed, secret-free read-back failures for localized UI feedback.
#[derive(Debug)]
pub enum BotReturnError {
    /// The installed helper cannot export the bot yet.
    OldHelper,
    /// A connection, credential or pairing read failed before removal.
    ReadFailed,
}

impl std::fmt::Display for BotReturnError {
    /// Fixed diagnostics for non-UI callers, never remote credential output.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::OldHelper => "the helper cannot return the bot: run setup again first",
            Self::ReadFailed => "could not read the station bot; it has not been removed",
        })
    }
}

impl std::error::Error for BotReturnError {}

/// Read the token and the station's saved Access over admin SSH before any removal.
pub fn read_bot(target: &Target) -> anyhow::Result<ReturnedBot> {
    let conn = admin_conn(target).map_err(|_| BotReturnError::ReadFailed)?;
    let status = conn
        .run(&script::helper("status", &[]), &[], STEP_TIMEOUT)
        .map_err(|_| BotReturnError::ReadFailed)?;
    anyhow::ensure!(status.ok(), BotReturnError::ReadFailed);
    if script::value(&status.stdout_text(), "bot_return") != Some("yes")
        || script::value(&status.stdout_text(), "bot_notifications") != Some("yes")
    {
        return Err(BotReturnError::OldHelper.into());
    }
    let out = conn
        .run_secret(&script::helper("get-token", &[]), &[], STEP_TIMEOUT)
        .map_err(|_| BotReturnError::ReadFailed)?;
    let token = decode_token(out)?;
    let out = conn
        .run(&script::helper("get-pairing", &[]), &[], STEP_TIMEOUT)
        .map_err(|_| BotReturnError::ReadFailed)?;
    anyhow::ensure!(out.ok(), BotReturnError::ReadFailed);
    let mut access: Access =
        serde_json::from_slice(&out.stdout).map_err(|_| BotReturnError::ReadFailed)?;
    access.adopt_legacy_owner();
    access.check().map_err(|_| BotReturnError::ReadFailed)?;
    Ok(ReturnedBot {
        token,
        access,
        notifications: None,
    })
}

/// The authoritative snapshot after shutdown. A queued card can already be in the
/// ledger, so its owner must finish sending it before either side changes hands.
fn stopped_notifications(conn: &super::AdminConn, mode: &str) -> anyhow::Result<Vec<u8>> {
    let out = conn.run(&script::helper("get-pairing", &[mode]), &[], STEP_TIMEOUT)?;
    anyhow::ensure!(out.ok(), BotReturnError::ReadFailed);
    anyhow::ensure!(
        out.stdout != b"notifications=pending\n",
        StationError::NotifyPending
    );
    Ok(out.stdout)
}

fn check_queue(conn: &super::AdminConn) -> anyhow::Result<()> {
    anyhow::ensure!(
        stopped_notifications(conn, "queue")? == b"notifications=clear\n",
        BotReturnError::ReadFailed
    );
    Ok(())
}

fn stopped_pairing(conn: &super::AdminConn) -> anyhow::Result<(Access, ChatRules)> {
    let bytes = stopped_notifications(conn, "notifications")?;
    let (mut access, mut file): (Access, NotifyFile) =
        serde_json::from_slice(&bytes).map_err(|_| BotReturnError::ReadFailed)?;
    access.adopt_legacy_owner();
    access.check().map_err(|_| BotReturnError::ReadFailed)?;
    anyhow::ensure!(file.outbox.is_empty(), StationError::NotifyPending);
    file.chats
        .retain(|chat, _| access.authorized_chat_ids.contains(chat));
    Ok((access, file.chats))
}

/// A failed return or rollback must leave the sender able to finish its own queue.
fn stop_for_removal(
    conn: &super::AdminConn,
    accept: impl FnOnce() -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let status = current_helper_status(conn)?;
    super::require_capability(&status, "bot_notifications")?;
    script::checked(conn.run(&script::helper("stop", &[]), &[], STEP_TIMEOUT)?)?;
    let result = accept();
    if result.is_err() && script::value(&status, "active") == Some("active") {
        script::checked(conn.run(&script::helper("start", &[]), &[], STEP_TIMEOUT)?)?;
    }
    result
}

/// Protect SSH buffers before inspecting them and never include their contents in errors.
fn decode_token(out: crate::ssh::SecretOutput) -> anyhow::Result<Secret> {
    anyhow::ensure!(out.status == Some(0), BotReturnError::ReadFailed);
    let text = std::str::from_utf8(&out.stdout).map_err(|_| BotReturnError::ReadFailed)?;
    let text = text.trim();
    anyhow::ensure!(
        !text.is_empty() && !text.contains(['\r', '\n']),
        BotReturnError::ReadFailed
    );
    Ok(Secret::new(text))
}

/// Read first, stop and remove second; a failed read preserves the station's only bot copy.
/// `remember` sees the bot actually being returned before anything is removed, and an error from
/// it stops the return with the bot still on the station.
pub fn return_bot(
    target: &Target,
    restore: bool,
    recovered: Option<ReturnedBot>,
    remember: &mut dyn FnMut(ReturnedBot) -> anyhow::Result<()>,
    say: &mut dyn FnMut(Progress),
) -> anyhow::Result<Option<ReturnedBot>> {
    read_then_remove(
        restore,
        || {
            let returned = match recovered {
                Some(returned) => {
                    // A failed removal may have left the credential on the station. Its bot may
                    // have been replaced since: read that bot rather than restoring the old token
                    // with the new bot's grants. Only an absent credential uses our retained copy.
                    let conn = admin_conn(target).map_err(|_| BotReturnError::ReadFailed)?;
                    let status = conn
                        .run(&script::helper("status", &[]), &[], STEP_TIMEOUT)
                        .map_err(|_| BotReturnError::ReadFailed)?;
                    anyhow::ensure!(status.ok(), BotReturnError::ReadFailed);
                    let has_token = match script::value(&status.stdout_text(), "token") {
                        Some("yes") => true,
                        Some("no") => false,
                        _ => return Err(BotReturnError::ReadFailed.into()),
                    };
                    current_or_recovered(returned, has_token, || read_bot(target))?
                }
                None => read_bot(target)?,
            };
            Ok(returned)
        },
        remember,
        |returned, remember| {
            // Prevent the live station from rewriting pairing after it has been deleted.
            let conn = admin_conn(target)?;
            stop_for_removal(&conn, || {
                // A retry with the token already gone keeps the last complete snapshot.
                let Some(bot) = returned.as_mut().filter(|r| r.notifications.is_none()) else {
                    return check_queue(&conn);
                };
                let (access, rows) = stopped_pairing(&conn)?;
                bot.access = access;
                bot.notifications = Some(Arc::new(rows));
                remember(bot.clone())
            })?;
            super::push_telegram(target, None, &BotChange::default(), true, say)
        },
    )
}

/// The station's current bot takes precedence on retry; retain our snapshot only when its
/// credential has already been removed, so a partial removal remains recoverable.
fn current_or_recovered(
    recovered: ReturnedBot,
    has_token: bool,
    read: impl FnOnce() -> anyhow::Result<ReturnedBot>,
) -> anyhow::Result<ReturnedBot> {
    if has_token {
        read()
    } else {
        anyhow::ensure!(
            recovered.notifications.is_some(),
            BotReturnError::ReadFailed
        );
        Ok(recovered)
    }
}

/// The ordering contract shared by production SSH execution and fixture tests.
fn read_then_remove(
    restore: bool,
    read: impl FnOnce() -> anyhow::Result<ReturnedBot>,
    remember: &mut dyn FnMut(ReturnedBot) -> anyhow::Result<()>,
    remove: impl FnOnce(
        &mut Option<ReturnedBot>,
        &mut dyn FnMut(ReturnedBot) -> anyhow::Result<()>,
    ) -> anyhow::Result<()>,
) -> anyhow::Result<Option<ReturnedBot>> {
    let mut returned = if restore { Some(read()?) } else { None };
    if let Some(returned) = &returned {
        remember(returned.clone())?;
    }
    remove(&mut returned, remember)?;
    Ok(returned)
}

/// How long a handed-over bot may take to come up paired: the station restarts, checks its
/// replica, connects the bot — ~30 s on one vCPU (STATION.md §7.7).
const PAIRED_WITHIN: Duration = Duration::from_secs(90);
/// How often the station is asked while waiting.
const ASK_EVERY: Duration = Duration::from_secs(3);
/// Looks in a row that find the station stopped before a hand-over gives up (~15 s): systemd
/// restarts a crash after 5 s, so a stop that lasts is not a restart.
const STOPPED_LOOKS: u32 = 5;

/// How the station's bot is doing, read at one moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BotState {
    /// The station is not running.
    pub stopped: bool,
    /// The station runs but its API does not answer yet: it is starting, or its binary predates
    /// the API and needs an update.
    pub no_api: bool,
    /// The station holds a bot token (its credential exists); `false` runs no bot.
    pub has_token: bool,
    /// The running bot as the station tells it; `None` while it runs none.
    pub bot: Option<BotStatus>,
    /// Until when the bot's pairing code is accepted, counted from this read.
    pub pairing_until: Option<Instant>,
    /// The paired chats, the owner and the viewers' grants, while a bot runs.
    pub access: Option<Access>,
    /// The window around a trade the station records with; `None` from a station older than it.
    pub tape: Option<TapeWindow>,
    /// The station's whole status as read, for its "Status"; `None` while it does not answer.
    /// Boxed: the state travels in every job's end.
    pub station: Option<Box<Status>>,
    /// The server's own Linux packages, from the helper's `status`: read even while the station
    /// is stopped or older than them, since the helper (which the terminal keeps current) owns
    /// them, not the station. `None` from a helper that predates them.
    pub linux: Option<Box<moon_core::station_api::linux::LinuxUpdate>>,
    /// What the installation on the server still lacks (the station binary, its `station.toml`),
    /// from the same helper `status`: an install that stopped part way leaves the administrator
    /// login saved, so without this the Settings would present the server as a station set up.
    /// A station removed on purpose from another terminal lacks its `station.toml` too, and the
    /// status does not tell the two apart.
    pub install_gap: super::InstallGap,
}

impl BotState {
    /// Whether the bot runs with at least one paired chat.
    pub fn paired(&self) -> bool {
        self.bot
            .as_ref()
            .is_some_and(|b| matches!(b.status, TelegramStatus::Paired { .. }))
    }

    /// Whether the bot polls Telegram: paired, or waiting for a chat to pair. Both are published
    /// only after a successful poll, so the token works and no other poller holds it.
    pub fn polling(&self) -> bool {
        self.paired()
            || self
                .bot
                .as_ref()
                .is_some_and(|b| b.status == TelegramStatus::Unpaired)
    }

    /// The state in a few words, for a progress line.
    pub fn summary(&self) -> String {
        match &self.bot {
            _ if self.stopped => "station stopped".into(),
            _ if self.no_api => "station not answering yet".into(),
            None => "no bot".into(),
            Some(bot) => format!("{:?}, Mini App {:?}", bot.status, bot.mini_app),
        }
    }

    /// The code to send as `/pair <code>`, while it is still accepted.
    pub fn pairing_code(&self) -> Option<&str> {
        let code = self.bot.as_ref()?.pairing.as_ref()?;
        self.pairing_until
            .is_some_and(|until| Instant::now() < until)
            .then_some(code.code.as_str())
    }
}

/// How the station's bot is doing now, with its chats.
pub fn bot_state(target: &Target) -> anyhow::Result<BotState> {
    let conn = admin_conn(target)?;
    let status = current_helper_status(&conn)?;
    let mut state = BotState {
        has_token: script::value(&status, "token") == Some("yes"),
        linux: moon_core::station_api::linux::LinuxUpdate::parse(&status).map(Box::new),
        install_gap: super::InstallGap::of(&status),
        ..BotState::default()
    };
    if script::value(&status, "active") != Some("active") {
        state.stopped = true;
        return Ok(state);
    }
    if script::value(&status, "api") != Some("yes") {
        state.no_api = true;
        return Ok(state);
    }
    let read_at = Instant::now();
    let Answer::Status(station) = api::call(&conn, &Request::Status)? else {
        anyhow::bail!("the station answered a status request with something else");
    };
    if let Some(bot) = &station.bot {
        state.pairing_until = bot
            .pairing
            .as_ref()
            .map(|p| read_at + Duration::from_secs(p.expires_in_s));
        state.access = match api::call(&conn, &Request::AccessGet)? {
            Answer::Access(access) => Some(access),
            other => anyhow::bail!("the station answered an access request with {other:?}"),
        };
    }
    state.tape = station.tape;
    state.bot = station.bot.clone();
    state.station = Some(station);
    Ok(state)
}

/// Give the station's bot `token`: a new bot, or another token for the one it runs. A different
/// token is a different bot, and chats paired with the old one are not its chats: they are dropped
/// FIRST, so the new bot never serves them even for a moment; then the token goes in over the old
/// one (a failure there leaves the old bot, unpaired — never no bot), and the wait until it polls.
pub fn set_token(
    target: &Target,
    token: &Secret,
    change: &BotChange,
    say: &mut dyn FnMut(Progress),
) -> anyhow::Result<BotState> {
    anyhow::ensure!(!token.is_empty(), "the token is empty");
    if bot_state(target)?.has_token {
        let conn = admin_conn(target)?;
        script::checked(conn.run(&script::helper("drop-pairing", &[]), &[], STEP_TIMEOUT)?)?;
        say(Progress::step(
            Step::ChatsDropped,
            "paired chats of the previous bot: dropped",
        ));
    }
    // Restarts the station: the new token and the empty pairing take effect together.
    super::push_telegram(target, Some(token), change, false, say)?;
    wait_bot(target, say)
}

/// Move the terminal's bot to the station: its token, its paired chats with their access, and
/// `[telegram]`. The helper preserves bot fields absent from the pairing payload; this function
/// then restarts the station and waits until its bot polls — paired when chats came with it,
/// offering a pairing code when none did.
///
/// The caller suspends its own bot BEFORE this — one token, one poller — and erases its token only
/// when this returns `Ok`; on an error its own bot is what should run again, and the station's is
/// taken off here first (token, chats and `[telegram]`). When that undo fails too the error carries
/// [`StationMayStillPoll`]: the terminal's bot must then stay down, or the two poll one token.
///
/// Args:
///     target: The station's server.
///     token: The bot token.
///     pairing: The chats the terminal's bot had paired; empty when it had none.
///     notifications: Only those chats with rows in the stopped owner's store.
///     change: `[telegram]` for the station: Mini App, zone, language.
///     say: One line per step.
///
/// Returns:
///     The bot's state once it polls.
pub fn transfer_bot(
    target: &Target,
    token: &Secret,
    pairing: &Access,
    notifications: &ChatRules,
    change: &BotChange,
    say: &mut dyn FnMut(Progress),
) -> anyhow::Result<BotState> {
    anyhow::ensure!(!token.is_empty(), "the token is empty");
    let conn = admin_conn(target)?;
    let run = |command: String, stdin: &[u8]| -> anyhow::Result<String> {
        Ok(script::checked(conn.run(&command, stdin, STEP_TIMEOUT)?)?.stdout_text())
    };
    let status = current_helper_status(&conn)?;
    super::require_capability(&status, "bot_settings_merge")?;
    super::require_capability(&status, "bot_notifications")?;
    anyhow::ensure!(
        script::value(&status, "config") == Some("yes"),
        StationError::ConfigMissing
    );
    let change = &super::peer_bot_change(change, &status, say);
    // A bot already there has its own chats; handing another over would drop them.
    anyhow::ensure!(
        script::value(&status, "token") == Some("no"),
        StationError::BotAlreadyPresent
    );
    let current =
        run(script::helper("get-config", &[]), &[]).context("read the server's station.toml")?;
    // Checked before anything is written; written below over whatever the file holds by then.
    with_telegram(&current, change, false)?;
    let pairing_json = serde_json::to_vec(&Pairing {
        access: pairing,
        notification_chats: notifications,
    })
    .context("encode telegram.json")?;

    let mut start_attempted = false;
    let handed = (|| -> anyhow::Result<BotState> {
        run(script::helper("put-token", &[]), token.expose().as_bytes())
            .context("token credential")?;
        say(Progress::step(
            Step::TokenWritten,
            "bot token: credential written",
        ));
        // Stops the station and merges bot fields there before writing its owned pairing file.
        run(script::helper("put-pairing", &[]), &pairing_json).context("telegram.json")?;
        let (installed, rows) = stopped_pairing(&conn)?;
        anyhow::ensure!(
            pairing.same_chats(&installed) && &rows == notifications,
            "station pairing or notification rules differ after transfer"
        );
        say(Progress::step(
            Step::ChatsTransferred,
            format!(
                "paired chats: {} handed over",
                pairing.authorized_chat_ids.len()
            ),
        ));
        edit_config(&conn, true, |now| {
            let now = now.ok_or_else(|| anyhow::anyhow!("the station has no station.toml"))?;
            with_telegram(now, change, false).map(Some)
        })?;
        start_attempted = true;
        run(script::helper("start", &[]), &[])?;
        say(Progress::step(
            Step::BotStarted,
            "station started with the bot",
        ));
        wait_until(target, say, |state| {
            state.polling()
                && (pairing.authorized_chat_ids.is_empty() || state.paired())
                && (notifications.is_empty()
                    || state
                        .access
                        .as_ref()
                        .is_some_and(|access| access.notify.is_some()))
        })
    })();
    let Err(e) = handed else {
        return handed;
    };
    say(Progress::step(
        Step::UndoHandover,
        "hand-over failed: taking the bot off the station",
    ));
    match take_bot_off(target, &current, start_attempted) {
        Ok(()) => {
            say(Progress::step(
                Step::BotRemoved,
                "the station's bot is off again: token and chats dropped",
            ));
            Err(e)
        }
        Err(undo) => Err(e
            .context(format!(
                "the hand-over failed AND taking the bot off the station failed ({undo:#})"
            ))
            .context(StationMayStillPoll)),
    }
}

/// Wait until the station's bot polls again after its transport restarted (a change of the
/// chats' permissions): paired or offering a code, either will do.
pub fn wait_bot(target: &Target, say: &mut dyn FnMut(Progress)) -> anyhow::Result<BotState> {
    wait_until(target, say, BotState::polling)
}

/// Wait until the station, restarted with its Mini App switched `on` or off, polls again and its
/// Mini App has settled: published or failed when on, stopped when off.
pub fn wait_mini_app(
    target: &Target,
    on: bool,
    say: &mut dyn FnMut(Progress),
) -> anyhow::Result<BotState> {
    use moon_core::telegram::runtime::mini_app::MiniAppStatus;
    wait_until(target, say, |state| {
        state.polling()
            && state.bot.as_ref().is_some_and(|bot| {
                bot.mini_app_on == on
                    && match on {
                        true => matches!(
                            bot.mini_app,
                            MiniAppStatus::Tunneling { .. } | MiniAppStatus::Failed { .. }
                        ),
                        false => bot.mini_app == MiniAppStatus::Stopped,
                    }
            })
    })
}

/// A failed hand-over whose undo failed too: the station may still poll the token, so the
/// terminal's own bot must stay down until the user takes the bot off the station.
#[derive(Debug)]
pub struct StationMayStillPoll;

impl std::fmt::Display for StationMayStillPoll {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the station may still poll the bot token")
    }
}

/// Ask the station every few seconds until `done` holds, for up to [`PAIRED_WITHIN`]; a station
/// that stays stopped, or the deadline, ends it with an error.
fn wait_until(
    target: &Target,
    say: &mut dyn FnMut(Progress),
    done: impl Fn(&BotState) -> bool,
) -> anyhow::Result<BotState> {
    let deadline = Instant::now() + PAIRED_WITHIN;
    let mut last: Option<BotState> = None;
    let mut last_error = None;
    let mut stopped_looks = 0;
    loop {
        std::thread::sleep(ASK_EVERY);
        match look(target) {
            Ok(state) => {
                if done(&state) {
                    say(Progress::step(
                        Step::BotReady,
                        format!("bot: {}", state.summary()),
                    ));
                    return Ok(state);
                }
                stopped_looks = if state.stopped { stopped_looks + 1 } else { 0 };
                anyhow::ensure!(stopped_looks < STOPPED_LOOKS, StationError::BotStopped);
                last = Some(state);
            }
            Err(e) => last_error = Some(format!("{e:#}")),
        }
        if Instant::now() >= deadline {
            let seen = last
                .map(|s| s.summary())
                .or(last_error)
                .unwrap_or_else(|| "nothing".into());
            return Err(anyhow::anyhow!(StationError::BotNotReady).context(format!("last: {seen}")));
        }
    }
}

/// Retry reads of the restarted service API without requiring a Telegram bot.
/// Check the sixty-second deadline after each unsuccessful read; blocking reads may exceed it.
/// Each retry reads fresh helper/API state, tolerating transient connection failures.
pub fn wait_status(target: &Target, say: &mut dyn FnMut(Progress)) -> anyhow::Result<BotState> {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let last = match bot_state(target) {
            Ok(state) if state.station.is_some() => {
                say(Progress::step(Step::Status, "station API answering"));
                return Ok(state);
            }
            Ok(state) => state.summary(),
            Err(error) => format!("{error:#}"),
        };
        if Instant::now() >= deadline {
            anyhow::bail!("station status did not settle: {last}");
        }
        std::thread::sleep(ASK_EVERY);
    }
}

fn look(target: &Target) -> anyhow::Result<BotState> {
    // `bot_state`, not the API alone: the answer also says whether the station holds a token.
    bot_state(target)
}

/// Once the station's queue is settled, undo a hand-over on a fresh connection: `[telegram]`
/// as it was (the rest of the file as it is now), no token, no chats, and the station running
/// again.
fn take_bot_off(target: &Target, config_before: &str, start_attempted: bool) -> anyhow::Result<()> {
    let conn = admin_conn(target)?;
    if start_attempted {
        stop_for_removal(&conn, || check_queue(&conn))?;
    }
    let run = |command: String, stdin: &[u8]| -> anyhow::Result<()> {
        script::checked(conn.run(&command, stdin, STEP_TIMEOUT)?)?;
        Ok(())
    };
    let restore = || -> anyhow::Result<()> {
        let before: toml::Table = super::station_table(config_before)?;
        edit_config(&conn, true, |now| {
            let now = now.ok_or_else(|| anyhow::anyhow!("the station has no station.toml"))?;
            let mut file: toml::Table = super::station_table(now)?;
            match before.get("telegram") {
                Some(telegram) => file.insert("telegram".to_owned(), telegram.clone()),
                None => file.remove("telegram"),
            };
            Ok(Some(toml::to_string_pretty(&file)?))
        })?;
        Ok(())
    };
    let failed: Vec<String> = [
        restore(),
        run(script::helper("drop-token", &[]), &[]),
        run(script::helper("drop-pairing", &[]), &[]),
        run(script::helper("start", &[]), &[]),
    ]
    .into_iter()
    .filter_map(|r| r.err().map(|e| format!("{e:#}")))
    .collect();
    anyhow::ensure!(failed.is_empty(), "{}", failed.join("; "));
    Ok(())
}

#[cfg(test)]
mod tests;
