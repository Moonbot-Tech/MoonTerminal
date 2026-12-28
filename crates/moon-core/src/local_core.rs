//! A Moonbot core on this computer, always run as a service of the system: install it, start and
//! stop it, say whether it runs, and delete it.
//!
//! The core is Moonbot's console build: for Windows, and for Linux on x86-64 with glibc 2.38 or
//! newer, the package a Linux server gets as well ([`unfit`] says why another Linux cannot run it).
//! There is no core for macOS.
//!
//! # A core is a service
//!
//! On Linux it is installed exactly as on a server, by the server's own install script run as root
//! behind one `pkexec` prompt: the system unit `moonbot@<folder>.service`, its folder under root's
//! home, `mb`, its updates and its MoonProto restart (`sys_linux.rs`). The install lets the user
//! who installed it start and stop it without a password from then on.
//!
//! On Windows it is the service `MoonBotCore-<port>` that Moonbot's own signed installer
//! (`CoreSetup.exe`, in the core's package) makes in `%ProgramFiles%\MoonBotCore-<port>`: the
//! terminal checks the installer's signature and runs it, and the installer asks Windows for the
//! administrator itself (`sys.rs`). Its name is its MoonProto port. A start, a stop and the
//! deletion each go through one administrator's prompt and the system's own tools; its status
//! needs none, and neither does its command channel, a named pipe open to the user who installed
//! it (`pipe.rs`), through which the connect wizard gives it its exchange and keys.
//!
//! Either way the core starts with the computer and lives on without the terminal: nothing here
//! stops it unless the user asks. What says that a core runs is the service manager, never a
//! remembered process: a terminal that crashed or is being updated finds the core as it left it.
//!
//! # A stop is asked for, never forced
//!
//! [`LocalCore::stop`] asks the service manager to stop the core, which tells it to close as the
//! user closing Moonbot would, and waits for it to end. A core that does not end in two minutes is
//! reported as [`Error::StillRunning`]; Windows lets it go on running, and Linux, like the service on
//! a server, ends it then.
//!
//! Every call blocks, some of them for a minute or two: use a worker thread.

use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

#[cfg(target_os = "linux")]
use crate::core_move::key_packet::ConnectionPacket;

#[cfg(windows)]
mod pipe;
#[cfg(windows)]
mod sys;
#[cfg(target_os = "linux")]
#[path = "local_core/sys_linux.rs"]
mod sys;
#[cfg(not(any(windows, target_os = "linux")))]
#[path = "local_core/sys_other.rs"]
mod sys;
#[cfg(windows)]
mod trust;

/// The core's program at the root of its package and folder.
#[cfg(windows)]
const PROGRAM: &str = crate::moonbot_windows::EXE;
/// The core's program at the root of its package and folder.
#[cfg(not(windows))]
const PROGRAM: &str = "MoonBot";
/// The oldest glibc the Linux core runs on, as the install on a server requires it.
#[cfg(target_os = "linux")]
const GLIBC: (u32, u32) = (2, 38);
/// Ports offered to a core's MoonProto server. Clear of the ones a core opens besides it: 1999, and
/// the first free one from 2001, 2300 and 5200 on, a hundred each.
const PORTS: RangeInclusive<u16> = 5101..=5199;
/// How a core that could not open its settings or its folder exits.
const EXIT_CONFIG: u32 = 78;
/// From the start of the process to its open MoonProto port. Several seconds when measured; the rest
/// is for a cold start under an antivirus.
const START_TIMEOUT: Duration = Duration::from_secs(60);
/// From the request to the end of the process: 8 s when measured, and the core's own waits for its
/// threads add up to about a minute.
const STOP_TIMEOUT: Duration = Duration::from_secs(120);
/// How often a starting or stopping core is looked at.
const POLL: Duration = Duration::from_millis(250);

