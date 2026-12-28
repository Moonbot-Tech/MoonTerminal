//! Replacing a core's connection key, with no failure leaving the user without a working one.
//!
//! The terminal makes the new key itself and stores it beside the confirmed one in `servers.enc`
//! (`ServerConfig::replacement_key`) BEFORE asking the core to take it, and only a connection that
//! reaches Ready decides which of the two the core takes. While neither answers, both stay stored
//! and are dialed in turn, so a core that comes back later settles the change by itself. A terminal
//! closed half-way picks the change up from the file ([`Backend::key_changes_resume`]).
//!
//! The core gives no positive answer, which is why nothing here waits for one.

mod text;
pub(crate) use text::{KeyNotice, KeyTone};

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{App, Window};
use moon_core::config::{NoReplacement, Secret, ServerConfig, replacement_for};
use moon_core::feed::ConnStatus;
use moon_core::session::CoreId;
use moon_core::session::core_update::CoreUpdatePhase;
use moon_ui::{MoonNotification, MoonWindowExt as _};

use super::core_move::MovePhase;
use crate::Backend;

/// How long the connection that carries the request may outlive it before the core counts as having
/// ignored it. The feed drops a request it could not send within 15 s and MoonProto repeats one for
/// a few round trips, so by then it has arrived or never will. A core that takes a key drops every
/// client at once, so a connection still up is a core that kept its key.
const SEND_WAIT: Duration = Duration::from_secs(30);
/// How long one key is dialed before the other gets its turn: room for two connection attempts and
/// the pause between them. A core that has begun answering is never cut off by it.
const TRY_WAIT: Duration = Duration::from_secs(40);
/// The same once each key had its turn: the core is away, and each swap starts the feed's retry
/// ladder over.
const AWAY_WAIT: Duration = Duration::from_secs(120);

/// Which of the row's two keys is meant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Which {
    Confirmed,
    Replacement,
}

impl Which {
    /// The other of the two.
    fn other(self) -> Self {
        match self {
            Self::Confirmed => Self::Replacement,
            Self::Replacement => Self::Confirmed,
        }
    }
}

/// Where a key change stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum KeyPhase {
    /// The request is on its way over the connection the confirmed key made.
    Sent { since: Instant },
    /// One of the two keys is dialed; `turns` counts the keys that already failed to connect.
    Trying {
        key: Which,
        since: Instant,
        turns: u32,
    },
    /// The core took the replacement, which is now the row's key.
    Changed,
    /// The core still takes the key it had; the replacement is dropped.
    Kept,
    /// The core takes `key`, but the settings could not be saved. The file still holds what it
    /// held, and the save is tried again.
    Unsaved {
        key: Which,
        since: Instant,
        reason: String,
    },
}

impl KeyPhase {
    /// Whether the change is still open, so another one may not start.
    pub(crate) fn open(&self) -> bool {
        !matches!(self, Self::Changed | Self::Kept)
    }

    /// Start the dialed key's wait over.
    fn wait_again(&mut self, now: Instant) {
        if let Self::Trying { since, .. } = self {
            *since = now;
        }
    }
}

/// What the core's session shows about the key it dials now.
#[derive(Clone, Copy, Debug)]
struct Seen {
    /// The connection is fully up.
    ready: bool,
    /// The core has authorised this key and is still coming up.
    accepted: bool,
}

/// What to do next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Dial(Which),
    /// Stay on this key and start its wait over: the core is coming up on it, or is switched off
    /// and will be dialed with it once it is on again.
    Stay,
    Settle(Which),
}

/// Decide the next step of a change from its phase and the session alone.
///
/// `Ready` is proof only of the key the session dials in that phase, and in `Sent` only once the
/// request has had its time. `seen` is `None` while the core is switched off here: both keys then
/// wait untried, and only a proven outcome is still saved, which takes no connection.
fn step(phase: &KeyPhase, seen: Option<Seen>, now: Instant) -> Option<Step> {
    let waited = |since: &Instant, long: Duration| now.duration_since(*since) >= long;
    if let KeyPhase::Unsaved { key, since, .. } = phase {
        return waited(since, TRY_WAIT).then_some(Step::Settle(*key));
    }
    let Some(seen) = seen else {
        return Some(Step::Stay);
    };
    match phase {
        KeyPhase::Sent { .. } if !seen.ready => Some(Step::Dial(Which::Replacement)),
        KeyPhase::Sent { since } => {
            waited(since, SEND_WAIT).then_some(Step::Settle(Which::Confirmed))
        }
        KeyPhase::Trying { key, since, turns } => {
            let long = if *turns < 2 { TRY_WAIT } else { AWAY_WAIT };
            if seen.ready {
                Some(Step::Settle(*key))
            } else if seen.accepted {
                Some(Step::Stay)
            } else {
                waited(since, long).then(|| Step::Dial(key.other()))
            }
        }
        KeyPhase::Unsaved { .. } | KeyPhase::Changed | KeyPhase::Kept => None,
    }
}

