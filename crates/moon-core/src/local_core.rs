//! A Moonbot core on this computer: install it for the current user without administrator rights,
//! give it a connection key, start it with no window, say whether it runs, and stop it.
//!
//! The core is Moonbot's console build: for Windows, and for Linux on x86-64 with glibc 2.38 or
//! newer, the package a Linux server gets as well ([`unfit`] says why another Linux cannot run it).
//! A connection key written to a file beside its executable is all the setup it needs: the core
//! takes the file in at its next start and deletes it. Everything else is the settings archive the
//! caller gives, then MoonProto. There is no core for macOS.
//!
//! # A core is its own process
//!
//! The process is started with no window, no inherited handle and, on Linux, in a session of its
//! own, and nothing here keeps it: the caller stops it, and a terminal that crashed or is being
//! updated leaves it running for its next start to find. What says that a core runs is therefore
//! never a remembered process id but the process itself, found by the full path of its executable,
//! and the file in its folder that a core keeps to itself while it runs. A core in any other folder,
//! the user's own Moonbot among them, is never looked at further than its path.
//!
//! # A stop is asked for, never forced
//!
//! [`LocalCore::stop`] asks the core to close as the user closing Moonbot would, and waits for the
//! process to end: Ctrl+Break on Windows, SIGTERM on Linux, where a server's service manager sends
//! the same. A core that does not end is reported as [`Error::StillRunning`] and goes on running.
//! Closing a console window is no substitute on Windows: it ends the process 4.5 s later, while a
//! core that trades takes about twice that to cancel its orders and save (measured on 7.75), so the
//! core is never given a window.
//!
//! Told over MoonProto to restart itself, a Windows core comes back in a window of its own, and a
//! Linux one refuses, as it restarts only as a service. Restart a local core with
//! [`LocalCore::stop`] and [`LocalCore::start`] instead.
//!
//! # Firewall
//!
//! The core listens on every address, so Windows may show its firewall question at the first start.
//! Whatever the user answers, traffic inside the computer is not filtered, and the terminal reaches
//! the core at 127.0.0.1. Nothing here can keep the question away without administrator rights.
//!
//! Every call blocks, some of them for a minute or two: use a worker thread.

use std::net::Ipv4Addr;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::config::TransportVersion;
use crate::core_move::key_packet::ConnectionPacket;
use crate::moonbot_windows;

#[cfg(windows)]
mod sys;
#[cfg(target_os = "linux")]
#[path = "local_core/sys_linux.rs"]
mod sys;
#[cfg(not(any(windows, target_os = "linux")))]
#[path = "local_core/sys_other.rs"]
mod sys;

/// The core's program at the root of its package and folder.
#[cfg(windows)]
const PROGRAM: &str = moonbot_windows::EXE;
/// The core's program at the root of its package and folder.
#[cfg(not(windows))]
const PROGRAM: &str = "MoonBot";
/// The list of SHA-256 sums the Linux package carries for its own files, checked once it is
/// unpacked as the install on a server checks it. That package is published under one address
/// with no checksum of the archive beside it; the Windows one has its checksum given instead.
#[cfg(not(windows))]
const SUMS: Option<&str> = Some("SHA256SUMS");
/// The Windows package lists no sums of its own: its whole archive has a checksum given.
#[cfg(windows)]
const SUMS: Option<&str> = None;
/// The oldest glibc the Linux core runs on, as the install on a server requires it.
#[cfg(target_os = "linux")]
const GLIBC: (u32, u32) = (2, 38);
/// Our file in a core's folder: what says that the folder is ours to start, change and delete.
const MARKER: &str = "moonterminal-core.json";
/// The file a console core takes its connection key from at start, and then deletes.
const KEY_FILE: &str = "MoonProtoSetup.key";
/// The file a running core holds open and shares with nobody, under its folder.
const LOCK_FILE: &str = "data/lock.dat";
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
/// How often a starting core is looked at.
const POLL: Duration = Duration::from_millis(250);

/// Held while a folder is claimed and filled or a port is chosen: until they are recorded, both look
/// free to another thread that asks.
static CLAIMING: Mutex<()> = Mutex::new(());