/// Where a core's program comes from.
#[derive(Clone, Copy, Debug)]
pub enum Package<'a> {
    /// A Windows package on this computer, for development; Linux refuses it.
    File(&'a Path),
    /// A Windows ZIP by file name, available from several official mirrors.
    WindowsRelease(&'a str),
    /// The Linux package URL. The server's install script fetches it and checks its `SHA256SUMS`.
    Url(&'a str),
}

/// Try the same Windows core file on each official host until the caller accepts its contents.
/// Return the last error if every host fails, keeping the caller's download or validation error.
pub fn from_windows_mirrors<T, E: std::fmt::Display>(
    file: &str,
    mut fetch: impl FnMut(&str) -> Result<T, E>,
) -> Result<T, E> {
    let [first, mirrors @ ..] = [
        "api.moonbot.pro",
        "api.moonbot.eu",
        "api.moonbot.tech",
        "api.moon-bot.com",
    ];
    let mut attempt = |host: &str| {
        fetch(&format!("https://{host}/files/win-core/{file}"))
            .inspect_err(|error| log::warn!("local core install: {host}: {error}"))
    };
    let mut result = attempt(first);
    for host in mirrors {
        if result.is_ok() {
            break;
        }
        result = attempt(host);
    }
    result
}

/// Why this Linux computer cannot run the core, which is built for x86-64 and glibc 2.38 on, and
/// runs as a service of the user's service manager.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Unfit {
    /// Another processor, by Rust's name for it.
    Processor(String),
    /// An older glibc, by its version, or no glibc at all.
    Glibc(Option<String>),
    /// No systemd: the core runs as its service, as on a server.
    NoSystemd,
    /// No `pkexec`, through which the install asks for the administrator's password.
    NoPkexec,
}

/// What a core is doing now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Its service is stopped.
    Stopped,
    /// The service is up, and its MoonProto port is not the core's own: the core is starting,
    /// stopping or restarting, or another program has the port.
    NotListening,
    /// The process runs and its MoonProto port is open. Whether it is logged in to its exchange only
    /// a connection tells.
    Listening,
}

/// A core this module installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalCore {
    dir: PathBuf,
    port: u16,
}

/// What the service manager says of a core's service.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Status {
    /// Running, starting, stopping or waiting to restart: anything but stopped.
    up: bool,
    /// The core's process, while there is one.
    pid: Option<u32>,
    /// Asked to stop and not stopped yet.
    stopping: bool,
    /// The exit code of the last run, when it ended in failure.
    failed: Option<u32>,
}

/// Who has a core's UDP port.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    not(any(windows, target_os = "linux")),
    allow(
        dead_code,
        reason = "no other system runs a core whose port anybody holds"
    )
)]
enum Holder {
    /// Nobody.
    Free,
    /// The core's own process, and nobody else.
    Core,
    /// Another program, or the core and another.
    Other,
}

/// Why something could not be done with a local core. The variant is what a caller words for the
/// user; the text inside is detail in the language of whoever produced it. No variant carries a
/// connection key.
#[derive(Debug, Serialize, Deserialize)]
pub enum Error {
    /// There is no core for this system: it is neither Windows nor Linux.
    Unsupported,
    /// The system asked for an administrator, and nobody allowed it: nothing was changed.
    Declined,
    /// Linux has no program in this session to ask for the administrator's password (no polkit
    /// agent): the change needs a desktop session that has one.
    NoAdminPrompt,
    /// The system is Linux, and this computer cannot run its core.
    Unfit(Unfit),
    /// The package could not be downloaded.
    Download(String),
    /// The package, or the settings archive, is not what a core can be made of.
    BadPackage(String),
    /// The installer in the Windows package is not signed by Moonbot: it was not run.
    Unsigned,
    /// Moonbot's Windows installer ended with this code instead of a running service: 5 without
    /// the administrator's rights, 183 when the core's folder exists already, 87 for arguments it
    /// refused, 1 for a failure of its own. A refused prompt is [`Error::Declined`].
    Setup(u32),
    /// No room for the core's files.
    DiskFull,
    /// An antivirus or a policy of this computer refused the core's program, or removed it; on
    /// Linux, the program is gone or its folder may not run programs.
    Blocked(String),
    /// Every port offered to a core is taken.
    NoFreePort,
    /// Another program has the core's port. The core itself may be running: on Linux stop it, give
    /// it another port with [`LocalCore::move_port`] and start it again; a Windows core's port is
    /// its service's name and cannot move.
    PortTaken(u16),
    /// The core could not open its settings or its folder, and ended.
    ConfigRefused,
    /// The core ended right after its start, with this exit code.
    Exited(u32),
    /// The core runs, and its port is still closed after a minute. It is left running.
    NotListening,
    /// The core runs and has to be stopped first, or it was asked to stop and goes on running.
    StillRunning,
    /// The core's service is not this user's to start or stop: another user of this computer
    /// installed it.
    OutOfReach,
    /// The key given is not a connection key.
    BadKey,
    /// Anything else the system refused.
    Local(String),
}

