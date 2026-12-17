//! Moonbot cores on this computer (`moon_core::local_core`), as the user runs them: installed by the
//! connect wizard, then started, stopped and removed from the core's card in Settings.
//!
//! Each runs as a service of the system. By default it starts with the computer and lives without
//! the terminal; with "Stop with the terminal" ticked on its card it does not, and the terminal's
//! close, where the user closes it, stops it first (`window::quit_confirm`, [`stop_all`]). The
//! terminal's start starts every one of them that its settings have and do not keep switched off
//! ([`Backend::local_cores_open`]). A crash and the restart of an update stop nothing, and the
//! next start finds them as they were. A bench, a scripted run and a capture build never call the
//! first of these, so for them there is no core on this computer.
//!
//! A core in the settings stands on this computer when it is reached at this computer's own address
//! and at the port of a core installed here ([`Backend::local_core`]). Nothing else ties the two
//! together, and a Moonbot of the user's own is never among the installed.
//!
//! The row may leave its core: another key or address, the row or its group deleted. Nothing would
//! show that core or stop it any more, so it is stopped at once and the user is told
//! ([`Backend::sessions_reconcile`]). A row or a group that is only switched off leaves nothing: a
//! position may be open, and the core runs on until the close.
//!
//! An install is a [`NewJob`] like one on a server: it outlives the wizard's window, and opening
//! the wizard again shows where it stands. The core's row is saved before the core first starts, so
//! nothing runs here that the terminal has no key for.

#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use gpui::{AnyWindowHandle, AppContext as _, AsyncApp, Context, Entity, WeakEntity};
use moon_core::config::{ServerConfig, paths};
use moon_core::diagnostics::CORE_MOVE_TARGET;
use moon_core::feed::{ConnStatus, order_math::position_qty};
use moon_core::local_core::{self, Error, LocalCore, Package, State, Unfit};
use moon_core::session::store::CoreData;
use moon_remote::core_new::DEMO_SETTINGS;
use moon_ui::{MoonNotification, MoonWindowExt as _};
use rust_i18n::t;
use zeroize::Zeroizing;

use super::core_new::{NewJob, NewPhase, POLL};
use crate::Backend;
use crate::settings::connections::coins_text;

/// The console build of the core for Windows: where it is downloaded and the SHA-256 it must have.
/// Until there is one, the terminal offers no core on this computer to Windows users. There is no
/// core for macOS at all.
#[cfg(not(target_os = "linux"))]
const RELEASE: Option<Package<'static>> = None;
/// The core for Linux: the package a Linux server installs, which the server's own install script
/// fetches and checks.
#[cfg(target_os = "linux")]
const RELEASE: Option<Package<'static>> = Some(Package::Url {
    url: moon_remote::core_move::RELEASE_PACKAGE,
    sha256: None,
});
/// Names a local package, for development on Windows: the terminal then offers the install with it.
/// Such cores stay apart from the ones a user installed. A Linux core installs only as a server's
/// does, from its published package.
const PACKAGE_ENV: &str = "MOON_LOCAL_CORE_PACKAGE";

/// The development package, when one is named.
fn development_package() -> Option<PathBuf> {
    // A Linux core installs only from its published package, as a server's does.
    if !cfg!(windows) {
        return None;
    }
    std::env::var_os(PACKAGE_ENV).map(PathBuf::from)
}

/// The folder the cores of this computer are in.
fn root() -> PathBuf {
    match development_package() {
        Some(_) => paths::local_dev_cores_dir(),
        None => paths::local_cores_dir(),
    }
}

/// Put a new core on this computer, on Moonbot's demo settings or on its own defaults, at none of the
/// `reserved` ports. Blocks.
fn install(demo: bool, reserved: &[u16]) -> Result<(LocalCore, Zeroizing<String>), Error> {
    let development = development_package();
    let package = match (&development, RELEASE) {
        (Some(path), _) => Package::File(path),
        (None, Some(release)) => release,
        (None, None) => return Err(Error::Unsupported),
    };
    local_core::install(&root(), package, demo.then_some(DEMO_SETTINGS), reserved)
}

/// What the user does with a core on this computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LocalAct {
    Start,
    Stop,
    /// Stop, then start: the same on every system, which MoonProto's own restart is not.
    Restart,
    /// Stop, then delete with everything in its folder and take its row out of the settings.
    Remove,
}

/// What `core` does now, or why that cannot be told, in the user's language. Blocks for a moment:
/// use a background thread.
pub(crate) fn look(core: &LocalCore) -> Result<State, String> {
    core.state().map_err(|e| error_text(&e))
}

/// Stop every core installed on this computer that stops with the terminal, as many at once as
/// there are. Blocks until the last has ended or refused.
///
/// For the ends the terminal's own close never sees, the end of the Windows session and SIGTERM on
/// Linux (`startup::session_end`): a service would outlive the terminal.
#[cfg(any(windows, target_os = "linux"))]
pub(crate) fn stop_for_session_end() {
    std::thread::scope(|scope| {
        for core in local_core::installed(&root()) {
            if !core.stops_with_terminal().unwrap_or(true) {
                continue;
            }
            scope.spawn(move || {
                if let Err(e) = core.stop() {
                    log::warn!(target: CORE_MOVE_TARGET, "local core: the session ends: {e}");
                }
            });
        }
    });
}

/// The cores of this computer and what is being done with them.
#[derive(Default)]
pub(crate) struct LocalCores {
    /// This run has cores on this computer at all ([`Backend::local_cores_open`]).
    open: bool,
    /// The terminal is closing and stops them: nothing starts any more.
    leaving: bool,
    /// Every core installed here, as read at startup and changed since by this terminal.
    installed: Vec<LocalCore>,
    /// The ones of them that start with the computer and live without the terminal, by folder: the
    /// service manager's answer, read with them, read again with the tray's look at them, and
    /// changed since by this terminal. The close reads this rather than ask the system whether each
    /// lives on while the window waits.
    lives_on: HashSet<PathBuf>,
    /// The cores whose start with the computer is being changed now, behind the administrator's
    /// prompt, by folder: one change of it at a time, and no reading of it meanwhile, as the system
    /// still gives the old answer then.
    changing: HashSet<PathBuf>,
    /// What runs now, by the core's folder: one thing at a time.
    busy: HashMap<PathBuf, Busy>,
    /// The cores the user stopped in this run or moved to a server, by folder: such a one stays down
    /// until it is started again or the terminal is.
    put_down: HashSet<PathBuf>,
    /// Moves with every change a core's card shows, except what the system alone knows.
    pub(crate) revision: u64,
}

