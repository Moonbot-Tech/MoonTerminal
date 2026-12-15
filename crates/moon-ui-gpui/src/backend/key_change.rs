//! Replacing a core's connection key, with no failure leaving the user without a working one.
//!
//! Two ways in. A core this terminal has a server login for makes the new key itself
//! ([`Backend::key_change_on_server`]); for any other core the user pastes a key made in MoonBot
//! ([`Backend::key_change_paste`]). From there the two are one: the replacement is stored beside
//! the confirmed key in `servers.enc` ([`KeyChange`]) BEFORE anything depends on it, and only a
//! connection that reaches Ready decides which of them the core takes. While neither answers, both
//! stay stored and are dialed in turn, so a core that comes back later settles the change by
//! itself. A terminal closed half-way picks the change up from the file
//! ([`Backend::key_changes_resume`]).
//!
//! A core asked over MoonProto gives no positive answer, which is why nothing here waits for one.

mod text;
pub(crate) use text::{KeyNotice, KeyTone, start_error};

use std::collections::HashMap;
use std::time::{Duration, Instant};

use moon_core::config::{
    KeyChange, KeyRefusal, Secret, ServerConfig, check_replacement, parse_endpoint_override,
    same_connection_key, target_from_key,
};
use moon_core::feed::ConnStatus;
use moon_core::session::CoreId;
use moon_remote::core_cmds::Cmd;
use moon_remote::script::STEP_TIMEOUT;
use zeroize::Zeroizing;

use super::core_cmds::{CmdArgs, CmdError, CmdPhase, CmdRequest, core_host_port};
use crate::Backend;

/// How long the connection that carries the request may outlive it before the core counts as having
/// ignored it. A core that takes a key drops every client at once, and MoonProto reports a silent
/// link within seconds, so a connection still up after this is a core that kept its key.
const SEND_WAIT: Duration = Duration::from_secs(30);
/// How long one key is dialed before the other gets its turn: room for two connection attempts and
/// the pause between them. A core that has begun answering is never cut off by it.
const TRY_WAIT: Duration = Duration::from_secs(40);
/// The same once each key had its turn: the core is away, and each swap starts the feed's retry
/// ladder over.
const AWAY_WAIT: Duration = Duration::from_secs(120);
/// How long a server command whose answer was lost may still reach the core. Until then the core
/// having the old key does not mean that it will keep it.
const SERVER_WAIT: Duration = STEP_TIMEOUT.saturating_add(Duration::from_secs(30));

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
    /// The server is being told to make a new key, or — `read_only` — asked which key it has.
    Asking { read_only: bool },
    /// The core was told to make a key, its answer was lost at `since`, and which key it has now is
    /// not known. The confirmed key is dialed meanwhile.
    Unread { since: Instant },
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
    /// Nothing was changed: the server command never reached the core.
    NotAsked,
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
        !matches!(self, Self::Changed | Self::Kept | Self::NotAsked)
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
    /// The core still takes this key: stay on it, and start its wait over.
    Stay,
    Settle(Which),
}

/// Decide the next step of a change from its phase and the session alone.
///
/// `Ready` is proof only of the key the session dials in that phase, and for the confirmed key only
/// once nothing can replace it any more: the request has had its time (`Sent`), or the server
/// command whose answer was lost has (`Unread`).
fn step(phase: &KeyPhase, seen: Seen, now: Instant) -> Option<Step> {
    let waited = |since: &Instant, long: Duration| now.duration_since(*since) >= long;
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
        KeyPhase::Unread { since } => {
            (seen.ready && waited(since, SERVER_WAIT)).then_some(Step::Settle(Which::Confirmed))
        }
        KeyPhase::Unsaved { key, since, .. } => {
            waited(since, TRY_WAIT).then_some(Step::Settle(*key))
        }
        KeyPhase::Asking { .. } | KeyPhase::Changed | KeyPhase::Kept | KeyPhase::NotAsked => None,
    }
}

