//! Moonbot cores on this computer (`moon_core::local_core`), as the user runs them: installed by the
//! connect wizard, then started, stopped and removed from the core's card in Settings and from the
//! tray.
//!
//! Each runs as a service of the system that starts with the computer and lives on without the
//! terminal: the terminal never stops one by itself, not at its close, not when the session ends,
//! not when a row stops leading to it. A core whose row is deleted runs on unseen, as a server's
//! core does; on Windows the wizard takes such a core up again instead of installing another
//! ([`adopt_or_install`]). A core moved to a server no longer starts with the computer
//! ([`Backend::local_core_moved_away`]): its copy there trades on the same account.
//!
//! A core in the settings stands on this computer when it is reached at this computer's own address
//! and at the port of a core installed here ([`Backend::local_core`]). Nothing else ties the two
//! together. A Moonbot of the user's own with windows is never among the installed; on Windows
//! every `MoonBotCore-<port>` service is, whoever ran Moonbot's installer for it.
//!
//! An install is a [`NewJob`] like one on a server: it outlives the wizard's window, and opening
//! the wizard again shows where it stands. On Linux the install hands back the core's key with it,
//! and the core's row is saved before the core is started. On Windows the install is Moonbot's own
//! signed installer, and then the same steps as on a server — the exchange, its connection key and
//! the user's keys — go over the core's pipe instead of SSH ([`Pipe`]), through the server wizard's
//! own worker steps and screens.
//!
//! On Windows a start, a stop and a deletion each ask for an administrator; a restart asks the
//! connected core over MoonProto, or the core's pipe, and asks for nobody
//! ([`Backend::local_core_restart_here`]).

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::PathBuf;

use gpui::{AnyWindowHandle, AppContext as _, AsyncApp, Context, WeakEntity};
use moon_core::config::ServerConfig;
use moon_core::diagnostics::CORE_MOVE_TARGET;
use moon_core::feed::{ConnStatus, order_math::position_qty};
use moon_core::local_core::{self, Error, LocalCore, Package, State, Unfit};
use moon_core::session::store::CoreData;
#[cfg(not(windows))]
use moon_remote::core_new::DEMO_SETTINGS;
use moon_ui::{MoonNotification, MoonWindowExt as _};
use rust_i18n::t;
#[cfg(target_os = "linux")]
use zeroize::Zeroizing;

#[cfg(not(windows))]
use super::core_new::NewJob;
use super::core_new::{NewPhase, POLL};
use crate::Backend;

/// The core for Windows: Moonbot's full package with its signed installer. No SHA-256 is pinned:
/// the terminal computes it, and the installer checks the archive by it as the administrator.
#[cfg(windows)]
const RELEASE: Option<Package<'static>> = Some(Package::Url(
    "https://api.moon-bot.com/files/win-core/MoonBot.zip",
));
/// The core for Linux: the package a Linux server installs, which the server's own install script
/// fetches and checks.
#[cfg(target_os = "linux")]
const RELEASE: Option<Package<'static>> =
    Some(Package::Url(moon_remote::core_move::RELEASE_PACKAGE));
/// There is no core for macOS.
#[cfg(not(any(windows, target_os = "linux")))]
const RELEASE: Option<Package<'static>> = None;
/// Names a local package, for development on Windows: the install then takes it instead of the
/// published one. A Linux core installs only as a server's does, from its published package.
const PACKAGE_ENV: &str = "MOON_LOCAL_CORE_PACKAGE";

/// The development package, when one is named.
fn development_package() -> Option<PathBuf> {
    // A Linux core installs only from its published package, as a server's does.
    if !cfg!(windows) {
        return None;
    }
    std::env::var_os(PACKAGE_ENV).map(PathBuf::from)
}

/// The name a new core's row gets: the demo's, or Moonbot's.
pub(crate) fn row_name(demo: bool) -> String {
    if demo {
        t!("local_core.name_demo").to_string()
    } else {
        "Moonbot".to_owned()
    }
}