impl std::fmt::Display for Error {
    /// One English line for the log.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported => f.write_str("a local core needs Windows or Linux"),
            Self::Declined => f.write_str("the administrator's permission was not given"),
            Self::NoAdminPrompt => f.write_str("no polkit agent to ask for the password"),
            Self::Unfit(Unfit::NoSystemd) => f.write_str("the Linux core runs under systemd"),
            Self::Unfit(Unfit::NoPkexec) => f.write_str("the Linux core installs through pkexec"),
            Self::Unfit(Unfit::Processor(found)) => {
                write!(f, "the Linux core needs an x86-64 processor, not {found}")
            }
            Self::Unfit(Unfit::Glibc(found)) => write!(
                f,
                "the Linux core needs glibc 2.38 or newer, found {}",
                found.as_deref().unwrap_or("none")
            ),
            Self::Download(text) => write!(f, "the core was not downloaded: {text}"),
            Self::BadPackage(text) => write!(f, "not a core's package: {text}"),
            Self::Unsigned => f.write_str("the core's installer is not signed by Moonbot"),
            Self::Setup(code) => write!(f, "the core's installer ended with code {code}"),
            Self::DiskFull => f.write_str("the disk is full"),
            Self::Blocked(text) => write!(f, "{PROGRAM} was blocked or removed: {text}"),
            Self::NoFreePort => write!(f, "no free UDP port in {PORTS:?}"),
            Self::PortTaken(port) => write!(f, "another program has UDP port {port}"),
            Self::ConfigRefused => f.write_str("the core could not open its settings"),
            Self::Exited(code) => write!(f, "the core ended at once with code {code:#x}"),
            Self::NotListening => f.write_str("the core runs but does not listen"),
            Self::StillRunning => f.write_str("the core is still running"),
            Self::OutOfReach => f.write_str("the core's service is another user's"),
            Self::BadKey => f.write_str("not a connection key"),
            Self::Local(text) => f.write_str(text),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    /// Sort the system's refusals that have a name of their own out of the rest.
    #[cfg(windows)]
    fn from(e: std::io::Error) -> Self {
        match e.raw_os_error() {
            // ERROR_HANDLE_DISK_FULL, ERROR_DISK_FULL
            Some(39 | 112) => Self::DiskFull,
            // ERROR_VIRUS_INFECTED, ERROR_VIRUS_DELETED, ERROR_ACCESS_DISABLED_BY_POLICY,
            // ERROR_SYSTEM_INTEGRITY_POLICY_VIOLATION (Smart App Control)
            Some(225 | 226 | 1260 | 4551) => Self::Blocked(e.to_string()),
            // ERROR_CANCELLED: the administrator's prompt was refused.
            Some(1223) => Self::Declined,
            _ => Self::Local(e.to_string()),
        }
    }

    /// Sort the system's refusals that have a name of their own out of the rest.
    #[cfg(not(windows))]
    fn from(e: std::io::Error) -> Self {
        use std::io::ErrorKind;
        match e.kind() {
            // The answer of `sys` where there is no core. With a code it is a refusal of the system.
            ErrorKind::Unsupported if e.raw_os_error().is_none() => Self::Unsupported,
            // ENOSPC, EDQUOT
            ErrorKind::StorageFull | ErrorKind::QuotaExceeded => Self::DiskFull,
            _ => Self::Local(e.to_string()),
        }
    }
}

/// Where this system's cores are found: on Windows the folder of programs, which holds each
/// core's `MoonBotCore-<port>`; on Linux a folder of the user's own with the terminal's record of
/// each, as a core's own folder is root's.
pub fn root() -> PathBuf {
    sys::default_root()
}

