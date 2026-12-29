//! Obtaining, verifying and loading the MoonBacktest library.
//!
//! Moonbot publishes a signed description, `current.txt`, naming the newest build with the size
//! and SHA-256 of its files. [`Installer::update`] fetches it and the build it names into a
//! directory of that build; [`Installer::open`] loads the newest build on disk that verifies. The
//! two never touch each other's files: a build in use is not replaced, and one downloaded after a
//! library was loaded waits for the next process.
//!
//! On disk, under the directory the caller names:
//!
//! ```text
//! 20261223014642/current.txt        the signed description, as it was served
//! 20261223014642/MoonBacktest.dll   the file it describes, under this platform's name
//! working                           the build that loaded last
//! ```

use std::ffi::c_void;
use std::fmt;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use sha2::{Digest, Sha256};

mod manifest;

use manifest::Manifest;

/// Where Moonbot publishes the library for this platform.
///
/// Apple silicon has a channel of its own, with its own build numbers; Windows and Linux share one.
const CHANNEL: &str = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    "https://api.moon-bot.com/files/backtest/v1/macos-arm64/"
} else {
    "https://api.moon-bot.com/files/backtest/v1/"
};

/// The published description, on the server and beside each installed build.
const MANIFEST_FILE: &str = "current.txt";

/// The file naming the build that loaded last.
const WORKING_FILE: &str = "working";

/// Ceiling of a description; the longest published one is 342 bytes.
const MANIFEST_LIMIT: u64 = 4096;

/// The key Moonbot signs descriptions with.
const PUBLISHER_KEY: [u8; 32] = [
    0x1c, 0xb8, 0xf3, 0x67, 0x91, 0x3c, 0xdb, 0x1a, 0x68, 0x2e, 0xf8, 0x27, 0x58, 0x3f, 0x66, 0x63,
    0x9d, 0xb7, 0x58, 0x78, 0x58, 0x01, 0xf0, 0x2e, 0xab, 0x5e, 0xfd, 0x3c, 0x1d, 0x49, 0x30, 0x8c,
];

/// The library's file name on this platform, or `None` where Moonbot publishes no build.
///
/// Linux means glibc: a musl binary cannot load a glibc shared object.
const LIBRARY_FILE: Option<&str> = if cfg!(all(windows, target_arch = "x86_64")) {
    Some("MoonBacktest.dll")
} else if cfg!(all(
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
)) {
    Some("libMoonBacktest.so")
} else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    Some("libMoonBacktest.dylib")
} else {
    None
};

/// `MoonBacktestLocalV1`: one operation on a context; the reply belongs to the library until the
/// next call on the same context.
pub(crate) type LocalCall = unsafe extern "C" fn(
    context: *mut *mut c_void,
    data: *const u8,
    len: i32,
    reply: *mut *const u8,
    written: *mut i32,
) -> i32;

/// `MoonBacktestCloseV1`: ends a context, waiting for its run to stop.
pub(crate) type CloseCall = unsafe extern "C" fn(context: *mut c_void);

/// A build of the library, the UTC moment it was made as `YYYYMMDDhhmmss`; later builds are
/// greater.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Build(u64);

impl Build {
    /// Read a build from its fourteen digits; anything else is not a build.
    fn parse(text: &str) -> Option<Self> {
        (text.len() == 14 && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse().ok().map(Self))
            .flatten()
    }
}

impl fmt::Display for Build {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:014}", self.0)
    }
}

/// Why the library is not there, or was not updated.
#[derive(Debug)]
pub enum InstallError {
    /// Moonbot publishes no build for this operating system or processor.
    Unsupported,
    /// No build has been downloaded yet.
    NotInstalled,
    /// The server could not be reached, or the transfer broke off.
    Network(String),
    /// The server answered with this status instead of the file.
    Http(u16),
    /// The description is not one this version understands.
    Format(&'static str),
    /// The description is not signed by Moonbot.
    Signature,
    /// The server offers an older build than the one installed.
    Older {
        /// What the server offers.
        offered: Build,
        /// What is on disk.
        installed: Build,
    },
    /// A file is not the one its description names, by size or SHA-256.
    Damaged(PathBuf),
    /// The system refused to load the file, or it lacks an export.
    Load(String),
    /// A file or directory could not be read or written.
    Disk(PathBuf, io::Error),
}

impl fmt::Display for InstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => f.write_str("no MoonBacktest build exists for this platform"),
            Self::NotInstalled => f.write_str("the MoonBacktest library is not installed"),
            Self::Network(cause) => write!(f, "MoonBacktest download failed: {cause}"),
            Self::Http(status) => write!(f, "MoonBacktest download answered HTTP {status}"),
            Self::Format(what) => write!(f, "unexpected MoonBacktest description: {what}"),
            Self::Signature => f.write_str("the MoonBacktest description is not signed by Moonbot"),
            Self::Older { offered, installed } => write!(
                f,
                "the server offers MoonBacktest {offered}, older than the installed {installed}"
            ),
            Self::Damaged(path) => {
                write!(f, "{} does not match its description", path.display())
            }
            Self::Load(cause) => write!(f, "MoonBacktest did not load: {cause}"),
            Self::Disk(path, cause) => write!(f, "{}: {cause}", path.display()),
        }
    }
}

