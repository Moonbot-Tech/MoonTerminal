//! A Moonbot core on this computer, always run as a service of the system: install it, give it a
//! connection key, start and stop it, say whether it runs, and choose whether it lives with the
//! terminal or with the computer.
//!
//! The core is Moonbot's console build: for Windows, and for Linux on x86-64 with glibc 2.38 or
//! newer, the package a Linux server gets as well ([`unfit`] says why another Linux cannot run it).
//! There is no core for macOS.
//!
//! # A core is a service
//!
//! On Linux it is installed exactly as on a server, by the server's own install script run as root
//! behind one `pkexec` prompt: the system unit `moonbot@<folder>.service`, its folder under root's
//! home, `mb`, its updates and its MoonProto restart (`sys_linux.rs`). On Windows it is a real
//! service under its own virtual account, with its files in `ProgramData` where only administrators
//! and that account may write (`sys.rs`). Either way the install, a new key, the choice below and
//! the deletion each ask for an administrator once, while its start and stop are given to the user
//! who installed it. What says that a core runs is the service manager, never a remembered
//! process: a terminal that crashed or is being updated finds the core as it left it.
//!
//! Each core either starts with the computer and lives on without the terminal (the default, as an
//! install leaves it), or stops with the terminal and does not start with the computer
//! ([`LocalCore::stops_with_terminal`]). The terminal starts its cores when it starts in both
//! cases.
//!
//! # A stop is asked for, never forced
//!
//! [`LocalCore::stop`] asks the service manager to stop the core, which tells it to close as the
//! user closing Moonbot would, and waits for it to end. A core that does not end in two minutes is
//! reported as [`Error::StillRunning`]; Windows lets it go on running, and Linux, like the service on
//! a server, ends it then. The terminal restarts a local core with [`LocalCore::stop`] and
//! [`LocalCore::start`], the same on both systems.
//!
//! Every call blocks, some of them for a minute or two: use a worker thread.

use std::net::Ipv4Addr;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::core_move::key_packet::ConnectionPacket;

#[cfg(windows)]
mod files;
#[cfg(windows)]
mod sys;
#[cfg(target_os = "linux")]
#[path = "local_core/sys_linux.rs"]
mod sys;
#[cfg(not(any(windows, target_os = "linux")))]
#[path = "local_core/sys_other.rs"]
mod sys;
#[cfg(windows)]
use files::{decode_hex, install_files, remove_files, write_key};

/// The core's program at the root of its package and folder.
#[cfg(windows)]
const PROGRAM: &str = crate::moonbot_windows::EXE;
/// The core's program at the root of its package and folder.
#[cfg(not(windows))]
const PROGRAM: &str = "MoonBot";
/// The oldest glibc the Linux core runs on, as the install on a server requires it.
#[cfg(target_os = "linux")]
const GLIBC: (u32, u32) = (2, 38);
/// Our file in a core's folder: what says that the folder is ours to start, change and delete.
const MARKER: &str = "moonterminal-core.json";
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