/// Every core installed from `root`, by folder.
pub fn installed(root: &Path) -> Vec<LocalCore> {
    let mut cores = sys::installed(root);
    cores.sort_by(|a, b| a.dir.cmp(&b.dir));
    cores
}

/// Install a core as a service starting with the computer, at a port of [`PORTS`] that no core
/// installed from `root` has and that is not `reserved` (ports nothing has now, which a row of the
/// settings leads to). Asks for an administrator once. The core runs once this returns.
///
/// `settings` is a ZIP with `BotConfig.bcfg` and its companions at their paths inside the core's
/// folder, such as `moon_remote::core_new::DEMO_SETTINGS`; without it the core starts on its own
/// defaults, with no exchange keys.
///
/// Returns:
///     The core and, on Linux, the connection key its install handed back. A Windows core hands
///     its key over its command channel ([`LocalCore::ask`]) once its exchange is chosen.
pub fn install(
    root: &Path,
    package: Package<'_>,
    settings: Option<&[u8]>,
    reserved: &[u16],
) -> Result<(LocalCore, Option<Zeroizing<String>>), Error> {
    if cfg!(not(any(windows, target_os = "linux"))) {
        return Err(Error::Unsupported);
    }
    // Before the download: the package is tens of megabytes.
    if let Some(unfit) = unfit() {
        return Err(Error::Unfit(unfit));
    }
    sys::install(root, package, settings, reserved)
}

/// Why this computer cannot run the core of its system: `None` when it can, and wherever the
/// system decides that alone. Asked once a run: none of it changes while the terminal runs.
pub fn unfit() -> Option<Unfit> {
    #[cfg(target_os = "linux")]
    {
        static UNFIT: std::sync::OnceLock<Option<Unfit>> = std::sync::OnceLock::new();
        UNFIT
            .get_or_init(|| {
                let processor = std::env::consts::ARCH;
                if processor != "x86_64" {
                    return Some(Unfit::Processor(processor.to_owned()));
                }
                if let Some(unfit) = glibc_unfit(glibc().as_deref()) {
                    return Some(unfit);
                }
                sys::unfit()
            })
            .clone()
    }
    #[cfg(not(target_os = "linux"))]
    None
}

/// The version of the glibc this process runs on, such as `2.41`; `None` under another C library.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn glibc() -> Option<String> {
    // SAFETY: glibc returns a static NUL-terminated string.
    let version = unsafe { std::ffi::CStr::from_ptr(libc::gnu_get_libc_version()) };
    Some(version.to_string_lossy().into_owned())
}

/// The version of the glibc this process runs on: none, under another C library.
#[cfg(all(target_os = "linux", not(target_env = "gnu")))]
fn glibc() -> Option<String> {
    None
}

/// Why glibc `found` cannot run the core: it is older than [`GLIBC`], or there is none.
#[cfg(target_os = "linux")]
fn glibc_unfit(found: Option<&str>) -> Option<Unfit> {
    let number = |part: Option<&str>| part.and_then(|part| part.parse::<u32>().ok());
    let parsed = found.and_then(|found| {
        let mut parts = found.split('.');
        Some((number(parts.next())?, number(parts.next())?))
    });
    match parsed {
        Some(version) if version >= GLIBC => None,
        _ => Some(Unfit::Glibc(found.map(str::to_owned))),
    }
}

impl LocalCore {
    /// A core recorded at `dir` and `port`, for the tests of the crates that show cores.
    #[cfg(feature = "test-support")]
    pub fn fixture(dir: PathBuf, port: u16) -> Self {
        Self { dir, port }
    }

    /// The core's folder: its program, settings, databases and logs, exchange keys among them.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The UDP port of the core's MoonProto server, reached at 127.0.0.1.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// What the core is doing, asked of the system now.
    pub fn state(&self) -> Result<State, Error> {
        let status = self.status()?;
        if !status.up {
            return Ok(State::Stopped);
        }
        Ok(match sys::port_holder(self.port, status.pid)? {
            Holder::Core if !status.stopping => State::Listening,
            _ => State::NotListening,
        })
    }