impl std::error::Error for InstallError {}

/// Name the path an I/O failure happened on.
fn disk(path: &Path) -> impl FnOnce(io::Error) -> InstallError + '_ {
    move |cause| InstallError::Disk(path.to_path_buf(), cause)
}

/// How far a download is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Download {
    /// Bytes received.
    pub received: u64,
    /// Bytes in all, from the signed description.
    pub total: u64,
}

/// What an update found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Update {
    /// The published build was already on disk, whole.
    Current(Build),
    /// The published build was downloaded. [`Installer::open`] loads it, in this process if none
    /// is loaded yet, otherwise in the next.
    Installed(Build),
}

/// Answers a file of the channel, by its path under the channel's address.
type Fetch = dyn Fn(&str) -> Result<Box<dyn Read>, InstallError> + Send + Sync;

/// The library's directory on this machine and the channel it is filled from.
pub struct Installer {
    dir: PathBuf,
    key: [u8; 32],
    fetch: Box<Fetch>,
    /// Held through an update, so a check at startup and one from the backtest window download
    /// a build once.
    updating: Mutex<()>,
}

impl Installer {
    /// Moonbot's channel, kept in `dir`. Nothing is read or fetched yet.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self::with_channel(dir, PUBLISHER_KEY, Box::new(fetch))
    }

    /// Another channel and signing key: tests publish their own builds.
    fn with_channel(dir: impl Into<PathBuf>, key: [u8; 32], fetch: Box<Fetch>) -> Self {
        Self {
            dir: dir.into(),
            key,
            fetch,
            updating: Mutex::new(()),
        }
    }

    /// Fetch the published build unless it is on disk already.
    ///
    /// Leaves whatever is loaded or installed as it was on every error. Concurrent calls run one
    /// after another, so the second finds the build the first downloaded.
    ///
    /// Args:
    ///     progress: Told of the received bytes while the library itself downloads.
    ///
    /// Returns:
    ///     The published build and whether it was downloaded now.
    pub fn update(&self, progress: &dyn Fn(Download)) -> Result<Update, InstallError> {
        let file = LIBRARY_FILE.ok_or(InstallError::Unsupported)?;
        let _one_at_a_time = self.updating.lock().unwrap_or_else(PoisonError::into_inner);
        let mut raw = Vec::new();
        (self.fetch)(MANIFEST_FILE)?
            .take(MANIFEST_LIMIT)
            .read_to_end(&mut raw)
            .map_err(|cause| InstallError::Network(cause.to_string()))?;
        let offer = Manifest::verified(&raw, &self.key)?;
        let build = offer.build;
        if let Some(installed) = self.newest().filter(|installed| *installed > build) {
            return Err(InstallError::Older {
                offered: build,
                installed,
            });
        }
        if self.intact(build).is_ok() {
            return Ok(Update::Current(build));
        }
        self.download(&offer, file, &raw, progress)?;
        log::info!(target: "backtest", "MoonBacktest {build} downloaded");
        Ok(Update::Installed(build))
    }

    /// The newest build on disk whose description verifies; its file is not read.
    pub fn newest(&self) -> Option<Build> {
        self.installed().find(|build| self.manifest(*build).is_ok())
    }

    /// The library of this process: the newest build on disk that verifies and loads.
    ///
    /// The first success is what every later call answers, whatever was downloaded since: a
    /// loaded library is never replaced or unloaded, its contexts and threads live in it. A build
    /// that fails is passed over for the one before it.
    ///
    /// Returns:
    ///     The library, or what was wrong with the newest build.
    pub fn open(&self) -> Result<Library, InstallError> {
        static LOADED: Mutex<Option<Library>> = Mutex::new(None);
        let mut loaded = LOADED.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(library) = *loaded {
            return Ok(library);
        }
        let library = self.newest_working(Library::load)?;
        self.settle(library.build);
        log::info!(target: "backtest", "MoonBacktest {} loaded", library.build);
        *loaded = Some(library);
        Ok(library)
    }

    /// The first build, newest to oldest, that verifies and that `load` takes.
    fn newest_working<T>(
        &self,
        load: impl Fn(&Path, Build) -> Result<T, InstallError>,
    ) -> Result<T, InstallError> {
        LIBRARY_FILE.ok_or(InstallError::Unsupported)?;
        let mut newest_failure = None;
        for build in self.installed() {
            match self.intact(build).and_then(|path| load(&path, build)) {
                Ok(library) => return Ok(library),
                Err(cause) => {
                    log::warn!(target: "backtest", "MoonBacktest {build} passed over: {cause}");
                    newest_failure.get_or_insert(cause);
                }
            }
        }
        Err(newest_failure.unwrap_or(InstallError::NotInstalled))
    }

    /// Record the build that loaded and delete the ones nobody can fall back to.
    ///
    /// The build that worked before stays, the others go: one downloaded between the two never
    /// ran here. Failures are logged only — the library is loaded and works without this.
    fn settle(&self, build: Build) {
        let working = self.dir.join(WORKING_FILE);
        let before = fs::read_to_string(&working)
            .ok()
            .and_then(|text| Build::parse(text.trim()));
        if before == Some(build) {
            return;
        }
        if let Err(cause) = write_whole(&working, format!("{build}\n").as_bytes()) {
            log::warn!(target: "backtest", "working build not recorded: {cause}");
            return;
        }
        for old in self.builds() {
            // Windows keeps the file if another running terminal has it loaded. The leftover is
            // no loss: nothing falls back to that build, and a later switch deletes the rest.
            if old < build && Some(old) != before {
                let _ = fs::remove_dir_all(self.build_dir(old));
            }
        }
    }

    /// Every directory named like a build, newest first; nothing about them is verified.
    fn builds(&self) -> Vec<Build> {
        let mut builds: Vec<Build> = fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| Build::parse(entry.file_name().to_str()?))
            .collect();
        builds.sort_unstable_by(|a, b| b.cmp(a));
        builds
    }

    /// The builds whose download was finished, newest first. The description is written last, so
    /// a directory without one is a download that failed.
    fn installed(&self) -> impl Iterator<Item = Build> + '_ {
        self.builds()
            .into_iter()
            .filter(|build| self.build_dir(*build).join(MANIFEST_FILE).exists())
    }

    /// The directory of one build.
    fn build_dir(&self, build: Build) -> PathBuf {
        self.dir.join(build.to_string())
    }

    /// The verified description kept beside a build.
    fn manifest(&self, build: Build) -> Result<Manifest, InstallError> {
        let path = self.build_dir(build).join(MANIFEST_FILE);
        let raw = fs::read(&path).map_err(disk(&path))?;
        let manifest = Manifest::verified(&raw, &self.key)?;
        if manifest.build != build {
            return Err(InstallError::Damaged(path));
        }
        Ok(manifest)
    }

    /// The library file of a build, read whole and matched against its signed description.
    fn intact(&self, build: Build) -> Result<PathBuf, InstallError> {
        let name = LIBRARY_FILE.ok_or(InstallError::Unsupported)?;
        let manifest = self.manifest(build)?;
        let want = manifest
            .file(name)
            .ok_or(InstallError::Format("no file for this platform"))?;
        let path = self.build_dir(build).join(name);
        let mut hasher = Sha256::new();
        let size = fs::File::open(&path)
            .and_then(|mut file| io::copy(&mut file, &mut hasher))
            .map_err(disk(&path))?;
        if size != want.size || hasher.finalize()[..] != want.sha256 {
            return Err(InstallError::Damaged(path));
        }
        Ok(path)
    }

    /// Stream a build's file into place: a part file first, renamed only once it matches.
    fn download(
        &self,
        offer: &Manifest,
        name: &str,
        raw: &[u8],
        progress: &dyn Fn(Download),
    ) -> Result<(), InstallError> {
        let want = offer
            .file(name)
            .ok_or(InstallError::Format("no file for this platform"))?;
        let dir = self.build_dir(offer.build);
        fs::create_dir_all(&dir).map_err(disk(&dir))?;
        let mut body = (self.fetch)(&format!("{}/{name}", offer.build))?;
        let path = dir.join(name);
        let part = part_of(&path);
        let written = (|| {
            let mut file = fs::File::create(&part).map_err(disk(&part))?;
            let mut hasher = Sha256::new();
            let mut received = 0;
            let mut buffer = [0u8; 64 * 1024];
            loop {
                let n = body
                    .read(&mut buffer)
                    .map_err(|cause| InstallError::Network(cause.to_string()))?;
                if n == 0 {
                    break;
                }
                received += n as u64;
                if received > want.size {
                    return Err(InstallError::Damaged(part.clone()));
                }
                hasher.update(&buffer[..n]);
                file.write_all(&buffer[..n]).map_err(disk(&part))?;
                progress(Download {
                    received,
                    total: want.size,
                });
            }
            if received != want.size || hasher.finalize()[..] != want.sha256 {
                return Err(InstallError::Damaged(part.clone()));
            }
            file.sync_all().map_err(disk(&part))
        })();
        if let Err(cause) = written.and_then(|()| fs::rename(&part, &path).map_err(disk(&path))) {
            let _ = fs::remove_file(&part);
            return Err(cause);
        }
        // Last: a build without its description does not count as installed.
        write_whole(&dir.join(MANIFEST_FILE), raw)
    }
}