/// Where a core's program comes from: a ZIP with the program at its root, `MoonBot.exe` for
/// Windows, and for Linux `MoonBot` with the `SHA256SUMS` of every file beside it.
#[derive(Clone, Copy, Debug)]
pub enum Package<'a> {
    /// An archive on this computer.
    File(&'a Path),
    /// An archive to download over https, with the SHA-256 it must have. `None` only for the Linux
    /// package, which is checked by the sums it lists; on Windows an archive with none is refused.
    Url {
        url: &'a str,
        sha256: Option<[u8; 32]>,
    },
}

/// Why this Linux computer cannot run the core, which is built for x86-64 and glibc 2.38 on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unfit {
    /// Another processor, by Rust's name for it.
    Processor(&'static str),
    /// An older glibc, by its version, or no glibc at all.
    Glibc(Option<String>),
}

/// What a core is doing now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// No process of this core.
    Stopped,
    /// The process runs, and its MoonProto port is not its own: the core is starting or stopping,
    /// or another program has the port.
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

/// What [`MARKER`] holds.
#[derive(Serialize, Deserialize)]
struct Marker {
    /// The MoonProto port the core was given; `None` while its folder is still being filled.
    port: Option<u16>,
}

/// Why something could not be done with a local core. The variant is what a caller words for the
/// user; the text inside is detail in the language of whoever produced it. No variant carries a
/// connection key.
#[derive(Debug)]
pub enum Error {
    /// There is no core for this system: it is neither Windows nor Linux.
    Unsupported,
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
    /// The core runs where this process cannot reach it: with administrator rights, or from a program
    /// file renamed under it; on Linux, as another user. The user has to close it.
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
            Self::OutOfReach => f.write_str("the core runs out of this process's reach"),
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

/// Every core installed under `root`, by folder name.
pub fn installed(root: &Path) -> Vec<LocalCore> {
    let mut cores: Vec<LocalCore> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .filter_map(|entry| open(&entry.ok()?.path()))
        .collect();
    cores.sort_by(|a, b| a.dir.cmp(&b.dir));
    cores
}

/// The core installed in `dir`, or `None` for a folder this module did not fill.
pub fn open(dir: &Path) -> Option<LocalCore> {
    Some(LocalCore {
        dir: dir.to_path_buf(),
        port: read_marker(dir)?.port?,
    })
}

/// Install a core into a new folder under `root` and return it, stopped, with the key a terminal
/// connects to it with.
///
/// `settings` is a ZIP with `BotConfig.bcfg` and its companions at their paths inside the core's
/// folder, such as `moon_remote::core_new::DEMO_SETTINGS`; without it the core starts on its own
/// defaults, with no exchange keys. `reserved` are ports it must not get though nothing has them now.
/// A failure leaves nothing behind.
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
    let program = package.read()?;
    let _claiming = CLAIMING.lock().unwrap_or_else(|e| e.into_inner());
    let dir = claim_folder(root)?;
    let filled = fill(&dir, &program, settings, reserved);
    if filled.is_err() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    filled
}