/// What is being done with a core.
struct Busy {
    act: LocalAct,
    /// The last row that led to the core has left it; what to tell of it once it is stopped.
    left: Option<Known>,
}

/// What the user is told of a core: its name and the positions it was last seen to hold.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Known {
    name: String,
    /// The coins of its positions, one entry a position.
    coins: Vec<String>,
    /// Whether the terminal was connected to it: otherwise it may hold others.
    connected: bool,
}

impl Known {
    /// What is known of a core called `name` from `data`, what the sessions of its rows hold.
    fn new<'a>(name: &str, data: impl Iterator<Item = &'a CoreData>) -> Self {
        let connected = |data: &&CoreData| matches!(data.status, ConnStatus::Ready);
        let best = data.max_by_key(connected);
        Self {
            name: name.to_owned(),
            coins: best.map(|data| held(data).positions).unwrap_or_default(),
            connected: best.as_ref().is_some_and(connected),
        }
    }
}

/// What the cores the close stops hold, as far as it can be told.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct AtStake {
    /// The coins of the positions last seen, one entry a position.
    pub(crate) coins: Vec<String>,
    /// The running cores the terminal is not connected to, by name.
    pub(crate) unseen: Vec<String>,
}

impl AtStake {
    /// Whether there is nothing to ask about.
    pub(crate) fn is_empty(&self) -> bool {
        self.coins.is_empty() && self.unseen.is_empty()
    }
}

impl LocalCores {
    /// The cores here that `rows` lead to, each with those rows: a core saved twice is still one.
    fn led<'a>(&self, rows: &'a [ServerConfig]) -> Vec<(LocalCore, Vec<&'a ServerConfig>)> {
        let mut led: Vec<(LocalCore, Vec<&ServerConfig>)> = Vec::new();
        for row in rows {
            let Some(core) = self.of(row) else {
                continue;
            };
            match led.iter_mut().find(|(known, _)| known == core) {
                Some((_, rows)) => rows.push(row),
                None => led.push((core.clone(), vec![row])),
            }
        }
        led
    }

    /// The cores here that the rows `before` led to and the rows `now` do not.
    fn left<'a>(
        &self,
        before: &'a [ServerConfig],
        now: &[ServerConfig],
    ) -> Vec<(LocalCore, Vec<&'a ServerConfig>)> {
        let now = self.led(now);
        let mut left = self.led(before);
        left.retain(|(core, _)| !now.iter().any(|(led, _)| led == core));
        left
    }

    /// The core here that `row` leads to.
    fn of(&self, row: &ServerConfig) -> Option<&LocalCore> {
        if self.installed.is_empty() {
            return None;
        }
        let (host, port) = super::core_cmds::core_host_port(row)?;
        self.at(&host, port)
    }

    /// What is being done with `core`.
    pub(crate) fn busy(&self, core: &LocalCore) -> Option<LocalAct> {
        self.busy.get(core.dir()).map(|busy| busy.act)
    }

    /// Whether the terminal is closing and stops its cores.
    pub(crate) fn leaving(&self) -> bool {
        self.leaving
    }

    /// Take `core` for `act`; `false` when something is being done with it already, or the terminal
    /// is closing.
    fn begin(&mut self, core: &LocalCore, act: LocalAct) -> bool {
        if self.leaving || self.busy(core).is_some() {
            return false;
        }
        self.take(core, act, None);
        true
    }

    /// Take `core`, free now, for `act`.
    fn take(&mut self, core: &LocalCore, act: LocalAct, left: Option<Known>) {
        let busy = Busy { act, left };
        self.busy.insert(core.dir().to_owned(), busy);
        self.revision += 1;
    }

    /// Let `core` go. Returns what is known of it when its last row has left it meanwhile.
    fn end(&mut self, core: &LocalCore) -> Option<Known> {
        self.revision += 1;
        self.busy.remove(core.dir())?.left
    }

    /// The last row that led to `core`, of which `known` is known, has left it: take it for the stop
    /// this calls for. `false` when that is not the caller's to do: the user has stopped it, or
    /// something is being done with it, and the end of that comes back here ([`Self::end`]).
    fn abandon(&mut self, core: &LocalCore, known: Known) -> bool {
        if let Some(busy) = self.busy.get_mut(core.dir()) {
            busy.left = Some(known);
            return false;
        }
        if self.put_down.contains(core.dir()) {
            return false;
        }
        self.take(core, LocalAct::Stop, Some(known));
        true
    }

    /// Record `core`, new here or moved to another port.
    fn keep(&mut self, core: LocalCore) {
        self.installed.retain(|known| known.dir() != core.dir());
        self.installed.push(core);
    }

    /// Drop `core`, whatever port it was known at.
    fn forget(&mut self, core: &LocalCore) {
        self.installed.retain(|known| known.dir() != core.dir());
        self.lives_on.remove(core.dir());
    }

    /// Whether `core` starts with the computer and lives without the terminal: the close leaves it.
    pub(crate) fn lives_on(&self, core: &LocalCore) -> bool {
        self.lives_on.contains(core.dir())
    }

    /// Take `core` for a change of its start with the computer; `false` when one is under way.
    pub(crate) fn begin_change(&mut self, core: &LocalCore) -> bool {
        self.changing.insert(core.dir().to_owned())
    }

    /// The change of `core`'s start with the computer has ended, its outcome `lives_on` when it
    /// went through. A core removed meanwhile keeps no entry.
    pub(crate) fn end_change(&mut self, core: &LocalCore, lives_on: Option<bool>) {
        self.changing.remove(core.dir());
        if let Some(lives_on) = lives_on.filter(|_| !self.gone(core)) {
            self.set_lives_on(core, lives_on);
        }
    }

    /// Record whether `core` lives without the terminal.
    fn set_lives_on(&mut self, core: &LocalCore, on: bool) {
        if on {
            self.lives_on.insert(core.dir().to_owned());
        } else {
            self.lives_on.remove(core.dir());
        }
        self.revision += 1;
    }

    /// Whether `core` is no longer among the installed.
    fn gone(&self, core: &LocalCore) -> bool {
        !self.installed.iter().any(|known| known.dir() == core.dir())
    }

    /// The core reached at `host` and `port`, if it is one installed here.
    fn at(&self, host: &str, port: u16) -> Option<&LocalCore> {
        let here = is_here(host);
        self.installed
            .iter()
            .find(|core| here && core.port() == port)
    }
}