/// One core's key change.
pub(crate) struct KeyJob {
    phase: KeyPhase,
    /// The last thing the station said about being sent the new key.
    station: Option<String>,
    /// That was a refusal, so the key may be sent again.
    station_failed: bool,
}

/// Every core's key change, by core uid.
#[derive(Default)]
pub(crate) struct KeyChanges {
    jobs: HashMap<u64, KeyJob>,
    /// Moves with everything a window shows about a change, for the windows that gate repaints.
    pub(crate) revision: u64,
}

impl KeyChanges {
    /// Enter `phase` for `uid`, keeping what else is known about its change.
    fn enter(&mut self, uid: u64, phase: KeyPhase) {
        if let Some(job) = self.jobs.get_mut(&uid) {
            log::info!("key change {uid}: {}", text::log_name(&phase));
            job.phase = phase;
            self.touch();
        }
    }

    /// Begin a change of `uid` at `phase`, replacing a finished one.
    fn begin(&mut self, uid: u64, phase: KeyPhase) {
        log::info!("key change {uid}: {}", text::log_name(&phase));
        self.jobs.insert(
            uid,
            KeyJob {
                phase,
                station: None,
                station_failed: false,
            },
        );
        self.touch();
    }

    /// Tell the windows that what they show about a change moved.
    fn touch(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

/// Why a key change did not start. Nothing was stored or sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum KeyStart {
    /// This core's previous change is still undecided.
    Busy,
    /// The core is being moved to another server: the move carries the present key with it.
    Moving,
    /// An update of the core is queued or under way: it reads a dropped connection as its own.
    Updating,
    /// The core is not connected, so it cannot be told the new key.
    Offline,
    /// No key could be made to replace this one.
    NoKey(NoReplacement),
    /// The row could not be saved, so the keys would not have been kept.
    Save(String),
}

impl Backend {
    /// Make a new connection key for core `uid` and ask the core to take it. The outcome then reads
    /// from [`Backend::key_change_notice`].
    pub(crate) fn key_change_start(&mut self, uid: u64) -> Result<(), KeyStart> {
        let (core, current) = {
            let row = self.key_change_row(uid)?;
            (row.id, row.key.clone())
        };
        let replacement = replacement_for(current.expose()).map_err(KeyStart::NoKey)?;
        // Held on the old connection until the request has had its time there.
        self.session.dial_confirmed_key(core, true);
        self.key_change_store(uid, |row| row.replacement_key = Some(replacement.clone()))
            .map_err(|e| KeyStart::Save(format!("{e:#}")))?;
        let since = Instant::now();
        self.key_changes.begin(uid, KeyPhase::Sent { since });
        // A request that does not leave is settled like one the core ignored: by the connection.
        if let Err(e) = self
            .session
            .change_connection_key(core, current, replacement)
        {
            log::warn!("key change {uid}: the request was not queued: {e:#}");
        }
        Ok(())
    }

    /// Why core `uid` cannot change its key now, or `None` when it can.
    pub(crate) fn key_change_blocked(&self, uid: u64) -> Option<String> {
        self.key_change_row(uid)
            .err()
            .map(|error| text::start_error(&error))
    }

    /// Send the confirmed key of core `uid` to this terminal's station, on the user's click.
    pub(crate) fn key_change_to_station(&mut self, uid: u64, cx: &mut gpui::Context<Self>) {
        self.key_change_station_note(uid, rust_i18n::t!("key_change.station_sending").to_string());
        self.station_follow_core(uid, cx);
    }

    /// Keep the station's latest word beside the change it belongs to.
    pub(super) fn key_change_station_note(&mut self, uid: u64, line: String) {
        if let Some(job) = self.key_changes.jobs.get_mut(&uid) {
            job.station = Some(line);
            job.station_failed = false;
            self.key_changes.touch();
        }
    }

    /// Note that the station did not take the key, so that it can be sent again.
    pub(super) fn key_change_station_failed(&mut self, uid: u64) {
        if let Some(job) = self.key_changes.jobs.get_mut(&uid) {
            job.station_failed = true;
            self.key_changes.touch();
        }
    }