/// Where a core's program comes from: for Windows a ZIP with `MoonBot.exe` at its root, for Linux
/// the package a server installs, which the server's own install script fetches and checks by the
/// `SHA256SUMS` it carries.
#[derive(Clone, Copy, Debug)]
pub enum Package<'a> {
    /// An archive on this computer; Windows only.
    File(&'a Path),
    /// An archive to download over https, with the SHA-256 it must have. Windows refuses one
    /// without; Linux takes none, as the server does.
    Url {
        url: &'a str,
        sha256: Option<[u8; 32]>,
    },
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
enum Holder {
    /// Nobody.
    Free,
    /// The core's own process, and nobody else.
    Core,
    /// Another program, or the core and another.
    Other,
}

/// What [`MARKER`] holds.
#[derive(Serialize, Deserialize)]
struct Marker {
    /// The MoonProto port the core was given; `None` while its folder is still being filled.
    port: Option<u16>,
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
    /// The package is not the one the caller asked for: its SHA-256 differs.
    WrongChecksum,
    /// The package, or the settings archive, is not what a core can be made of.
    BadPackage(String),
    /// No room for the core's files.
    DiskFull,
    /// An antivirus or a policy of this computer refused the core's program, or removed it; on
    /// Linux, the program is gone or its folder may not run programs.
    Blocked(String),
    /// Every port offered to a core is taken.
    NoFreePort,
    /// Another program has the core's port. The core itself may be running: stop it, give it
    /// another port with [`LocalCore::move_port`] and start it again.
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
            Self::WrongChecksum => f.write_str("the core's package has another checksum"),
            Self::BadPackage(text) => write!(f, "not a core's package: {text}"),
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

/// Every core installed from `root`, by folder. On Windows `root` holds the cores; on Linux it
/// holds the terminal's record of each, as a core's own folder is root's.
pub fn installed(root: &Path) -> Vec<LocalCore> {
    let mut cores = sys::installed(root);
    cores.sort_by(|a, b| a.dir.cmp(&b.dir));
    cores
}

/// The core whose marker is in `dir`, or `None` for a folder this module did not fill or record.
pub fn open(dir: &Path) -> Option<LocalCore> {
    Some(LocalCore {
        dir: dir.to_path_buf(),
        port: read_marker(dir)?.port?,
    })
}

/// Install a core and register its service, starting with the computer, and return it with the key
/// a terminal connects to it with. Asks for an administrator once. A Windows core is returned
/// stopped; a Linux one, installed as on a server, already runs.
///
/// `root` is where the Windows core's folder goes, or where the Linux one is recorded. `settings` is
/// a ZIP with `BotConfig.bcfg` and its companions at their paths inside the core's folder, such as
/// `moon_remote::core_new::DEMO_SETTINGS`; without it the core starts on its own defaults, with no
/// exchange keys. `reserved` are ports it must not get though nothing has them now. A failure
/// leaves nothing behind; when the Linux install fails after the core was made, that takes one
/// more prompt, and refusing it leaves the core installed (logged).
pub fn install(
    root: &Path,
    package: Package<'_>,
    settings: Option<&[u8]>,
    reserved: &[u16],
) -> Result<(LocalCore, Zeroizing<String>), Error> {
    if cfg!(not(any(windows, target_os = "linux"))) {
        return Err(Error::Unsupported);
    }
    // Before the download: the package is tens of megabytes.
    if let Some(unfit) = unfit() {
        return Err(Error::Unfit(unfit));
    }
    sys::install(root, package, settings, reserved)
}

/// Run as the administrator's half of a change to a core when the command line asks for it: the
/// terminal starts itself so on Windows, through the system's prompt, for the steps a user may not
/// take alone. Call first in `main`.
///
/// Returns:
///     The exit code, or `None` for every other launch and on every other system.
pub fn run_admin_if_asked() -> Option<i32> {
    sys::run_admin_if_asked()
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
    /// is only waited for; one that is stopping is let stop first.
    pub fn start(&self) -> Result<(), Error> {
        let mut status = self.status()?;
        if status.stopping {
            status = self.wait_down(STOP_TIMEOUT)?;
        }
        if !status.up {
            if sys::port_holder(self.port, None)? != Holder::Free {
                return Err(Error::PortTaken(self.port));
            }
            sys::start(self).map_err(|e| match e.kind() {
                // It was there when the core was installed.
                std::io::ErrorKind::NotFound => Error::Blocked(e.to_string()),
                _ => reach_error(e),
            })?;
        }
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
                Holder::Core => return Ok(()),
                Holder::Other => return Err(Error::PortTaken(self.port)),
            }
            if Instant::now() >= deadline {
                return Err(Error::NotListening);
            }
            std::thread::sleep(POLL);
        }
    }

    /// Ask the core's service to stop and wait until it has. A stopped core is fine.
    ///
    /// The core cancels its entry orders, if its settings say so, and saves, as when the user closes
    /// Moonbot, and it obeys with a position open too: ask the user first, or send the request
    /// MoonProto has for this (`core_move::old_core::request_stop`), which a core with active sell
    /// orders refuses.
    pub fn stop(&self) -> Result<(), Error> {
        if !self.status()?.up {
            return Ok(());
        }
        sys::stop(self).map_err(reach_error)?;
        self.wait_down(STOP_TIMEOUT).map(|_| ())
    }

    /// Whether the core stops with the terminal, and therefore does not start with the computer.
    /// Asked of the service manager, the one place this is kept.
    pub fn stops_with_terminal(&self) -> Result<bool, Error> {
        Ok(!sys::starts_with_system(self).map_err(reach_error)?)
    }

    /// Let the core stop with the terminal and not start with the computer (`on`), or start with the
    /// computer and live without the terminal. This asks for an administrator.
    pub fn set_stops_with_terminal(&self, on: bool) -> Result<(), Error> {
        sys::set_starts_with_system(self, !on)
    }

    /// Give a stopped core a free port in place of one another program took. `key` is the key the
    /// terminal has for it; the one returned differs only in the port and replaces it. `reserved` as
    /// in [`install`]. This asks for an administrator: the core's folder is not the user's to write.
    pub fn move_port(&mut self, key: &str, reserved: &[u16]) -> Result<Zeroizing<String>, Error> {
        self.require_stopped()?;
        let packet = ConnectionPacket::parse(key).ok_or(Error::BadKey)?;
        let port = free_port(sys::root_of(self).as_deref(), reserved)?;
        let packet = packet.with_endpoint(Ipv4Addr::LOCALHOST, port);
        let key = export(&packet)?;
        sys::give_key(self, &key)?;
        self.port = port;
        Ok(key)
    }

    /// Give a stopped core `key` with the port in it, undoing a [`Self::move_port`] whose key could
    /// not be recorded. This asks for an administrator, as that does.
    pub fn take_key(&mut self, key: &str) -> Result<(), Error> {
        self.require_stopped()?;
        let packet = ConnectionPacket::parse(key).ok_or(Error::BadKey)?;
        sys::give_key(self, key)?;
        self.port = packet.port;
        Ok(())
    }

    /// Delete a stopped core with its service and everything in its folder, settings, exchange keys
    /// and trade history included. This asks for an administrator.
    pub fn uninstall(self) -> Result<(), Error> {
        self.require_stopped()?;
        sys::uninstall(&self)
    }

    /// What the service manager says of the core's service now.
    fn status(&self) -> Result<Status, Error> {
        sys::status(self).map_err(reach_error)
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

/// `packet` as the text of a key.
fn export(packet: &ConnectionPacket) -> Result<Zeroizing<String>, Error> {
    packet
        .export()
        .map(Zeroizing::new)
        .map_err(|e| Error::Local(format!("{e:#}")))
}

/// A port of [`PORTS`] that no program has now, no core installed from `root` was given, and is not
/// `reserved`.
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

/// Read the marker of `dir`; `None` when there is none or it is not ours.
fn read_marker(dir: &Path) -> Option<Marker> {
    serde_json::from_slice(&std::fs::read(dir.join(MARKER)).ok()?).ok()
}

#[cfg(test)]
mod tests;