/// Put a new core on this computer, on Moonbot's demo settings or on its own defaults, at none of the
/// `reserved` ports. Blocks. The Windows install goes through [`piped`] instead.
#[cfg(not(windows))]
fn install(
    demo: bool,
    reserved: &[u16],
) -> Result<(LocalCore, Option<zeroize::Zeroizing<String>>), Error> {
    let development = development_package();
    let package = match (&development, RELEASE) {
        (Some(path), _) => Package::File(path),
        (None, Some(release)) => release,
        (None, None) => return Err(Error::Unsupported),
    };
    local_core::install(
        &local_core::root(),
        package,
        demo.then_some(DEMO_SETTINGS),
        reserved,
    )
}

/// What the user does with a core on this computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LocalAct {
    Start,
    Stop,
    /// Restart: on Linux a stop and a start of the service; on Windows the core's own restart,
    /// asked over its pipe ([`Backend::local_core_restart_here`]).
    Restart,
    /// Stop, then delete with everything in its folder and take its row out of the settings.
    Remove,
}

/// What `core` does now, or why that cannot be told, in the user's language. Blocks for a moment:
/// use a background thread.
pub(crate) fn look(core: &LocalCore) -> Result<State, String> {
    core.state().map_err(|e| error_text(&e))
}

/// The cores of this computer and what is being done with them.
#[derive(Default)]
pub(crate) struct LocalCores {
    /// This run has cores on this computer at all ([`Backend::local_cores_open`]).
    open: bool,
    /// Every core installed here, as read at startup and changed since by this terminal.
    installed: Vec<LocalCore>,
    /// What runs now, by the core's folder: one thing at a time.
    busy: HashMap<PathBuf, LocalAct>,
    /// Moves with every change a core's card shows, except what the system alone knows.
    pub(crate) revision: u64,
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
        self.busy.get(core.dir()).copied()
    }

    /// Take `core` for `act`; `false` when something is being done with it already.
    fn begin(&mut self, core: &LocalCore, act: LocalAct) -> bool {
        if self.busy(core).is_some() {
            return false;
        }
        self.busy.insert(core.dir().to_owned(), act);
        self.revision += 1;
        true
    }

    /// Let `core` go.
    fn end(&mut self, core: &LocalCore) {
        self.revision += 1;
        self.busy.remove(core.dir());
    }

    /// Record `core`, new here or moved to another port.
    pub(super) fn keep(&mut self, core: LocalCore) {
        self.installed.retain(|known| known.dir() != core.dir());
        self.installed.push(core);
        self.revision += 1;
    }

    /// Drop `core`, whatever port it was known at.
    fn forget(&mut self, core: &LocalCore) {
        self.installed.retain(|known| known.dir() != core.dir());
        self.revision += 1;
    }

    /// Drop the core at `port`: the wizard deleted it.
    pub(super) fn forget_port(&mut self, port: u16) {
        self.installed.retain(|known| known.port() != port);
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
        Error::BadPackage(_) => t!("local_core.error.package"),
        Error::Unsigned => t!("local_core.error.unsigned"),
        Error::Setup(5) => t!("local_core.error.setup_rights"),
        Error::Setup(183) => t!("local_core.error.setup_taken"),
        Error::Setup(87) => t!("local_core.error.setup_args"),
        Error::Setup(1) => t!("local_core.error.setup_failed"),
        Error::Setup(code) => t!("local_core.error.setup_code", code = code),
        Error::DiskFull => t!("local_core.error.disk_full"),
        #[cfg(windows)]
        Error::Blocked(_) => t!("local_core.error.blocked"),
        // No antivirus there: the program is gone, or its folder may not run programs.
        #[cfg(not(windows))]
        Error::Blocked(_) => t!("local_core.error.blocked_linux"),
        Error::NoFreePort => t!("local_core.error.no_port"),
        // A Windows core's port is its service's name: it cannot take another.
        #[cfg(windows)]
        Error::PortTaken(port) => t!("local_core.error.port_taken_windows", port = port),
        #[cfg(not(windows))]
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
    /// Find the cores on this computer, once at startup. On Windows nothing is started: a core
    /// starts with the computer, one the user stopped stays stopped until they start it, and a start
    /// asks for an administrator. On Linux, where the install let the user start the service without
    /// a password, the cores the settings lead to are started, as before: one an older terminal left
    /// not starting with the computer runs again this way. The window and the other cores wait for
    /// none of it.
    pub(crate) fn local_cores_open(&mut self, cx: &mut Context<Self>) {
        // There is no core for any other system.
        if !cfg!(any(windows, target_os = "linux")) {
            return;
        }
        self.local_cores.open = true;
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_spawn(async { local_core::installed(&local_core::root()) })
                .await;
            let _ = this.update(cx, |b, cx| {
                // An install may have come first.
                for core in found {
                    b.local_cores.keep(core);
                }
                #[cfg(target_os = "linux")]
                b.local_cores_start(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Start every Linux core these settings lead to through a row that is switched on with its
    /// group. A failure is told in a main window.
    #[cfg(target_os = "linux")]
    fn local_cores_start(&mut self, cx: &mut Context<Self>) {
        let led = self.local_cores.led(&self.config.servers);
        let on = |row: &&&ServerConfig| row.active && self.config.group(&row.group).active;
        let starts: Vec<u64> = led
            .iter()
            .filter_map(|(_, rows)| rows.iter().find(on).map(|row| row.uid))
            .collect();
        for uid in starts {
            self.local_core_run(uid, LocalAct::Start, None, cx);
        }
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

    /// The cores on this computer the settings lead to, one entry a core, for the tray. Empty in a run
    /// that has none: macOS, a bench, nothing installed.
    pub(crate) fn local_cores_shown(&self) -> Vec<LocalShown> {
        let led = self.local_cores.led(&self.config.servers);
        led.into_iter()
            .map(|(core, rows)| LocalShown {
                uid: rows[0].uid,
                name: rows[0].name.clone(),
                busy: self.local_cores.busy(&core),
                core,
            })
            .collect()
    }

    /// Whether this run has a core installed on this computer at all.
    pub(crate) fn local_cores_installed(&self) -> bool {
        self.local_cores.open && !self.local_cores.installed.is_empty()
    }

    /// The saved rows have changed: bring the sessions in line. Every change of a row comes through
    /// here. A core on this computer that no row leads to any more is left running, as a server's
    /// core is.
    pub(crate) fn sessions_reconcile(&mut self, before: &[ServerConfig], cx: &mut Context<Self>) {
        // Which rows lead to which core, and their names, are what the tray shows of them.
        self.local_cores.revision += 1;
        cx.notify();
        let reports = self.reports.as_ref().map(|h| &h.tx);
        self.session.reconcile(&self.config, reports);
        super::report_adapters::publish_core_names(
            before,
            &self.config.servers,
            &self.report_revision,
            cx,
        );
    }

    /// What was being done with `core` has ended.
    fn local_core_done(&mut self, core: &LocalCore, cx: &mut Context<Self>) {
        self.local_cores.end(core);
        cx.notify();
    }

    /// Whether a saved row leads to `core`, whatever port it was known at. Only a Linux core moves
    /// to another port.
    #[cfg(target_os = "linux")]
    fn local_core_led(&self, core: &LocalCore) -> bool {
        let led = self.local_cores.led(&self.config.servers);
        led.iter().any(|(led, _)| led.dir() == core.dir())
    }

    /// The move of core `uid` to a server has stopped it: it must not start with the computer any
    /// more, while the server's core trades in its place on the same account. The system asks for
    /// an administrator; a refusal is told, with what is left to do.
    pub(crate) fn local_core_moved_away(&mut self, uid: u64, cx: &mut Context<Self>) {
        let Some(core) = self.local_core(uid).cloned() else {
            return;
        };
        let folder = core.dir().display().to_string();
        log::info!(target: CORE_MOVE_TARGET, "local core in {folder}: moved away, no longer starts with the computer");
        cx.spawn(async move |this, cx| {
            let done = cx.background_spawn(async move { core.keep_down() }).await;
            let Err(e) = done else {
                return;
            };
            let reason = worded(e);
            let text = t!(
                "local_core.left.autostart",
                folder = folder,
                reason = reason
            );
            let note = MoonNotification::error(text.to_string())
                .title(t!("local_core.failed.stops").to_string());
            if let Some(window) = main_window(&this, cx).await {
                tell(window, note, cx);
            }
        })
        .detach();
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

    /// Whether the restart of row `uid`'s core is this module's ([`LocalAct::Restart`]) rather than
    /// MoonProto's. On Windows a connected core restarts itself over MoonProto and one that is not
    /// connected over its pipe, neither asking for an administrator; on Linux the terminal stops and
    /// starts the service, which the install let the user do.
    pub(crate) fn local_core_restart_here(&self, uid: u64) -> bool {
        if self.local_core(uid).is_none() {
            return false;
        }
        let connected = matches!(self.session.status_map().get(&uid), Some(ConnStatus::Ready));
        !(cfg!(windows) && connected)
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
        self.local_core_run(uid, act, Some(window), cx);
    }

    /// Do `act` with the core on this computer of row `uid`, unless something is being done with
    /// it. A failure is told in `window`, or in a main window.
    fn local_core_run(
        &mut self,
        uid: u64,
        act: LocalAct,
        window: Option<AnyWindowHandle>,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.local_core(uid).cloned() else {
            return;
        };
        if !self.local_cores.begin(&core, act) {
            return;
        }
        log::info!(target: CORE_MOVE_TARGET, "local core {uid}: {act:?}");
        cx.notify();
        cx.spawn(async move |this, cx| {
            let done = carry_out(&this, uid, act, core.clone(), cx).await;
            let _ = this.update(cx, |b, cx| b.local_core_done(&core, cx));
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

    /// Install a core on this computer for the connect wizard, save its row and connect. `demo`: on
    /// Moonbot's demo settings.
    pub(crate) fn local_install(&mut self, demo: bool, cx: &mut Context<Self>) {
        if self.core_new.as_ref().is_some_and(|job| !job.phase.ended()) {
            return;
        }
        #[cfg(windows)]
        self.local_install_piped(demo, cx);
        #[cfg(not(windows))]
        self.local_install_keyed(demo, cx);
    }

    /// The Windows install: Moonbot's installer, then the server wizard's steps over the core's
    /// pipe, run by a worker thread the wizard's commands go to, as a server install's are.
    #[cfg(windows)]
    fn local_install_piped(&mut self, demo: bool, cx: &mut Context<Self>) {
        let reserved = self.local_ports();
        let package = development_package();
        let (tx, rx) = std::sync::mpsc::channel();
        let (commands, answers) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("local-core-install".into())
            .spawn(move || piped::run(demo, &reserved, package, &tx, &answers));
        if let Err(e) = spawned {
            log::warn!(target: CORE_MOVE_TARGET, "local core: the install did not start: {e}");
            return;
        }
        let here = std::net::Ipv4Addr::LOCALHOST.to_string();
        self.core_new_track(NewPhase::Installing, Some(commands), rx, here, 0, demo, cx);
        if let Some(job) = self.core_new.as_mut() {
            job.local = true;
        }
    }

    /// The Linux install: the server's script hands back the core's key, its row is saved, then
    /// the core is started and connected to.
    #[cfg(not(windows))]
    fn local_install_keyed(&mut self, demo: bool, cx: &mut Context<Self>) {
        let reserved = self.local_ports();
        let task = cx.spawn(async move |this, cx| {
            let made = cx
                .background_spawn(async move { install(demo, &reserved) })
                .await;
            let (core, key) = match made {
                Ok((core, Some(key))) => (core, key),
                Ok((core, None)) => {
                    log::warn!(target: CORE_MOVE_TARGET, "local core at {}: no key handed back", core.port());
                    let reason = worded(Error::Local("the core did not hand back a key".into()));
                    return fail(&this, reason, cx);
                }
                Err(e) => return fail(&this, worded(e), cx),
            };
            let row = this.update(cx, |b, cx| {
                let uid = b.wizard_add_row(&row_name(demo), &key, "", cx)?;
                b.local_cores.keep(core.clone());
                // The row's card in Settings can be opened from here on.
                b.local_cores.begin(&core, LocalAct::Start);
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
                    let left = cx.background_spawn(async move { core.remove() }).await;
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
#[cfg(not(windows))]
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
    // The terminal is closing.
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
    match act {
        LocalAct::Start => start(this, uid, core, cx).await,
        LocalAct::Restart => {
            let started = std::time::Instant::now();
            let _ = this.update(cx, |b, _| b.session.service_restart(uid, started, false));
            if let Err(error) = cx.background_spawn(async move { core.restart() }).await {
                let _ = this.update(cx, |b, _| b.session.service_restart(uid, started, true));
                return Err(worded(error));
            }
            connect_now(this, uid, cx);
            Ok(())
        }
        LocalAct::Stop => cx
            .background_spawn(async move { core.stop() })
            .await
            .map_err(worded),
        LocalAct::Remove => {
            let files = core.clone();
            cx.background_spawn(async move { files.remove() })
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

/// Start `core` of row `uid`. On Linux, when another program has taken its port, the core gets a
/// free one and the row follows, and the user is not asked: the port means nothing to them. The new
/// key is saved before the core starts with it. A row that has left the core meanwhile is not
/// brought back. A Windows core's port is its service's name and stays.
async fn start(
    this: &WeakEntity<Backend>,
    uid: u64,
    core: LocalCore,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let first = core.clone();
    let started = cx.background_spawn(async move { first.start() }).await;
    #[cfg(target_os = "linux")]
    if let Err(Error::PortTaken(taken)) = started {
        return move_and_start(this, uid, core, taken, cx).await;
    }
    started.map_err(worded)?;
    connect_now(this, uid, cx);
    Ok(())
}

/// Give the Linux `core` of row `uid`, whose port `taken` another program has, a free port, save
/// the row's new key, and start it there.
#[cfg(target_os = "linux")]
async fn move_and_start(
    this: &WeakEntity<Backend>,
    uid: u64,
    core: LocalCore,
    taken: u16,
    cx: &mut AsyncApp,
) -> Result<(), String> {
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
    let mut moving = core;
    let (mut core, key) = cx
        .background_spawn(async move {
            moving.stop()?;
            let key = moving.move_port(&key, &reserved)?;
            Ok((moving, key))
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
    cx.background_spawn(async move { moved.start() })
        .await
        .map_err(worded)?;
    connect_now(this, uid, cx);
    Ok(())
}

/// Connect to the core of row `uid`, which has started, at once: the session may be waiting longer
/// and longer between its attempts by now.
fn connect_now(this: &WeakEntity<Backend>, uid: u64, cx: &mut AsyncApp) {
    let _ = this.update(cx, |b, _| b.reconnect_request.push(uid));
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

/// The Windows install's worker thread: Moonbot's installer, then the server wizard's steps over
/// the core's pipe.
#[cfg(windows)]
mod piped {
    use std::net::Ipv4Addr;
    use std::path::{Path, PathBuf};
    use std::sync::mpsc;
    use std::time::Duration;

    use moon_core::diagnostics::CORE_MOVE_TARGET;
    use moon_core::local_core::{self, Error, LocalCore, Package};
    use moon_remote::core_new::{self, Ask, Channel, CoreStatus, DEMO_SETTINGS};
    use rust_i18n::t;

    use super::super::core_new::{
        Event, NewCommand, connect_on_settings_on, retry_on, set_keys_on,
    };
    use super::{RELEASE, error_text, worded};

    /// How long a core already installed is given to answer on its pipe before a new one is
    /// installed: a running core answers at once, one starting with the computer within seconds.
    const ADOPT_WAIT: Duration = Duration::from_secs(15);

    /// The pipe of a core on this computer as a command channel of the wizard's steps.
    struct Pipe {
        core: LocalCore,
        place: String,
    }

    impl Pipe {
        /// The channel of `core`.
        fn new(core: LocalCore) -> Self {
            let place = format!("the core at port {}", core.port());
            Self { core, place }
        }
    }

    impl Channel for Pipe {
        /// Send `ask` as JSON over the pipe and read the core's answer.
        fn ask(&self, ask: Ask<'_>, timeout: Duration) -> anyhow::Result<serde_json::Value> {
            let request = ask.json();
            let reply = self
                .core
                .ask(&request, timeout)
                .map_err(|e| anyhow::anyhow!(error_text(&e)))?;
            core_new::channel_reply(&reply)
        }

        fn place(&self) -> &str {
            &self.place
        }
    }

    /// Install a core, or go on with one already installed for this user, then carry out the
    /// wizard's commands until the install is removed or the backend lets go of it.
    pub(super) fn run(
        demo: bool,
        reserved: &[u16],
        package: Option<PathBuf>,
        tx: &mpsc::Sender<Event>,
        commands: &mpsc::Receiver<NewCommand>,
    ) {
        let send = |event: Event| {
            let _ = tx.send(event);
        };
        let core = match adopt_or_install(demo, reserved, package.as_deref(), &send) {
            Ok(core) => core,
            Err(e) => {
                send(Event::Failed(worded(e)));
                return;
            }
        };
        send(Event::Local(core.clone()));
        let pipe = Pipe::new(core.clone());
        let (host, port) = (Ipv4Addr::LOCALHOST, core.port());
        let dir = core.dir().display().to_string();
        let after = || -> anyhow::Result<_> {
            core_new::wait_initialized_on(&pipe, None, core_new::SETTLE_TIMEOUT)?;
            core_new::exchanges_on(&pipe)
        };
        let first = match after() {
            Ok(exchanges) => {
                send(Event::Installed { dir, exchanges });
                // A core on the demo's settings is on its way to its login already.
                if demo {
                    connect_on_settings_on(&pipe, host, port, &send)
                } else {
                    Ok(())
                }
            }
            Err(e) => {
                // The core is installed all the same: the stuck screen retries it.
                send(Event::Installed {
                    dir,
                    exchanges: Vec::new(),
                });
                Err(e)
            }
        };
        if let Err(e) = first {
            send(Event::StepFailed(format!("{e:#}")));
        }
        // A dropped channel is the backend forgetting the install.
        while let Ok(command) = commands.recv() {
            let result = match command {
                NewCommand::SetKeys { exchange, keys } => {
                    set_keys_on(&pipe, host, port, &exchange, &keys, &send)
                }
                NewCommand::Retry => retry_on(&pipe, host, port, &send),
                NewCommand::Remove => match core.clone().remove() {
                    Ok(()) => {
                        send(Event::Removed);
                        return;
                    }
                    Err(e) => Err(anyhow::anyhow!(worded(e))),
                },
                // The install ran first: the backend never sends this one.
                NewCommand::Install { .. } => Ok(()),
            };
            if let Err(e) = result {
                send(Event::StepFailed(format!("{e:#}")));
            }
        }
        log::info!(target: CORE_MOVE_TARGET, "local core install: the wizard let go of it");
    }

    /// The core to set up: one installed for this user whose port no row leads to — an install that
    /// stopped before its row was saved, or a core whose row was deleted — or else a new one at
    /// none of the `reserved` ports. Only the user who ran the installer may use a core's pipe, so
    /// one that answers is this user's.
    fn adopt_or_install(
        demo: bool,
        reserved: &[u16],
        package: Option<&Path>,
        send: &dyn Fn(Event),
    ) -> Result<LocalCore, Error> {
        let root = local_core::root();
        let unled = local_core::installed(&root)
            .into_iter()
            .filter(|core| !reserved.contains(&core.port()));
        for core in unled {
            // Only a core on the settings this install asks for: a demo install must not save a
            // core that trades for real as a demo row, nor the other way round. A core that does
            // not report its mode is not taken.
            let fits = core
                .ask(br#"{"command":"status"}"#, ADOPT_WAIT)
                .ok()
                .and_then(|reply| core_new::channel_reply(&reply).ok())
                .and_then(|reply| serde_json::from_value::<CoreStatus>(reply).ok())
                .is_some_and(|status| status.emulator == Some(demo));
            if fits {
                let port = core.port();
                log::info!(target: CORE_MOVE_TARGET, "local core at {port}: going on with its setup");
                send(Event::Line(
                    t!("local_core.line.continued", port = port).to_string(),
                ));
                return Ok(core);
            }
        }
        let package = match (package, RELEASE) {
            (Some(path), _) => Package::File(path),
            (None, Some(release)) => release,
            (None, None) => return Err(Error::Unsupported),
        };
        send(Event::Line(
            if demo {
                t!("connect_wizard.line.downloading_demo")
            } else {
                t!("connect_wizard.line.downloading")
            }
            .to_string(),
        ));
        send(Event::Line(t!("local_core.line.uac").to_string()));
        let settings = demo.then_some(DEMO_SETTINGS);
        let (core, _) = local_core::install(&root, package, settings, reserved)?;
        send(Event::Line(
            t!(
                "connect_wizard.line.installed",
                dir = core.dir().display().to_string()
            )
            .to_string(),
        ));
        Ok(core)
    }
}