/// Whether `host` is this computer's own address, or its name for itself.
fn is_here(host: &str) -> bool {
    let ip = host.parse::<std::net::IpAddr>();
    host == "localhost" || ip.is_ok_and(|ip| ip.is_loopback())
}

/// A core on this computer that the settings lead to, as the tray shows it (`window::tray`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LocalShown {
    /// The first row that leads to it: the one the tray acts through.
    pub(crate) uid: u64,
    /// That row's name.
    pub(crate) name: String,
    pub(crate) core: LocalCore,
    /// It starts with the computer and lives without the terminal.
    pub(crate) lives_on: bool,
    /// What is being done with it now.
    pub(crate) busy: Option<LocalAct>,
}

/// What a core holds that the user has to know of before stopping it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Exposure {
    /// The coins of its open positions, one entry a position.
    pub(crate) positions: Vec<String>,
    /// Orders still waiting to be filled.
    pub(crate) orders: usize,
}

/// What core `data` holds now; `None` while the terminal is not connected to it and cannot know.
pub(crate) fn exposure(data: &CoreData) -> Option<Exposure> {
    if !matches!(data.status, ConnStatus::Ready) {
        return None;
    }
    Some(held(data))
}

/// What the terminal last saw core `data` hold, connected or not.
fn held(data: &CoreData) -> Exposure {
    let (held, waiting): (Vec<_>, Vec<_>) = data
        .orders
        .iter()
        .filter(|order| !order.job_is_done)
        .partition(|order| position_qty(order).is_some());
    Exposure {
        positions: held.into_iter().map(|order| order.coin.clone()).collect(),
        orders: waiting.len(),
    }
}

/// What went wrong with a local core and what to do next, in the user's language.
pub(crate) fn error_text(error: &Error) -> String {
    match error {
        Error::Unsupported => t!("local_core.error.unsupported"),
        Error::Unfit(unfit) => unfit_text(unfit).into(),
        Error::Declined => t!("local_core.error.declined"),
        Error::NoAdminPrompt => t!("local_core.error.no_prompt"),
        Error::Download(reason) => t!("local_core.error.download", reason = reason),
        Error::WrongChecksum => t!("local_core.error.checksum"),
        Error::BadPackage(_) => t!("local_core.error.package"),
        Error::DiskFull => t!("local_core.error.disk_full"),
        #[cfg(windows)]
        Error::Blocked(_) => t!("local_core.error.blocked"),
        // No antivirus there: the program is gone, or its folder may not run programs.
        #[cfg(not(windows))]
        Error::Blocked(_) => t!("local_core.error.blocked_linux"),
        Error::NoFreePort => t!("local_core.error.no_port"),
        Error::PortTaken(port) => t!("local_core.error.port_taken", port = port),
        Error::ConfigRefused => t!("local_core.error.config"),
        Error::Exited(code) => t!("local_core.error.exited", code = format!("{code:#x}")),
        Error::NotListening => t!("local_core.error.not_listening"),
        Error::StillRunning => t!("local_core.error.still_running"),
        Error::OutOfReach => t!("local_core.error.out_of_reach"),
        Error::BadKey => t!("local_core.error.bad_key"),
        #[cfg(windows)]
        Error::Local(reason) => t!("local_core.error.refused", reason = reason),
        #[cfg(not(windows))]
        Error::Local(reason) => t!("local_core.error.refused_linux", reason = reason),
    }
    .to_string()
}

/// Why this computer cannot run the core, in the user's language.
pub(crate) fn unfit_text(unfit: &Unfit) -> String {
    match unfit {
        Unfit::Processor(found) => t!("local_core.unfit.processor", found = found),
        Unfit::Glibc(Some(found)) => t!("local_core.unfit.glibc", found = found),
        Unfit::Glibc(None) => t!("local_core.unfit.no_glibc"),
        Unfit::NoSystemd => t!("local_core.unfit.no_systemd"),
        Unfit::NoPkexec => t!("local_core.unfit.no_pkexec"),
    }
    .to_string()
}

/// Log what the system said and word it for the user.
fn worded(error: Error) -> String {
    log::warn!(target: CORE_MOVE_TARGET, "local core: {error}");
    error_text(&error)
}