/// Why this computer cannot run the core of its system: `None` when it can, and wherever the
/// system decides that alone. Asks nothing slow.
pub fn unfit() -> Option<Unfit> {
    #[cfg(target_os = "linux")]
    {
        let processor = std::env::consts::ARCH;
        if processor != "x86_64" {
            return Some(Unfit::Processor(processor));
        }
        glibc_unfit(glibc().as_deref())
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
        let Some(process) = self.running()? else {
            return Ok(State::Stopped);
        };
        Ok(match port_owners(self.port)?.as_slice() {
            [owner] if *owner == process.pid() => State::Listening,
            _ => State::NotListening,
        })
    }

    /// Start the core with no window and wait until its MoonProto port is open. A core that already
    /// runs is only waited for.
    pub fn start(&self) -> Result<(), Error> {
        let process = match self.running()? {
            Some(process) => process,
            None => {
                if !port_owners(self.port)?.is_empty() {
                    return Err(Error::PortTaken(self.port));
                }
                sys::spawn(&self.exe()).map_err(|e| match e.kind() {
                    // It was there when the core was installed.
                    std::io::ErrorKind::NotFound => Error::Blocked(e.to_string()),
                    // A folder Linux may not run programs from, mounted `noexec`.
                    std::io::ErrorKind::PermissionDenied if cfg!(not(windows)) => {
                        Error::Blocked(e.to_string())
                    }
                    _ => e.into(),
                })?
            }
        };
        let deadline = Instant::now() + START_TIMEOUT;
        while Instant::now() < deadline {
            match process.wait(POLL)? {
                // Also the exit of a core that found another one in its folder: two terminals may
                // start it at the same moment.
                Some(EXIT_CONFIG) if self.running()?.is_some() => return self.start(),
                Some(EXIT_CONFIG) => return Err(Error::ConfigRefused),
                Some(code) => return Err(Error::Exited(code)),
                None => {}
            }
            match port_owners(self.port)?.as_slice() {
                [] => {}
                [owner] if *owner == process.pid() => return Ok(()),
                _ => return Err(Error::PortTaken(self.port)),
            }
        }
        Err(Error::NotListening)
    }

    /// Ask the core to stop and wait until its process has ended. A stopped core is fine.
    ///
    /// The core cancels its entry orders, if its settings say so, and saves, as when the user closes
    /// Moonbot, and it obeys
    /// with a position open too: ask the user first, or send the request MoonProto has for this
    /// (`core_move::old_core::request_stop`), which a core with active sell orders refuses.
    pub fn stop(&self) -> Result<(), Error> {
        let Some(process) = self.running()? else {
            return Ok(());
        };
        sys::ask_to_stop(process.pid()).map_err(reach_error)?;
        match process.wait(STOP_TIMEOUT)? {
            Some(_) => Ok(()),
            None => Err(Error::StillRunning),
        }
    }

    /// Give a stopped core a free port in place of one another program took. `key` is the key the
    /// terminal has for it; the one returned differs only in the port and replaces it. `reserved` as
    /// in [`install`].
    pub fn move_port(&mut self, key: &str, reserved: &[u16]) -> Result<Zeroizing<String>, Error> {
        self.require_stopped()?;
        let packet = ConnectionPacket::parse(key).ok_or(Error::BadKey)?;
        let _claiming = CLAIMING.lock().unwrap_or_else(|e| e.into_inner());
        let port = free_port(&self.dir, reserved)?;
        let key = give_key(&self.dir, &packet.with_endpoint(Ipv4Addr::LOCALHOST, port))?;
        self.port = port;
        Ok(key)
    }

    /// Give a stopped core `key` with the port in it, undoing a [`Self::move_port`] whose key could
    /// not be recorded.
    pub fn take_key(&mut self, key: &str) -> Result<(), Error> {
        self.require_stopped()?;
        let packet = ConnectionPacket::parse(key).ok_or(Error::BadKey)?;
        give_key(&self.dir, &packet)?;
        self.port = packet.port;
        Ok(())
    }

    /// Delete a stopped core with everything in its folder, settings, exchange keys and trade
    /// history included.
    pub fn uninstall(self) -> Result<(), Error> {
        self.require_stopped()?;
        // The marker goes last: a deletion that failed halfway can be repeated.
        for entry in std::fs::read_dir(&self.dir)? {
            let entry = entry?;
            if entry.file_name() == MARKER {
                continue;
            }
            if entry.file_type()?.is_dir() {
                std::fs::remove_dir_all(entry.path())?;
            } else {
                std::fs::remove_file(entry.path())?;
            }
        }
        Ok(std::fs::remove_dir_all(&self.dir)?)
    }

    /// The core's program.
    fn exe(&self) -> PathBuf {
        self.dir.join(PROGRAM)
    }

    /// The process of this core, if it runs.
    fn running(&self) -> Result<Option<sys::Process>, Error> {
        match sys::running(&self.exe()).map(sys::Process::open) {
            Some(Ok(process)) => Ok(Some(process)),
            // Any other refusal than that the process has ended since it was listed.
            Some(Err(e)) if e.kind() != std::io::ErrorKind::InvalidInput => Err(reach_error(e)),
            _ if sys::held(&self.dir.join(LOCK_FILE)) => Err(Error::OutOfReach),
            _ => Ok(None),
        }
    }

    /// Refuse while the core runs.
    fn require_stopped(&self) -> Result<(), Error> {
        match self.running()? {
            Some(_) => Err(Error::StillRunning),
            None => Ok(()),
        }
    }
}