    /// Start the core's service and wait until its MoonProto port is open. A core that already runs
    /// is only waited for; one that is stopping is let stop first. On Windows this asks for an
    /// administrator.
    pub fn start(&self) -> Result<(), Error> {
        let mut status = self.status()?;
        if status.stopping {
            status = self.wait_down(STOP_TIMEOUT)?;
        }
        if !status.up {
            if sys::port_holder(self.port, None)? != Holder::Free {
                return Err(Error::PortTaken(self.port));
            }
            sys::start(self)?;
        }
        self.wait_listening()
    }

    /// Ask the core's service to stop and wait until it has. A stopped core is fine. On Windows
    /// this asks for an administrator.
    ///
    /// The core cancels its entry orders, if its settings say so, and saves, as when the user closes
    /// Moonbot, and it obeys with a position open too: ask the user first.
    pub fn stop(&self) -> Result<(), Error> {
        if !self.status()?.up {
            return Ok(());
        }
        sys::stop(self)?;
        self.wait_down(STOP_TIMEOUT).map(|_| ())
    }

    /// During a move, wait for the original service and its UDP port without
    /// issuing a service stop that would bypass a pending sale.
    pub fn wait_stopped_for_move(&self, timeout: Duration) -> Result<(), Error> {
        self.wait_down(timeout)?;
        if sys::port_holder(self.port, None)? != Holder::Free {
            return Err(Error::PortTaken(self.port));
        }
        Ok(())
    }