impl Backend {
    /// Find the cores on this computer and start the ones of these settings, once at startup. The
    /// window and the other cores wait for none of it.
    pub(crate) fn local_cores_open(&mut self, cx: &mut Context<Self>) {
        // There is no core for any other system.
        if !cfg!(any(windows, target_os = "linux")) {
            return;
        }
        self.local_cores.open = true;
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_spawn(async {
                    let cores = local_core::installed(&root());
                    // One the system cannot answer for is taken as stopping with the terminal: the
                    // close then asks about it rather than leave it running unseen.
                    let lives_on =
                        |core: &LocalCore| core.stops_with_terminal().is_ok_and(|on| !on);
                    let found: Vec<(LocalCore, bool)> = cores
                        .into_iter()
                        .map(|core| {
                            let lives = lives_on(&core);
                            (core, lives)
                        })
                        .collect();
                    found
                })
                .await;
            let _ = this.update(cx, |b, cx| {
                // An install may have come first.
                for (core, lives_on) in found {
                    b.local_cores.set_lives_on(&core, lives_on);
                    b.local_cores.keep(core);
                }
                b.local_cores.revision += 1;
                b.local_cores_start(LocalAct::Start, cx);
            });
        })
        .detach();
    }

    /// Whether the wizard offers a core on this computer, which [`Self::local_core_unfit`] may still
    /// keep it from installing.
    pub(crate) fn local_core_offered(&self) -> bool {
        self.local_cores.open && (RELEASE.is_some() || development_package().is_some())
    }

    /// Why this computer cannot run the core the wizard offers, in the user's language: said on
    /// the offer itself, before anything is downloaded. `None` when it can.
    pub(crate) fn local_core_unfit(&self) -> Option<String> {
        local_core::unfit().as_ref().map(unfit_text)
    }

    /// The cores the close stops, each with what is known of it: the ones the settings lead to that
    /// stop with the terminal, and the ones being stopped now because no row does any more.
    fn local_cores_ending(&self) -> Vec<(LocalCore, Known)> {
        let led = self.local_cores.led(&self.config.servers);
        let left = self.local_cores.installed.iter().filter_map(|core| {
            let left = self.local_cores.busy.get(core.dir())?.left.clone()?;
            let back = led.iter().any(|(led, _)| led == core);
            (!back).then(|| (core.clone(), left))
        });
        let known = led
            .iter()
            .filter(|(core, _)| !self.local_cores.lives_on(core))
            .map(|(core, rows)| (core.clone(), self.known(rows)));
        known.chain(left).collect()
    }

    /// The names of the cores the settings lead to that live on after the close and run now: the
    /// close leaves them running and says so. Asks the system whether each runs, which takes a
    /// moment: for the close alone, as [`Self::local_cores_at_stake`].
    pub(crate) fn local_cores_living_on(&self) -> Vec<String> {
        let led = self.local_cores.led(&self.config.servers);
        let living = led.into_iter().filter(|(core, _)| {
            self.local_cores.lives_on(core)
                && !self.local_cores.put_down.contains(core.dir())
                && !matches!(core.state(), Ok(State::Stopped))
        });
        living.map(|(_, rows)| rows[0].name.clone()).collect()
    }

    /// The cores on this computer the settings lead to, one entry a core, for the tray. Empty in a run
    /// that has none: macOS, a bench, nothing installed.
    pub(crate) fn local_cores_shown(&self) -> Vec<LocalShown> {
        let led = self.local_cores.led(&self.config.servers);
        led.into_iter()
            .map(|(core, rows)| LocalShown {
                uid: rows[0].uid,
                name: rows[0].name.clone(),
                lives_on: self.local_cores.lives_on(&core),
                busy: self.local_cores.busy(&core),
                core,
            })
            .collect()
    }

    /// What the system says now of whether each installed core lives on after the close, read
    /// where the cores' state is read anyway (the tray's look): a change made outside the terminal,
    /// or a first read that failed, is taken up here. An answer the system could not give leaves
    /// what is known as it is.
    pub(crate) async fn local_cores_reread(backend: &Entity<Backend>, cx: &mut AsyncApp) {
        let cores = cx.update(|cx| backend.read(cx).local_cores.installed.clone());
        if cores.is_empty() {
            return;
        }
        let read = cx
            .background_spawn(async move {
                let read = cores.into_iter().filter_map(|core| {
                    let stops = core.stops_with_terminal().ok()?;
                    Some((core, !stops))
                });
                read.collect::<Vec<_>>()
            })
            .await;
        cx.update(|cx| {
            backend.update(cx, |b, cx| {
                let mut changed = false;
                for (core, lives_on) in read {
                    // One changed by the terminal meanwhile is its own, and one gone is gone.
                    let busy = b.local_cores.busy(&core).is_some()
                        || b.local_cores.changing.contains(core.dir());
                    if busy
                        || b.local_cores.gone(&core)
                        || b.local_cores.lives_on(&core) == lives_on
                    {
                        continue;
                    }
                    b.local_cores.set_lives_on(&core, lives_on);
                    changed = true;
                }
                if changed {
                    cx.notify();
                }
            })
        });
    }

    /// Whether this run has a core installed on this computer at all.
    pub(crate) fn local_cores_installed(&self) -> bool {
        self.local_cores.open && !self.local_cores.installed.is_empty()
    }

    /// Whether the core on this computer of row `uid` stops with the terminal; `None` for any other
    /// core.
    pub(crate) fn local_core_stops(&self, uid: u64) -> Option<bool> {
        let core = self.local_core(uid)?;
        Some(!self.local_cores.lives_on(core))
    }

    /// Let the core on this computer of row `uid` stop with the terminal (`on`), or start with the
    /// computer and live without it. The system asks for an administrator; a refusal, or any other
    /// failure, is told in `window` and changes nothing.
    pub(crate) fn local_core_set_stops(
        &mut self,
        uid: u64,
        on: bool,
        window: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.local_core(uid).cloned() else {
            return;
        };
        // A second click while the prompt is up asks nothing more.
        if !self.local_cores.begin_change(&core) {
            return;
        }
        log::info!(target: CORE_MOVE_TARGET, "local core {uid}: stops with the terminal: {on}");
        cx.spawn(async move |this, cx| {
            let changing = core.clone();
            let done = cx
                .background_spawn(async move { changing.set_stops_with_terminal(on) })
                .await;
            let _ = this.update(cx, |b, cx| {
                b.local_cores.end_change(&core, done.is_ok().then_some(!on));
                cx.notify();
            });
            match done {
                Ok(()) => {}
                Err(e) => {
                    let note = MoonNotification::error(worded(e))
                        .title(t!("local_core.failed.stops").to_string());
                    tell(window, note, cx);
                }
            }
        })
        .detach();
    }

    /// What is known now of the core that `rows`, at least one, lead to.
    fn known(&self, rows: &[&ServerConfig]) -> Known {
        let store = self.session.store();
        let data = rows.iter().filter_map(|row| store.core(row.uid));
        Known::new(&rows[0].name, data)
    }

    /// Whether closing the terminal has a core on this computer to stop.
    pub(crate) fn local_cores_any(&self) -> bool {
        !self.local_cores_ending().is_empty()
    }

    /// What the user has to be asked about before the cores on this computer stop with the terminal.
    /// Asks the system whether a core the terminal is not connected to runs at all, which takes a
    /// moment: for the close alone.
    pub(crate) fn local_cores_at_stake(&self) -> AtStake {
        let mut at_stake = AtStake::default();
        for (core, known) in self.local_cores_ending() {
            if known.connected {
                at_stake.coins.extend(known.coins);
            } else if !matches!(core.state(), Ok(State::Stopped)) {
                at_stake.coins.extend(known.coins);
                at_stake.unseen.push(known.name);
            }
        }
        at_stake
    }

    /// The saved rows have changed from `before`: stop the cores on this computer no row leads to any
    /// more, and bring the sessions in line. Every change of a row comes through here.
    pub(crate) fn sessions_reconcile(&mut self, before: &[ServerConfig], cx: &mut Context<Self>) {
        // First the cores: what one held is known to its session, which ends here.
        let left = self.local_cores.left(before, &self.config.servers);
        let left = left.into_iter().map(|(core, rows)| {
            let known = self.known(&rows);
            (core, known)
        });
        for (core, known) in left.collect::<Vec<_>>() {
            self.local_core_left(core, known, cx);
        }
        // Which rows lead to which core, and their names, are what the tray shows of them.
        self.local_cores.revision += 1;
        let reports = self.reports.as_ref().map(|h| &h.tx);
        self.session.reconcile(&self.config, reports);
    }

    /// No row leads to `core` any more: stop it as the close would and tell the user.
    fn local_core_left(&mut self, core: LocalCore, known: Known, cx: &mut Context<Self>) {
        // One the user stopped is left stopped, but its start with the computer still goes: no row
        // would show it after the next start. One being done something with comes back here.
        let put_down = self.local_cores.put_down.contains(core.dir());
        if !self.local_cores.abandon(&core, known) {
            if put_down && self.local_cores.busy(&core).is_none() {
                self.local_core_keep_down(core, cx);
            }
            return;
        }
        let folder = core.dir().display().to_string();
        log::info!(target: CORE_MOVE_TARGET, "local core in {folder}: no row leads to it, stopping");
        cx.notify();
        cx.spawn(async move |this, cx| {
            let stopping = core.clone();
            // `false` for one that did not run: there is nothing to tell of it.
            let stopped = cx.background_spawn(async move {
                let ran = !matches!(stopping.state(), Ok(State::Stopped));
                stopping.stop().map(|()| ran)
            });
            let stopped = stopped.await;
            let left = this.update(cx, |b, cx| {
                cx.notify();
                let known = b.local_cores.end(&core)?;
                let led = b.local_cores.led(&b.config.servers);
                let back = led.iter().find(|(led, _)| led.dir() == core.dir());
                // `None` when no row leads to it any more; else the first row switched on.
                let back = back.map(|(_, rows)| b.local_row_on(rows));
                drop(led);
                if back.is_none() {
                    b.local_core_keep_down(core.clone(), cx);
                }
                if matches!(stopped, Ok(false)) {
                    return None;
                }
                let Some(uid) = back.flatten() else {
                    return Some(known);
                };
                // A row leads to it again, and it is to run as if none had left. One that did not stop
                // in time still has the request, and so it is a restart.
                b.local_core_run(uid, LocalAct::Restart, core.clone(), None, cx);
                None
            });
            let Ok(Some(known)) = left else {
                return;
            };
            let note = match stopped {
                Ok(false) => return,
                Ok(true) => {
                    log::info!(
                        target: CORE_MOVE_TARGET,
                        "local core in {folder}: stopped, last seen to hold {:?} (connected: {})",
                        known.coins, known.connected
                    );
                    MoonNotification::warning(stopped_text(&known))
                        .title(t!("local_core.left.title", name = known.name).to_string())
                }
                Err(e) => {
                    log::warn!(target: CORE_MOVE_TARGET, "local core in {folder}: not stopped: {e}");
                    // Where to find and end the process is the system's own.
                    let runs_on = if cfg!(windows) {
                        t!("local_core.left.runs_on", folder = folder)
                    } else {
                        t!("local_core.left.runs_on_linux", folder = folder)
                    };
                    MoonNotification::error(runs_on.to_string())
                        .title(t!("local_core.left.failed", name = known.name).to_string())
                }
            };
            if let Some(window) = main_window(&this, cx).await {
                tell(window, note, cx);
            }
        })
        .detach();
    }

    /// What was being done with `core` has ended. A row may have left it meanwhile.
    fn local_core_done(&mut self, core: &LocalCore, cx: &mut Context<Self>) {
        if let Some(known) = self.local_cores.end(core)
            && !self.local_cores.gone(core)
            && !self.local_core_led(core)
        {
            self.local_core_left(core.clone(), known, cx);
        }
        cx.notify();
    }

    /// Whether a saved row leads to `core`, whatever port it was known at.
    fn local_core_led(&self, core: &LocalCore) -> bool {
        let led = self.local_cores.led(&self.config.servers);
        led.iter().any(|(led, _)| led.dir() == core.dir())
    }

    /// The move of core `uid` to a server has stopped it: it stays down, at the next start of the
    /// computer too, while the server's core trades in its place.
    pub(crate) fn local_core_moved_away(&mut self, uid: u64, cx: &mut Context<Self>) {
        if let Some(core) = self.local_core(uid).cloned() {
            self.local_cores.put_down.insert(core.dir().to_owned());
            self.local_core_keep_down(core, cx);
        }
    }

    /// `core` was stopped for good, nothing leading to it any more: when it starts with the
    /// computer, it would run again at the next start with no card to show or stop it, so it stops
    /// starting with it. The system asks for an administrator; a refusal is told.
    fn local_core_keep_down(&mut self, core: LocalCore, cx: &mut Context<Self>) {
        // A move to a server leaves the core both here and through its row's change: the one
        // change asks for the administrator once.
        if !self.local_cores.lives_on(&core) || !self.local_cores.begin_change(&core) {
            return;
        }
        let folder = core.dir().display().to_string();
        log::info!(target: CORE_MOVE_TARGET, "local core in {folder}: no longer starts with the computer");
        cx.spawn(async move |this, cx| {
            let changing = core.clone();
            let done = cx
                .background_spawn(async move { changing.set_stops_with_terminal(true) })
                .await;
            let gone = this.update(cx, |b, cx| {
                b.local_cores
                    .end_change(&core, done.is_ok().then_some(false));
                cx.notify();
                b.local_cores.gone(&core)
            });
            match done {
                Ok(()) => {}
                // A core deleted meanwhile starts with nothing any more.
                Err(_) if gone.unwrap_or(true) => {}
                Err(e) => {
                    let reason = worded(e);
                    let note = MoonNotification::error(
                        t!(
                            "local_core.left.autostart",
                            folder = folder,
                            reason = reason
                        )
                        .to_string(),
                    )
                    .title(t!("local_core.failed.stops").to_string());
                    if let Some(window) = main_window(&this, cx).await {
                        tell(window, note, cx);
                    }
                }
            }
        })
        .detach();
    }

    /// The first of `rows` that is switched on together with its group.
    fn local_row_on(&self, rows: &[&ServerConfig]) -> Option<u64> {
        let on = |row: &&&ServerConfig| row.active && self.config.group(&row.group).active;
        rows.iter().find(on).map(|row| row.uid)
    }

    /// Do `act`, a start or a restart, with every core on this computer these settings connect to. A
    /// start only waits for one that runs. The user is told of a failure, having asked for nothing but
    /// the terminal.
    fn local_cores_start(&mut self, act: LocalAct, cx: &mut Context<Self>) {
        let led = self.local_cores.led(&self.config.servers);
        if !led.is_empty() {
            crate::startup::session_end::watch();
        }
        let on = led.into_iter().filter_map(|(core, rows)| {
            // A restart is for the cores the close stopped; one that lives on was left running.
            let lives_on = act == LocalAct::Restart && self.local_cores.lives_on(&core);
            let down = lives_on || self.local_cores.put_down.contains(core.dir());
            let uid = self.local_row_on(&rows).filter(|_| !down)?;
            Some((uid, core))
        });
        for (uid, core) in on.collect::<Vec<_>>() {
            self.local_core_run(uid, act, core, None, cx);
        }
    }

    /// The user stays after the terminal could not stop a core: run its cores again. The one that did
    /// not stop in time still has the request and would end on it later, so it is restarted too.
    pub(crate) fn local_cores_stay(&mut self, cx: &mut Context<Self>) {
        self.local_cores.leaving = false;
        self.local_cores_start(LocalAct::Restart, cx);
    }

    /// The ports on this computer the settings connect to already. A core here gets none of them: a
    /// row is known for its core by the port, and the Moonbot it leads to may just be closed now.
    fn local_ports(&self) -> Vec<u16> {
        self.config
            .servers
            .iter()
            .filter_map(super::core_cmds::core_host_port)
            .filter(|(host, _)| is_here(host))
            .map(|(_, port)| port)
            .collect()
    }

    /// The core on this computer the saved row `uid` connects to.
    pub(crate) fn local_core(&self, uid: u64) -> Option<&LocalCore> {
        let row = self.config.servers.iter().find(|row| row.uid == uid)?;
        self.local_cores.of(row)
    }

    /// Do `act` with the core on this computer of row `uid`. A failure is told in `window`, the one
    /// the user asked from; the terminal may be used, and that window closed, meanwhile.
    pub(crate) fn local_core_act(
        &mut self,
        uid: u64,
        act: LocalAct,
        window: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.local_core(uid).cloned() else {
            return;
        };
        self.local_core_run(uid, act, core, Some(window), cx);
    }

    /// Do `act` with `core` of row `uid`, unless something is being done with it. A failure is told
    /// in `window`, or in a main one.
    fn local_core_run(
        &mut self,
        uid: u64,
        act: LocalAct,
        core: LocalCore,
        window: Option<AnyWindowHandle>,
        cx: &mut Context<Self>,
    ) {
        if !self.local_cores.begin(&core, act) {
            return;
        }
        log::info!(target: CORE_MOVE_TARGET, "local core {uid}: {act:?}");
        cx.notify();
        cx.spawn(async move |this, cx| {
            let done = carry_out(&this, uid, act, core.clone(), cx).await;
            let _ = this.update(cx, |b, cx| {
                if act == LocalAct::Stop && done.is_ok() {
                    b.local_cores.put_down.insert(core.dir().to_owned());
                }
                b.local_core_done(&core, cx);
            });
            match done {
                Ok(()) => log::info!(target: CORE_MOVE_TARGET, "local core {uid}: {act:?} done"),
                Err(reason) => {
                    let title = match act {
                        LocalAct::Start | LocalAct::Restart => t!("local_core.failed.start"),
                        LocalAct::Stop => t!("local_core.failed.stop"),
                        LocalAct::Remove => t!("local_core.failed.remove"),
                    };
                    let window = match window {
                        Some(window) => Some(window),
                        None => main_window(&this, cx).await,
                    };
                    if let Some(window) = window {
                        let note = MoonNotification::error(reason).title(title.to_string());
                        tell(window, note, cx);
                    }
                }
            }
        })
        .detach();
    }

    /// Install a core on this computer for the connect wizard, save its row, start it and connect.
    /// `demo`: on Moonbot's demo settings.
    pub(crate) fn local_install(&mut self, demo: bool, cx: &mut Context<Self>) {
        if self.core_new.as_ref().is_some_and(|job| !job.phase.ended()) {
            return;
        }
        let reserved = self.local_ports();
        let task = cx.spawn(async move |this, cx| {
            let made = cx
                .background_spawn(async move { install(demo, &reserved) })
                .await;
            let (core, key) = match made {
                Ok(made) => made,
                Err(e) => return fail(&this, worded(e), cx),
            };
            let name = if demo {
                t!("local_core.name_demo")
            } else {
                "Moonbot".into()
            };
            let row = this.update(cx, |b, cx| {
                let uid = b.wizard_add_row(&name, &key, "", cx)?;
                // An install leaves the core starting with the computer, the default.
                b.local_cores.set_lives_on(&core, true);
                b.local_cores.keep(core.clone());
                // The row's card in Settings can be opened from here on.
                b.local_cores.begin(&core, LocalAct::Start);
                crate::startup::session_end::watch();
                if let Some(job) = b.core_new.as_mut() {
                    job.uid = Some(uid);
                }
                anyhow::Ok(uid)
            });
            let uid = match row {
                Ok(Ok(uid)) => uid,
                Ok(Err(e)) => {
                    log::warn!(target: CORE_MOVE_TARGET, "local core: the row was not saved: {e:#}");
                    // Without its row nothing would ever connect to the core or remove it.
                    // A Linux install leaves it running.
                    let left = cx
                        .background_spawn(async move { core.stop().and_then(|()| core.uninstall()) })
                        .await;
                    if let Err(e) = left {
                        log::warn!(target: CORE_MOVE_TARGET, "local core: not removed again: {e}");
                    }
                    let reason = t!("connect_wizard.row_failed", reason = format!("{e:#}"));
                    return fail(&this, reason.to_string(), cx);
                }
                // The terminal is closing.
                Err(_) => return,
            };
            bring_up(&this, uid, core, cx).await;
        });
        self.core_new = Some(NewJob::local(demo, task));
        cx.notify();
    }

    /// Start the wizard's core again and wait for it once more, after either did not work out.
    pub(crate) fn local_install_retry(&mut self, cx: &mut Context<Self>) {
        let Some(uid) = self.core_new.as_ref().and_then(|job| job.uid) else {
            return;
        };
        let Some(core) = self.local_core(uid).cloned() else {
            return;
        };
        if !self.local_cores.begin(&core, LocalAct::Start) {
            return;
        }
        let task = cx.spawn(async move |this, cx| bring_up(&this, uid, core, cx).await);
        if let Some(job) = self.core_new.as_mut() {
            job.follow(NewPhase::Starting, task);
        }
        cx.notify();
    }

    /// Take the wizard's core out of this computer again.
    pub(crate) fn local_install_remove(&mut self, cx: &mut Context<Self>) {
        let Some(uid) = self.core_new.as_ref().and_then(|job| job.uid) else {
            return;
        };
        let Some(core) = self.local_core(uid).cloned() else {
            return;
        };
        if !self.local_cores.begin(&core, LocalAct::Remove) {
            return;
        }
        let files = core.clone();
        let task = cx.spawn(async move |this, cx| {
            let done = carry_out(&this, uid, LocalAct::Remove, core, cx).await;
            let _ = this.update(cx, |b, cx| {
                b.local_core_done(&files, cx);
                if let Some(job) = b.core_new.as_mut() {
                    job.phase = match done {
                        Ok(()) => NewPhase::Removed,
                        // The core is gone; the row it left is an ordinary one, deleted from its card.
                        Err(reason) if b.local_cores.gone(&files) => {
                            log::warn!(target: CORE_MOVE_TARGET, "local core {uid}: {reason}");
                            NewPhase::Removed
                        }
                        Err(reason) => stuck(reason),
                    };
                }
                cx.notify();
            });
        });
        if let Some(job) = self.core_new.as_mut() {
            job.follow(NewPhase::Removing, task);
        }
        cx.notify();
    }
}