impl Package<'_> {
    /// The archive's bytes, checked against the checksum when there is one.
    fn read(self) -> Result<Vec<u8>, Error> {
        match self {
            Self::File(path) => {
                let size = std::fs::metadata(path)?.len();
                if size > moonbot_windows::MAX_BYTES {
                    return Err(Error::BadPackage(format!("{size} bytes")));
                }
                Ok(std::fs::read(path)?)
            }
            Self::Url { url, sha256 } => {
                // Nothing would check an archive that lists no sums of its own.
                if sha256.is_none() && SUMS.is_none() {
                    return Err(Error::WrongChecksum);
                }
                let bytes = moonbot_windows::download(url)
                    .map_err(|e| Error::Download(format!("{e:#}")))?;
                if sha256.is_some_and(|sha256| Sha256::digest(&bytes).as_slice() != sha256) {
                    return Err(Error::WrongChecksum);
                }
                Ok(bytes)
            }
        }
    }
}

/// Make the first free `core-N` under `root`, marked as ours and unfinished. An unfinished one left
/// by an install that was cut off is cleared and used.
fn claim_folder(root: &Path) -> Result<PathBuf, Error> {
    std::fs::create_dir_all(root)?;
    let mut number = 1;
    loop {
        let dir = root.join(format!("core-{number}"));
        match create_private_dir(&dir) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if !matches!(read_marker(&dir), Some(Marker { port: None })) {
                    number += 1;
                    continue;
                }
                std::fs::remove_dir_all(&dir)?;
                create_private_dir(&dir)?;
            }
            made => made?,
        }
        write_marker(&dir, None)?;
        return Ok(dir);
    }
}

/// Make the folder `dir`, which will hold exchange keys. On Linux nobody but the user may enter
/// it: the user's data folder is often readable by everybody. Windows gives a folder under the
/// user's profile the profile's own access.
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
        .create(dir);
    #[cfg(not(unix))]
    std::fs::create_dir(dir)
}

/// Fill the claimed `dir`: the program, checked by its own sums where it lists them, the settings,
/// then the key.
fn fill(
    dir: &Path,
    program: &[u8],
    settings: Option<&[u8]>,
    reserved: &[u16],
) -> Result<(LocalCore, Zeroizing<String>), Error> {
    moonbot_windows::unpack(program, dir).map_err(unpack_error)?;
    if let Some(sums) = SUMS {
        check_sums(dir, sums)?;
    }
    let exe = dir.join(PROGRAM);
    if !exe.is_file() {
        return Err(Error::BadPackage(format!("no {PROGRAM} at its root")));
    }
    // The unpack keeps no permission to run; the install on a server sets the same one.
    #[cfg(unix)]
    std::fs::set_permissions(&exe, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    if let Some(settings) = settings {
        moonbot_windows::unpack(settings, dir).map_err(unpack_error)?;
    }
    let port = free_port(dir, reserved)?;
    let packet = ConnectionPacket::generate(Ipv4Addr::LOCALHOST, port, TransportVersion::V0)
        .map_err(|e| Error::Local(format!("{e:#}")))?;
    let key = give_key(dir, &packet)?;
    let core = LocalCore {
        dir: dir.to_path_buf(),
        port,
    };
    Ok((core, key))
}

/// Check every file the list `sums` in `dir` names against its SHA-256, as `sha256sum --check` on a
/// server does: a line is the sum in hex, two characters, then the file's path inside `dir`.
fn check_sums(dir: &Path, sums: &str) -> Result<(), Error> {
    let bad = |what: String| Error::BadPackage(what);
    let list = match std::fs::read_to_string(dir.join(sums)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(bad(format!("no {sums}")));
        }
        read => read?,
    };
    let mut checked = 0;
    for line in list.lines().filter(|line| !line.trim().is_empty()) {
        let parsed = line.split_at_checked(64).and_then(|(hex, rest)| {
            // A space, then a space for a text file or `*` for a binary one.
            let name = rest.strip_prefix(' ')?.strip_prefix([' ', '*'])?;
            Some((decode_hex(hex)?, name))
        });
        let (want, name) = parsed.ok_or_else(|| bad(format!("{sums}: {line:?}")))?;
        let relative = Path::new(name);
        let inside = relative
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)));
        if !inside {
            return Err(bad(format!("{sums} names {name:?} outside the package")));
        }
        let mut file = match std::fs::File::open(dir.join(relative)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(bad(format!("{name} is missing")));
            }
            opened => opened?,
        };
        let mut hasher = Sha256::new();
        std::io::copy(&mut file, &mut hasher)?;
        if hasher.finalize().as_slice() != want {
            return Err(Error::WrongChecksum);
        }
        checked += 1;
    }
    if checked == 0 {
        return Err(bad(format!("{sums} lists nothing")));
    }
    Ok(())
}