/// One core's key change.
pub(crate) struct KeyJob {
    phase: KeyPhase,
    /// When the server fell silent about a key it was told to make: when its answer was lost, or
    /// when the change was picked up after a restart. Until then, when the change began.
    since: Instant,
    /// The core made the key on its server, rather than the user having pasted one.
    on_server: bool,
    /// What the server answered when it did not simply hand over a new key.
    reason: Option<CmdError>,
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
    fn begin(&mut self, uid: u64, phase: KeyPhase, on_server: bool) {
        log::info!("key change {uid}: {}", text::log_name(&phase));
        self.jobs.insert(
            uid,
            KeyJob {
                phase,
                since: Instant::now(),
                on_server,
                reason: None,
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
    Refused(KeyRefusal),
    /// This core's previous change is still undecided.
    Busy,
    /// The core or its group is switched off here, so no connection could confirm a key.
    Inactive,
    /// This terminal has no login to the core's server.
    NoLogin,
    /// The row could not be saved, so the keys would not have been kept.
    Save(String),
}

impl Backend {
    /// Replace the key of core `uid` with the pasted `text`.
    ///
    /// A connected core is asked to take the key. A core that is not connected is asked nothing:
    /// making a key in the core's own MoonBot cuts its clients off, so that is how the ordinary
    /// paste arrives, and dialing the new key is all there is to do.
    pub(crate) fn key_change_paste(&mut self, uid: u64, text: &str) -> Result<(), KeyStart> {
        let core = self.key_change_startable(uid)?;
        let replacement =
            check_replacement(&self.config.servers, uid, text).map_err(KeyStart::Refused)?;
        let current = self
            .config
            .servers
            .iter()
            .find(|s| s.uid == uid)
            .map(|s| s.key.clone())
            .ok_or(KeyStart::Refused(KeyRefusal::NoCurrentKey))?;
        // Held on the old connection until the request has had its time there.
        self.session.dial_confirmed_key(core, true);
        self.key_change_store(uid, |row| {
            row.key_change = Some(KeyChange::Replacement(replacement.clone()));
        })
        .map_err(|e| KeyStart::Save(format!("{e:#}")))?;
        let sent = self
            .session
            .change_connection_key(core, current, replacement)
            .is_ok();
        let since = Instant::now();
        self.key_changes.begin(uid, KeyPhase::Sent { since }, false);
        if !sent {
            self.key_change_dial(uid, core, Which::Replacement, 0);
        }
        Ok(())
    }

    /// Have core `uid` make a new key on its server, over this terminal's login to it.
    pub(crate) fn key_change_on_server(&mut self, uid: u64) -> Result<(), KeyStart> {
        let core = self.key_change_startable(uid)?;
        let host = self
            .config
            .servers
            .iter()
            .find(|s| s.uid == uid)
            .and_then(core_host_port)
            .map(|(host, _)| host)
            .ok_or(KeyStart::Refused(KeyRefusal::NoCurrentKey))?;
        if self.core_cmds_login_for(&host).is_none() {
            return Err(KeyStart::NoLogin);
        }
        self.session.dial_confirmed_key(core, true);
        // Stored before the server is asked: a terminal that dies before the answer must know on
        // its next start that its key may be dead and where the new one is.
        self.key_change_store(uid, |row| row.key_change = Some(KeyChange::Asked))
            .map_err(|e| KeyStart::Save(format!("{e:#}")))?;
        self.key_changes
            .begin(uid, KeyPhase::Asking { read_only: false }, true);
        self.key_change_ask(uid, CmdArgs::RotateKey { connect_host: host });
        Ok(())
    }

    /// Ask the server of core `uid` again which key the core has, after it would not say.
    pub(crate) fn key_change_ask_again(&mut self, uid: u64) {
        if self
            .key_changes
            .jobs
            .get(&uid)
            .is_some_and(|job| matches!(job.phase, KeyPhase::Unread { .. }))
        {
            self.key_changes
                .enter(uid, KeyPhase::Asking { read_only: true });
            self.key_change_ask(uid, CmdArgs::None);
        }
    }

    /// Queue the key command for core `uid`.
    fn key_change_ask(&mut self, uid: u64, args: CmdArgs) {
        self.core_cmds_send(
            uid,
            CmdRequest::Run {
                cmd: Cmd::RotateKey,
                args,
            },
        );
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
        Some(text::notice(job, super::station::known_cached()))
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
            .filter_map(|s| Some((s.uid, s.key_change.as_ref()?.replacement().is_some())))
            .collect();
        for (uid, stored) in open {
            if stored {
                let phase = KeyPhase::Trying {
                    key: Which::Replacement,
                    since: Instant::now(),
                    turns: 0,
                };
                self.key_changes.begin(uid, phase, false);
            } else {
                self.key_changes
                    .begin(uid, KeyPhase::Asking { read_only: true }, true);
                self.key_change_ask(uid, CmdArgs::None);
            }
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
            let Some(core) = row.filter(|s| s.key_change.is_some()).map(|s| s.id) else {
                self.key_changes.jobs.remove(&uid);
                self.key_changes.touch();
                continue;
            };
            if let KeyPhase::Asking { read_only } = phase
                && self.key_change_unanswered(uid, read_only)
            {
                continue;
            }
            match step(&phase, self.key_change_seen(core), now) {
                Some(Step::Dial(key)) => {
                    let turns = match phase {
                        KeyPhase::Trying { turns, .. } => turns + 1,
                        _ => 0,
                    };
                    self.key_change_dial(uid, core, key, turns);
                }
                Some(Step::Stay) => {
                    if let Some(job) = self.key_changes.jobs.get_mut(&uid)
                        && let KeyPhase::Trying { since, .. } = &mut job.phase
                    {
                        *since = now;
                    }
                }
                Some(Step::Settle(key)) => self.key_change_settle(uid, core, key),
                None => {}
            }
        }
        self.key_changes.revision != before
    }

    /// Settle a server question that ended with no word on the key; returns whether it had. Runs
    /// after the command queue was drained, so a command just asked for already has its phase.
    fn key_change_unanswered(&mut self, uid: u64, read_only: bool) -> bool {
        let phase = self
            .core_cmds_facts(uid)
            .and_then(|facts| facts.phases.get(&Cmd::RotateKey));
        let Some((never_asked, reason)) = ended_unanswered(phase, read_only) else {
            return false;
        };
        if let Some(job) = self.key_changes.jobs.get_mut(&uid) {
            job.reason = reason;
        }
        if never_asked {
            match self.key_change_store(uid, |row| row.key_change = None) {
                Ok(()) => self.key_changes.enter(uid, KeyPhase::NotAsked),
                Err(e) => self.key_change_unsaved(uid, Which::Confirmed, &e),
            }
        } else {
            self.key_change_unread(uid);
        }
        true
    }

    /// Apply the server's word on the key core `uid` has now.
    pub(super) fn key_change_answered(
        &mut self,
        uid: u64,
        active: Option<Zeroizing<String>>,
        error: Option<CmdError>,
    ) {
        let Some(job) = self.key_changes.jobs.get_mut(&uid) else {
            return;
        };
        let final_word = answer_is_final(&job.phase, error.as_ref(), job.since.elapsed());
        job.reason = error;
        let Some(row) = self
            .config
            .servers
            .iter()
            .find(|s| s.uid == uid)
            .filter(|s| matches!(s.key_change, Some(KeyChange::Asked)))
        else {
            return;
        };
        let core = row.id;
        let (key, address) = match answer(row, active.as_ref().map(|key| key.as_str())) {
            Answer::Unread => return self.key_change_unread(uid),
            Answer::Same if final_word => {
                return self.key_change_settle(uid, core, Which::Confirmed);
            }
            Answer::Same => return self.key_change_unread(uid),
            Answer::New { key, address } => (key, address),
        };
        // A key shown on the window's page is the one just replaced.
        self.core_cmds.forget_key(uid);
        let stored = self.key_change_store(uid, |row| {
            row.key_change = Some(KeyChange::Replacement(key.clone()));
            if let Some(address) = &address {
                row.endpoint_override = address.clone();
            }
        });
        match stored {
            Ok(()) => self.key_change_dial(uid, core, Which::Replacement, 0),
            // The key is still on the server, and the row still says to look there.
            Err(e) => {
                log::warn!("key change {uid}: the new key was not stored: {e:#}");
                if let Some(job) = self.key_changes.jobs.get_mut(&uid) {
                    job.reason = Some(CmdError::Refused(format!("{e:#}")));
                }
                self.key_change_unread(uid);
            }
        }
    }

    /// Wait on the confirmed key alone, after the server left open which key the core has. The
    /// first time over a fresh connection: the one from before the question may be dead already.
    fn key_change_unread(&mut self, uid: u64) {
        let Some(job) = self.key_changes.jobs.get_mut(&uid) else {
            return;
        };
        let first = job.phase == KeyPhase::Asking { read_only: false };
        if first {
            // Counted from here, not from the click: the command may have started only just now.
            job.since = Instant::now();
        }
        let since = job.since;
        self.key_changes.enter(uid, KeyPhase::Unread { since });
        let core = self
            .config
            .servers
            .iter()
            .find(|s| s.uid == uid)
            .map(|s| s.id);
        if let Some(core) = core.filter(|_| first) {
            let reports = self.reports.as_ref().map(|h| &h.tx);
            self.session.reconnect(core, &self.config, reports);
        }
    }

    /// Note that the outcome `key` could not be saved, to be tried again.
    fn key_change_unsaved(&mut self, uid: u64, key: Which, error: &anyhow::Error) {
        log::warn!("key change {uid}: the outcome was not saved: {error:#}");
        self.key_changes.enter(
            uid,
            KeyPhase::Unsaved {
                key,
                since: Instant::now(),
                reason: format!("{error:#}"),
            },
        );
    }

    /// Whether a change of `uid` may start now, and the core it is about.
    fn key_change_startable(&self, uid: u64) -> Result<CoreId, KeyStart> {
        let row = self
            .config
            .servers
            .iter()
            .find(|s| s.uid == uid)
            .ok_or(KeyStart::Refused(KeyRefusal::NoCurrentKey))?;
        if row.key_change.is_some() {
            return Err(KeyStart::Busy);
        }
        if !(row.active && self.config.group(&row.group).active) {
            return Err(KeyStart::Inactive);
        }
        Ok(row.id)
    }

    /// Read what the session shows about the key it dials for `core`.
    fn key_change_seen(&self, core: CoreId) -> Seen {
        let data = self.session.store().core(core);
        Seen {
            ready: data.is_some_and(|d| d.status == ConnStatus::Ready),
            // The init steps run only on an authorised connection.
            accepted: data.is_some_and(|d| {
                d.startup.current_step.is_some() || d.startup.progress_pair().0 > 0
            }),
        }
    }

    /// Dial `key` over a fresh connection.
    fn key_change_dial(&mut self, uid: u64, core: CoreId, key: Which, turns: u32) {
        self.session
            .dial_confirmed_key(core, key == Which::Confirmed);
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
                // An open Settings window holds the replaced key in its field.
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
        edit: impl Fn(&mut ServerConfig),
    ) -> anyhow::Result<()> {
        let mut candidate = self.config.clone();
        let before = edit_row(&mut candidate.servers, uid, None, &edit)
            .ok_or_else(|| anyhow::anyhow!("the core is no longer in the settings"))?;
        self.finish_pending_persistence();
        candidate.save()?;
        self.config = candidate;
        if let Some(preview) = self.preview.as_mut() {
            edit_row(&mut preview.servers, uid, Some(&before), &edit);
        }
        Ok(())
    }
}

/// Hand the open key changes of `saved` to the Settings draft about to replace it. A draft is
/// edited over minutes and never owns them: taking its own copy would drop a replacement stored
/// since it was opened, which may be the only key its core still takes. A row whose key the user
/// changed has nothing left to decide.
pub(crate) fn keep_open_changes(draft: &mut [ServerConfig], saved: &[ServerConfig]) {
    for row in draft {
        row.key_change = saved
            .iter()
            .find(|s| s.uid == row.uid && s.key.expose() == row.key.expose())
            .and_then(|s| s.key_change.clone());
    }
}

/// Edit the row of core `uid` — only while its key is still `expected`, when one is given — and
/// return the key it had.
fn edit_row(
    servers: &mut [ServerConfig],
    uid: u64,
    expected: Option<&Secret>,
    edit: &impl Fn(&mut ServerConfig),
) -> Option<Secret> {
    let row = servers.iter_mut().find(|s| s.uid == uid)?;
    if expected.is_some_and(|key| key.expose() != row.key.expose()) {
        return None;
    }
    let before = row.key.clone();
    edit(row);
    Some(before)
}

/// Whether a server command that has said nothing about the key is over, read from its phase:
/// `None` while it runs, otherwise whether the core is known not to have been asked, and why.
///
/// A command that failed without a word on the key never reached the core — no session, no such
/// core — so a key that was to be MADE is not, while one only asked about (`read_only`) stays
/// unknown. A command that vanished with its worker proves nothing either way.
fn ended_unanswered(phase: Option<&CmdPhase>, read_only: bool) -> Option<(bool, Option<CmdError>)> {
    match phase {
        Some(CmdPhase::Running { .. }) => None,
        Some(CmdPhase::Failed(error)) => Some((!read_only, Some(error.clone()))),
        _ => Some((false, None)),
    }
}

/// Whether the server naming the OLD key means that the core keeps it. After the command to make a
/// new one it does when that command was answered, if only with a refusal. When only asked again,
/// it does once a command that went silent `silent` ago can no longer be running.
fn answer_is_final(phase: &KeyPhase, error: Option<&CmdError>, silent: Duration) -> bool {
    match phase {
        KeyPhase::Asking { read_only: false } => !matches!(error, Some(CmdError::Ssh(_))),
        _ => silent >= SERVER_WAIT,
    }
}

/// What the server's word on the active key means for a row.
enum Answer {
    /// The server would not say.
    Unread,
    /// The core still has the row's key.
    Same,
    /// The core has another key, to be reached at `address` when the key itself leads elsewhere.
    New {
        key: Secret,
        address: Option<String>,
    },
}

/// Read the server's word on the key the core of `row` has now.
fn answer(row: &ServerConfig, active: Option<&str>) -> Answer {
    match active {
        None => Answer::Unread,
        Some(active) if same_connection_key(active, row.key.expose()) => Answer::Same,
        Some(active) => Answer::New {
            key: Secret::new(active.trim()),
            address: pinned_address(row, active),
        },
    }
}

/// Leave the row with `key` alone.
fn settle_row(row: &mut ServerConfig, key: Which) {
    let change = row.key_change.take();
    if key == Which::Replacement
        && let Some(KeyChange::Replacement(replacement)) = change
    {
        row.key = replacement;
    }
}

/// The address to type into the row so that `new` leads where its present key does, or `None` when
/// it already does. The core writes its own idea of its address into the key it makes, and that
/// may be one this terminal does not reach it at.
fn pinned_address(row: &ServerConfig, new: &str) -> Option<String> {
    let typed = parse_endpoint_override(&row.endpoint_override)
        .ok()
        .flatten();
    let dialed = target_from_key(row.key.expose(), typed.as_ref())?;
    (target_from_key(new, typed.as_ref()).as_ref() != Some(&dialed)).then(|| dialed.text())
}

#[cfg(test)]
mod tests;