/// The install stopped with the core on this computer: the user tries again or removes it.
fn stuck(reason: String) -> NewPhase {
    NewPhase::Stuck {
        status: None,
        error: Some(reason),
    }
}

/// End the wizard's install: nothing of it is left on this computer.
fn fail(this: &WeakEntity<Backend>, reason: String, cx: &mut AsyncApp) {
    let _ = this.update(cx, |b, cx| {
        if let Some(job) = b.core_new.as_mut() {
            job.phase = NewPhase::Failed { reason };
        }
        cx.notify();
    });
}

/// Start the wizard's installed core, already taken for that, and wait until the terminal is
/// connected to it. A core without an exchange lets nobody in past its key, so there is nothing to
/// wait for: it is done once it runs.
async fn bring_up(this: &WeakEntity<Backend>, uid: u64, core: LocalCore, cx: &mut AsyncApp) {
    let taken = this.update(cx, |b, cx| {
        cx.notify();
        let taken = b.local_cores.busy(&core).is_some();
        if !taken {
            b.core_new = None;
        } else if let Some(job) = b.core_new.as_mut() {
            job.phase = NewPhase::Starting;
        }
        taken
    });
    // The terminal is closing. Its next start starts this core with the others, and so does the
    // user's choice to stay.
    if !matches!(taken, Ok(true)) {
        return;
    }
    let started = start(this, uid, core.clone(), cx).await;
    let _ = this.update(cx, |b, cx| {
        b.local_core_done(&core, cx);
        if let Some(job) = b.core_new.as_mut() {
            job.phase = match started {
                Ok(()) if job.demo => NewPhase::Connecting {
                    since: std::time::Instant::now(),
                },
                Ok(()) => NewPhase::Done,
                Err(reason) => stuck(reason),
            };
        }
        cx.notify();
    });
    loop {
        let waiting = this.update(cx, |b, cx| {
            if b.core_new_watch_connection() {
                cx.notify();
            }
            b.core_new
                .as_ref()
                .is_some_and(|job| matches!(job.phase, NewPhase::Connecting { .. }))
        });
        if !matches!(waiting, Ok(true)) {
            return;
        }
        cx.background_executor().timer(POLL).await;
    }
}