/// 64 hex digits as the 32 bytes they spell.
fn decode_hex(hex: &str) -> Option<[u8; 32]> {
    let digit = |c: u8| char::from(c).to_digit(16);
    let mut bytes = [0; 32];
    if hex.len() != 64 {
        return None;
    }
    for (byte, pair) in bytes.iter_mut().zip(hex.as_bytes().chunks_exact(2)) {
        *byte = u8::try_from(digit(pair[0])? * 16 + digit(pair[1])?).ok()?;
    }
    Some(bytes)
}

/// Leave `packet` for the core in `dir` to take in at its next start, record its port, and return
/// the packet's text.
fn give_key(dir: &Path, packet: &ConnectionPacket) -> Result<Zeroizing<String>, Error> {
    let key = packet
        .export()
        .map(Zeroizing::new)
        .map_err(|e| Error::Local(format!("{e:#}")))?;
    let file = dir.join(KEY_FILE);
    std::fs::write(&file, key.as_bytes())?;
    if let Err(e) = write_marker(dir, Some(packet.port)) {
        // The core must not move to a port nobody has a record of.
        let _ = std::fs::remove_file(file);
        return Err(e);
    }
    Ok(key)
}

/// A port of [`PORTS`] that no program has now, no other core beside `dir` was given, and is not
/// `reserved`.
fn free_port(dir: &Path, reserved: &[u16]) -> Result<u16, Error> {
    let mut given: Vec<u16> = dir
        .parent()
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

/// The processes that have UDP port `port` open, on any address of this computer.
fn port_owners(port: u16) -> Result<Vec<u32>, Error> {
    let mut owners = sys::udp_owners(port)?;
    owners.sort_unstable();
    owners.dedup();
    Ok(owners)
}

/// Why a running core could not be opened or signalled: Windows keeps a process with administrator
/// rights from one without, and Linux one of another user.
fn reach_error(e: std::io::Error) -> Error {
    match e.kind() {
        std::io::ErrorKind::PermissionDenied => Error::OutOfReach,
        _ => e.into(),
    }
}

/// Why an archive did not unpack: the system refused a file, or the archive is not a good one.
fn unpack_error(e: anyhow::Error) -> Error {
    let code = e
        .chain()
        .filter_map(|cause| cause.downcast_ref::<std::io::Error>())
        .find_map(std::io::Error::raw_os_error);
    let Some(code) = code else {
        return Error::BadPackage(format!("{e:#}"));
    };
    match Error::from(std::io::Error::from_raw_os_error(code)) {
        // Which file it was is in the whole chain.
        Error::Local(_) => Error::Local(format!("{e:#}")),
        named => named,
    }
}

/// Read the marker of `dir`; `None` when there is none or it is not ours.
fn read_marker(dir: &Path) -> Option<Marker> {
    serde_json::from_slice(&std::fs::read(dir.join(MARKER)).ok()?).ok()
}

/// Write the marker of `dir`.
fn write_marker(dir: &Path, port: Option<u16>) -> Result<(), Error> {
    let text = serde_json::to_vec(&Marker { port }).map_err(|e| Error::Local(e.to_string()))?;
    Ok(std::fs::write(dir.join(MARKER), text)?)
}

#[cfg(test)]
mod tests;