/// The library loaded into this process; a copy is the same library.
#[derive(Clone, Copy, Debug)]
pub struct Library {
    pub(crate) call: LocalCall,
    pub(crate) close: CloseCall,
    build: Build,
}

impl Library {
    /// The build that is loaded.
    pub fn build(&self) -> Build {
        self.build
    }

    /// A library made of a test's own functions.
    #[cfg(test)]
    pub(crate) fn fake(call: LocalCall, close: CloseCall) -> Self {
        let build = Build(0);
        Self { call, close, build }
    }

    /// Load a verified file by its absolute path and resolve both exports.
    fn load(path: &Path, build: Build) -> Result<Self, InstallError> {
        let failed = |cause: libloading::Error| InstallError::Load(cause.to_string());
        let path = std::path::absolute(path).map_err(disk(path))?;
        // SAFETY: the file is the one Moonbot signed, matched by SHA-256 just before; its
        // initialisation is the library's own and it is loaded once per process.
        let library = unsafe { libloading::Library::new(&path) }.map_err(failed)?;
        // SAFETY: the two signatures are the ones the V1 protocol documents for these names.
        let (call, close) = unsafe {
            (
                *library
                    .get::<LocalCall>(b"MoonBacktestLocalV1\0")
                    .map_err(failed)?,
                *library
                    .get::<CloseCall>(b"MoonBacktestCloseV1\0")
                    .map_err(failed)?,
            )
        };
        // Kept for the life of the process: the two pointers above, the contexts and the
        // library's own threads all point into it.
        std::mem::forget(library);
        Ok(Self { call, close, build })
    }
}