/// Do `act` with `core` of row `uid`. The error is worded for the user.
async fn carry_out(
    this: &WeakEntity<Backend>,
    uid: u64,
    act: LocalAct,
    core: LocalCore,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    if act != LocalAct::Start {
        let core = core.clone();
        cx.background_spawn(async move { core.stop() })
            .await
            .map_err(worded)?;
    }
    match act {
        LocalAct::Stop => Ok(()),
        LocalAct::Start | LocalAct::Restart => start(this, uid, core, cx).await,
        LocalAct::Remove => {
            let files = core.clone();
            cx.background_spawn(async move { files.uninstall() })
                .await
                .map_err(worded)?;
            this.update(cx, |b, cx| {
                b.local_cores.forget(&core);
                // The wizard may still be waiting for this core to connect.
                if b.core_new
                    .as_ref()
                    .is_some_and(|job| job.uid == Some(uid) && !job.phase.busy())
                {
                    b.core_new = None;
                }
                b.wizard_drop_row(uid, cx)
            })
            .map_err(|e| format!("{e:#}"))?
            .map_err(|e| t!("local_core.error.not_saved", reason = format!("{e:#}")).to_string())
        }
    }
}

/// Start `core` of row `uid`. When another program has taken its port, the core gets a free one
/// and the row follows, and the user is not asked: the port means nothing to them. The new key is
/// saved before the core starts with it. A row that has left the core meanwhile is not brought back.
async fn start(
    this: &WeakEntity<Backend>,
    uid: u64,
    mut core: LocalCore,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let first = core.clone();
    let taken = match cx.background_spawn(async move { first.start() }).await {
        Err(Error::PortTaken(port)) => port,
        started => return finish_start(this, uid, &core, started, cx),
    };
    log::info!(target: CORE_MOVE_TARGET, "local core {uid}: port {taken} is taken, moving");
    let at_old_port = core.clone();
    let (key, reserved) = this
        .update(cx, |b, _| {
            let mut rows = b.config.servers.iter();
            let row = rows.find(|row| row.uid == uid && b.local_cores.of(row) == Some(&core));
            let key = row.map(|row| Zeroizing::new(row.key.expose().to_owned()));
            (key, b.local_ports())
        })
        .map_err(|e| format!("{e:#}"))?;
    let Some(key) = key else {
        return Err(worded(Error::PortTaken(taken)));
    };
    let old = key.clone();
    let (mut core, key) = cx
        .background_spawn(async move {
            core.stop()?;
            let key = core.move_port(&key, &reserved)?;
            Ok((core, key))
        })
        .await
        .map_err(worded)?;
    let saved = this
        .update(cx, |b, cx| {
            // The core first: a row that leads to a port no core has would have left its core.
            b.local_cores.keep(core.clone());
            let mut saved = b.wizard_set_key(uid, &key, cx);
            if saved.is_ok() && !b.local_core_led(&core) {
                // The row has an address typed in, which goes before the one in its key.
                let here = std::net::Ipv4Addr::LOCALHOST.to_string();
                saved = b.wizard_set_address(uid, &here, Some(core.port()), cx);
            }
            if saved.is_err() {
                b.local_cores.keep(at_old_port);
            }
            saved
        })
        .map_err(|e| format!("{e:#}"))?;
    if let Err(e) = saved {
        // The row still leads to the old port, and so must the core, or the two lose each other.
        let back = cx
            .background_spawn(async move { core.take_key(&old) })
            .await;
        if let Err(e) = back {
            log::warn!(target: CORE_MOVE_TARGET, "local core {uid}: the old key was not put back: {e}");
        }
        return Err(t!("local_core.error.not_saved", reason = format!("{e:#}")).to_string());
    }
    let moved = core.clone();
    let started = cx.background_spawn(async move { moved.start() }).await;
    finish_start(this, uid, &core, started, cx)
}