    /// Restart the core and wait until its MoonProto port is open again. Windows asks the core over
    /// its command channel, which needs no administrator; Linux stops and starts its service, which
    /// the install let this user do.
    pub fn restart(&self) -> Result<(), Error> {
        #[cfg(windows)]
        {
            let before = self.status()?.pid;
            // A core may end before its answer is whole: whether it restarts is read from its
            // service and its port, as for any restart.
            let asked = self.ask(br#"{"command":"restart"}"#, pipe::COMMAND_TIMEOUT);
            let seen = self.wait_restarted(before);
            if let Err(e) = asked {
                if !seen {
                    return Err(e);
                }
                log::info!(
                    "local core at {}: restarting, its pipe closed: {e}",
                    self.port
                );
            }
            self.wait_listening()
        }
        #[cfg(not(windows))]
        {
            self.stop()?;
            self.start()
        }
    }

    /// Send `request`, one JSON command, over the core's command channel and return its reply:
    /// the named pipe of its process, which the core opens to the user who installed it. Waits up
    /// to `timeout` for a core that is starting or busy with another command.
    #[cfg(windows)]
    pub fn ask(&self, request: &[u8], timeout: Duration) -> Result<Zeroizing<Vec<u8>>, Error> {
        pipe::ask(self.port, request, timeout)
    }

    /// Let the core no longer start with the computer, as once it was moved to a server: its copy
    /// there trades on the same account. This asks for an administrator. Starting it again by hand
    /// does not bring the start with the computer back.
    pub fn keep_down(&self) -> Result<(), Error> {
        self.require_stopped()?;
        sys::keep_down(self)
    }

    /// The terminal's automatic start follows the service, including a completed move away.
    #[cfg(target_os = "linux")]
    pub fn auto_start_enabled(&self) -> bool {
        sys::auto_start_enabled(self)
    }

    /// Give a stopped core a free port in place of one another program took. `key` is the key the
    /// terminal has for it; the one returned differs only in the port and replaces it. `reserved` as
    /// in [`install`]. This asks for an administrator: the core's folder is not the user's to write.
    #[cfg(target_os = "linux")]
    pub fn move_port(&mut self, key: &str, reserved: &[u16]) -> Result<Zeroizing<String>, Error> {
        self.require_stopped()?;
        let packet = ConnectionPacket::parse(key).ok_or(Error::BadKey)?;
        let port = free_port(Some(&sys::default_root()), reserved)?;
        let packet = packet.with_endpoint(std::net::Ipv4Addr::LOCALHOST, port);
        let key = packet
            .export()
            .map(Zeroizing::new)
            .map_err(|e| Error::Local(format!("{e:#}")))?;
        sys::give_key(self, &key)?;
        self.port = port;
        Ok(key)
    }

    /// Give a stopped core `key` with the port in it, undoing a [`Self::move_port`] whose key could
    /// not be recorded. This asks for an administrator, as that does.
    #[cfg(target_os = "linux")]
    pub fn take_key(&mut self, key: &str) -> Result<(), Error> {
        self.require_stopped()?;
        let packet = ConnectionPacket::parse(key).ok_or(Error::BadKey)?;
        sys::give_key(self, key)?;
        self.port = packet.port;
        Ok(())
    }

    /// Stop the core and delete it with its service and everything in its folder, settings,
    /// exchange keys and trade history included. This asks for an administrator: on Windows once,
    /// for the stop and the deletion together.
    pub fn remove(self) -> Result<(), Error> {
        #[cfg(not(windows))]
        self.stop()?;
        sys::uninstall(&self)
    }

    /// What the service manager says of the core's service now.
    fn status(&self) -> Result<Status, Error> {
        sys::status(self).map_err(reach_error)
    }

    /// Wait until the started core's MoonProto port is open, or say why it is not.
    fn wait_listening(&self) -> Result<(), Error> {
        let deadline = Instant::now() + START_TIMEOUT;
        loop {
            let status = self.status()?;
            if let Some(code) = status.failed {
                return Err(ended(code));
            }
            if !status.up {
                return Err(Error::Exited(0));
            }
            match sys::port_holder(self.port, status.pid)? {
                Holder::Free => {}
                Holder::Core if !status.stopping => return Ok(()),
                Holder::Core => {}
                Holder::Other => return Err(Error::PortTaken(self.port)),
            }
            if Instant::now() >= deadline {
                return Err(Error::NotListening);
            }
            std::thread::sleep(POLL);
        }
    }

    /// Wait, a while at most, for a restart asked of the core to show: its process is another one,
    /// is stopping, or its port is closed. Returns whether it showed: a core that restarts within
    /// its own process shows none of it, and is waited for no longer.
    #[cfg(windows)]
    fn wait_restarted(&self, before: Option<u32>) -> bool {
        let deadline = Instant::now() + pipe::RESTART_SEEN;
        while Instant::now() < deadline {
            let restarted = self.status().is_ok_and(|now| {
                now.pid != before
                    || now.stopping
                    || sys::port_holder(self.port, now.pid).is_ok_and(|h| h != Holder::Core)
            });
            if restarted {
                return true;
            }
            std::thread::sleep(POLL);
        }
        false
    }

    /// Wait up to `timeout` for the service to be stopped; the status it ends in.
    fn wait_down(&self, timeout: Duration) -> Result<Status, Error> {
        let deadline = Instant::now() + timeout;
        loop {
            let status = self.status()?;
            if !status.up {
                return Ok(status);
            }
            if Instant::now() >= deadline {
                return Err(Error::StillRunning);
            }
            std::thread::sleep(POLL);
        }
    }

    /// Refuse while the core runs.
    fn require_stopped(&self) -> Result<(), Error> {
        match self.status()?.up {
            true => Err(Error::StillRunning),
            false => Ok(()),
        }
    }
}

/// What a run of the core that ended with `code` says.
fn ended(code: u32) -> Error {
    match code {
        EXIT_CONFIG => Error::ConfigRefused,
        code if Some(code) == sys::EXIT_EXEC => Error::Blocked(format!("exit code {code}")),
        code => Error::Exited(code),
    }
}

/// A port of [`PORTS`] that no program has now, no core installed from `root` was given, and is not
/// `reserved`. Only Windows and Linux install a core.
#[cfg(any(windows, target_os = "linux"))]
fn free_port(root: Option<&Path>, reserved: &[u16]) -> Result<u16, Error> {
    let mut given: Vec<u16> = root
        .map(installed)
        .unwrap_or_default()
        .iter()
        .map(LocalCore::port)
        .collect();
    given.extend(reserved);
    let taken = sys::udp_ports()?;
    PORTS
        .into_iter()
        .find(|port| !given.contains(port) && !taken.contains(port))
        .ok_or(Error::NoFreePort)
}

/// Why the service manager refused a core's service: one this user was not given the start and stop
/// of.
fn reach_error(e: std::io::Error) -> Error {
    match e.kind() {
        std::io::ErrorKind::PermissionDenied => Error::OutOfReach,
        _ => e.into(),
    }
}

#[cfg(test)]
mod tests;