    /// What to show about the key change of core `uid`, if it has one.
    pub(crate) fn key_change_notice(&self, uid: u64) -> Option<KeyNotice> {
        let job = self.key_changes.jobs.get(&uid)?;
        let row = self.config.servers.iter().find(|s| s.uid == uid)?;
        let off = self.key_change_seen(row.id).is_none();
        Some(text::notice(job, off, super::station::known_cached()))
    }

    /// Forget a finished change of core `uid`, once its outcome was read and dismissed.
    pub(crate) fn key_change_dismiss(&mut self, uid: u64) {
        if self
            .key_changes
            .jobs
            .get(&uid)
            .is_some_and(|job| !job.phase.open())
        {
            self.key_changes.jobs.remove(&uid);
            self.key_changes.touch();
        }
    }

    /// Pick up the changes a previous run left undecided. The session has already started on the
    /// replacement where one is stored (`SessionManager::dial_confirmed_key`).
    pub(crate) fn key_changes_resume(&mut self) {
        let open: Vec<_> = self
            .config
            .servers
            .iter()
            .filter(|s| s.replacement_key.is_some())
            .map(|s| s.uid)
            .collect();
        for uid in open {
            let phase = KeyPhase::Trying {
                key: Which::Replacement,
                since: Instant::now(),
                turns: 0,
            };
            self.key_changes.begin(uid, phase);
        }
    }

    /// Move every open change on; returns whether any moved. Costs nothing while there is none.
    pub(super) fn key_changes_tick(&mut self) -> bool {
        if self.key_changes.jobs.is_empty() {
            return false;
        }
        let before = self.key_changes.revision;
        let now = Instant::now();
        let open: Vec<_> = self
            .key_changes
            .jobs
            .iter()
            .filter(|(_, job)| job.phase.open())
            .map(|(uid, job)| (*uid, job.phase.clone()))
            .collect();
        for (uid, phase) in open {
            let row = self.config.servers.iter().find(|s| s.uid == uid);
            // The user typed another key into the row, or deleted it: the change is void.
            let Some(core) = row.filter(|s| s.replacement_key.is_some()).map(|s| s.id) else {
                self.key_changes.jobs.remove(&uid);
                self.key_changes.touch();
                continue;
            };
            match step(&phase, self.key_change_seen(core), now) {
                Some(Step::Dial(key)) => {
                    let turns = match phase {
                        KeyPhase::Trying { turns, .. } => turns + 1,
                        _ => 0,
                    };
                    self.key_change_dial(uid, core, key, turns);
                }
                Some(Step::Stay) => {
                    if let Some(job) = self.key_changes.jobs.get_mut(&uid) {
                        job.phase.wait_again(now);
                    }
                }
                Some(Step::Settle(key)) => self.key_change_settle(uid, core, key),
                None => {}
            }
        }
        self.key_changes.revision != before
    }

    /// Note that the outcome `key` could not be saved, to be tried again.
    fn key_change_unsaved(&mut self, uid: u64, key: Which, error: &anyhow::Error) {
        log::warn!(
            "key change {uid}: the outcome was not saved: {}",
            moon_core::config::save_error_for_log(error)
        );
        self.key_changes.enter(
            uid,
            KeyPhase::Unsaved {
                key,
                since: Instant::now(),
                reason: format!("{error:#}"),
            },
        );
    }

    /// The row of core `uid`, when a change of its key may start now.
    fn key_change_row(&self, uid: u64) -> Result<&ServerConfig, KeyStart> {
        let row = self
            .config
            .servers
            .iter()
            .find(|s| s.uid == uid)
            .ok_or(KeyStart::Offline)?;
        if row.replacement_key.is_some() {
            return Err(KeyStart::Busy);
        }
        if let Some(engaged) = self.key_change_engaged(row) {
            return Err(engaged);
        }
        if !self.key_change_seen(row.id).is_some_and(|seen| seen.ready) {
            return Err(KeyStart::Offline);
        }
        Ok(row)
    }

    /// What else the core of `row` is busy with that a key change would break, if anything.
    pub(crate) fn key_change_engaged(&self, row: &ServerConfig) -> Option<KeyStart> {
        let moving = self.core_moves.get(row.uid).map(|job| &job.phase);
        engaged(moving, self.session.core_update_phase(row.id))
    }

    /// Read what the session shows about the key it dials for `core`, or `None` when the core is
    /// switched off here and has no session.
    fn key_change_seen(&self, core: CoreId) -> Option<Seen> {
        let data = self.session.store().core(core)?;
        Some(Seen {
            ready: data.status == ConnStatus::Ready,
            // The init steps run only on an authorised connection.
            accepted: data.startup.current_step.is_some() || data.startup.progress_pair().0 > 0,
        })
    }