/// Connect to `core`, which has started, at once: the session may be waiting longer and longer
/// between its attempts by now.
fn finish_start(
    this: &WeakEntity<Backend>,
    uid: u64,
    core: &LocalCore,
    started: Result<(), Error>,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    started.map_err(worded)?;
    let _ = this.update(cx, |b, _| {
        b.local_cores.put_down.remove(core.dir());
        b.reconnect_request.push(uid);
    });
    Ok(())
}

/// What the user is told of a core that was stopped because no row leads to it: why, and what it was
/// last seen to hold.
fn stopped_text(known: &Known) -> String {
    let mut lines = vec![t!("local_core.left.body").to_string()];
    if !known.coins.is_empty() {
        let (n, coins) = (known.coins.len(), coins_text(&known.coins));
        lines.push(t!("local_core.left.positions", n = n, coins = coins).to_string());
    }
    if !known.connected {
        lines.push(t!("local_core.left.unseen").to_string());
    }
    lines.join("\n\n")
}

/// A main window to tell the user something in. A save of the settings may be opening them anew: one
/// is waited for then.
async fn main_window(this: &WeakEntity<Backend>, cx: &mut AsyncApp) -> Option<AnyWindowHandle> {
    loop {
        let (window, opening) = this
            .update(cx, |b, _| {
                let window = b.group_windows.values().next().copied();
                (window, !b.opening_group_windows.is_empty())
            })
            .ok()?;
        if window.is_some() || !opening {
            return window.map(AnyWindowHandle::from);
        }
        cx.background_executor().timer(POLL).await;
    }
}