/// The unfinished form of a file, one per process: another terminal may write the same file.
fn part_of(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{}.part", std::process::id()));
    name.into()
}

/// Write a small file so that a reader sees the old one or the new one, never a piece.
fn write_whole(path: &Path, bytes: &[u8]) -> Result<(), InstallError> {
    let part = part_of(path);
    fs::write(&part, bytes)
        .and_then(|()| fs::rename(&part, path))
        .map_err(disk(path))
}

/// Open a file of Moonbot's channel for reading.
///
/// The request names the application and nothing else about the machine or the user.
fn fetch(name: &str) -> Result<Box<dyn Read>, InstallError> {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    let agent = AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .https_only(true)
            .http_status_as_error(false)
            .user_agent("MoonTerminal/1")
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            // A hung transfer ends; ten megabytes in ten minutes is the slowest line served.
            .timeout_global(Some(Duration::from_secs(600)))
            .build()
            .into()
    });
    let response = agent
        .get(format!("{CHANNEL}{name}"))
        .header("Cache-Control", "no-cache")
        .call()
        .map_err(|cause| InstallError::Network(cause.to_string()))?;
    let status = response.status().as_u16();
    if status != 200 {
        return Err(InstallError::Http(status));
    }
    Ok(Box::new(response.into_body().into_reader()))
}

#[cfg(test)]
mod tests;