    /// Dial `key` over a fresh connection.
    fn key_change_dial(&mut self, uid: u64, core: CoreId, key: Which, turns: u32) {
        self.session
            .dial_confirmed_key(core, key == Which::Confirmed);
        // The rows are as they were; only the key to dial changes.
        let reports = self.reports.as_ref().map(|h| &h.tx);
        self.session.reconcile(&self.config, reports);
        self.key_changes.enter(
            uid,
            KeyPhase::Trying {
                key,
                since: Instant::now(),
                turns,
            },
        );
    }

    /// The core takes `key`: make it the row's only one.
    fn key_change_settle(&mut self, uid: u64, core: CoreId, key: Which) {
        if let Err(e) = self.key_change_store(uid, |row| settle_row(row, key)) {
            self.key_change_unsaved(uid, key, &e);
            return;
        }
        // One key is left, so the choice between two goes; the connection that proved it stays.
        self.session.dial_confirmed_key(core, false);
        let phase = match key {
            Which::Replacement => {
                // An open Settings window holds the replaced key in its field, and the command
                // window may be showing it.
                self.core_cmds.forget_key(uid);
                self.servers_changed_outside = self.servers_changed_outside.wrapping_add(1);
                KeyPhase::Changed
            }
            Which::Confirmed => KeyPhase::Kept,
        };
        self.key_changes.enter(uid, phase);
    }

    /// Edit the row of core `uid` in the saved settings, on disk first. An open Settings draft
    /// follows as long as it still holds the same key, or saving it would bring the replaced one
    /// back; a key the user typed there meanwhile is left alone, and voids the change when saved
    /// ([`keep_open_changes`]).
    fn key_change_store(
        &mut self,
        uid: u64,
        edit: impl FnOnce(&mut ServerConfig),
    ) -> anyhow::Result<()> {
        let mut candidate = self.config.clone();
        let row = candidate
            .servers
            .iter_mut()
            .find(|s| s.uid == uid)
            .ok_or_else(|| anyhow::anyhow!("the core is no longer in the settings"))?;
        let before = row.key.clone();
        edit(row);
        let now = row.key.clone();
        self.finish_pending_persistence();
        candidate.save()?;
        self.config = candidate;
        if let Some(preview) = self.preview.as_mut() {
            follow_key(&mut preview.servers, uid, &before, &now);
        }
        Ok(())
    }
}

/// Whether a move or an update holds the core. A move carries the key it started with, and an
/// update takes the dropped link for the core leaving to update; a queued one may be sent at any
/// moment of the change.
fn engaged(moving: Option<&MovePhase>, update: Option<&CoreUpdatePhase>) -> Option<KeyStart> {
    if moving.is_some_and(MovePhase::busy) {
        Some(KeyStart::Moving)
    } else if update.is_some_and(|phase| !matches!(phase, CoreUpdatePhase::Done(_))) {
        Some(KeyStart::Updating)
    } else {
        None
    }
}

/// Start the key change the user confirmed in `window`, or say there why it did not start.
pub(crate) fn start_or_say(b: &mut Backend, uid: u64, window: &mut Window, cx: &mut App) {
    if let Err(error) = b.key_change_start(uid) {
        window.push_notification(MoonNotification::warning(text::start_error(&error)), cx);
    }
}

/// Hand the open key changes of `saved` to the Settings draft about to replace it. A draft is
/// edited over minutes and never owns them: taking its own copy would drop a replacement stored
/// since it was opened, which may be the only key its core still takes. A row whose key the user
/// changed has nothing left to decide.
pub(crate) fn keep_open_changes(draft: &mut [ServerConfig], saved: &[ServerConfig]) {
    for row in draft {
        row.replacement_key = saved
            .iter()
            .find(|s| s.uid == row.uid && s.key.expose() == row.key.expose())
            .and_then(|s| s.replacement_key.clone());
    }
}

/// Give the draft row of core `uid` the key its saved row now has, unless the user typed another
/// one there than the saved row had `before`.
fn follow_key(draft: &mut [ServerConfig], uid: u64, before: &Secret, now: &Secret) {
    for row in draft {
        if row.uid == uid && row.key.expose() == before.expose() {
            row.key = now.clone();
        }
    }
}

/// Leave the row with `key` alone.
fn settle_row(row: &mut ServerConfig, key: Which) {
    let replacement = row.replacement_key.take();
    if key == Which::Replacement
        && let Some(replacement) = replacement
    {
        row.key = replacement;
    }
}

#[cfg(test)]
mod tests;