/// Show `note` in `window` until the user has read it.
fn tell(window: AnyWindowHandle, note: MoonNotification, cx: &mut AsyncApp) {
    let _ = window.update(cx, |_, window, app| {
        window.push_notification(note.autohide(false), app);
    });
}

/// Stop every core on this computer that is this terminal's, all at once, and let nothing start any
/// more. What is being done with one of them is waited out first.
///
/// Returns:
///     What to tell the user: for each core that goes on running, its name and why.
pub(crate) async fn stop_all(backend: &Entity<Backend>, cx: &mut AsyncApp) -> Vec<String> {
    let before = cx.update(|cx| {
        backend.update(cx, |b, cx| {
            b.local_cores.leaving = true;
            b.local_cores.revision += 1;
            cx.notify();
            b.local_cores_ending()
        })
    });
    let cores = loop {
        let free = cx.update(|cx| {
            backend.update(cx, |b, _| {
                if !b.local_cores.busy.is_empty() {
                    return None;
                }
                // Read after the wait: what was waited out may have moved a core or deleted it. One
                // that no row leads to should have stopped by now, and is asked again if it has not.
                let mut cores = b.local_cores_ending();
                let left = before
                    .iter()
                    .filter(|(core, _)| !b.local_cores.gone(core) && !b.local_core_led(core));
                cores.extend(left.cloned());
                for (core, _) in &cores {
                    b.local_cores.take(core, LocalAct::Stop, None);
                }
                Some(cores)
            })
        });
        match free {
            Some(cores) => break cores,
            None => cx.background_executor().timer(POLL).await,
        }
    };
    let stops: Vec<_> = cores
        .into_iter()
        .map(|(core, known)| {
            let port = core.port();
            log::info!(target: CORE_MOVE_TARGET, "local core at {port}: the terminal closes, stopping");
            let stopping = core.clone();
            let stop = cx.background_spawn(async move { stopping.stop() });
            (core, known.name, stop)
        })
        .collect();
    let mut failed = Vec::new();
    for (core, name, stop) in stops {
        if let Err(error) = stop.await {
            failed.push(format!("{name}: {}", worded(error)));
        }
        cx.update(|cx| backend.update(cx, |b, cx| b.local_core_done(&core, cx)));
    }
    failed
}
