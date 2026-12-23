//! Collision-free, bounded-lifetime paths for downloaded daily archives.

use super::{ArchiveError, ArchiveFormat, ArchiveRoute};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// Storage owned by the archive pipeline below a caller-provided data directory.
pub(super) const ARCHIVE_DIRECTORY: &str = "tape_archive";

/// Final and unique temporary paths for one daily archive.
pub(super) struct Paths {
    pub(super) file: PathBuf,
    part: PathBuf,
    root: PathBuf,
}

/// Key paths by route rather than host so spot and futures archives cannot collide.
pub(super) fn paths(
    root: &Path,
    route: ArchiveRoute,
    market: &str,
    day: jiff::civil::Date,
) -> Result<Paths, ArchiveError> {
    if market.is_empty()
        || !market
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(ArchiveError::UnknownSymbol);
    }
    let route_name = match route {
        ArchiveRoute::BinanceUmDaily => "binance_um_daily",
        ArchiveRoute::BinanceCmDaily => "binance_cm_daily",
        ArchiveRoute::BinanceSpotDaily => "binance_spot_daily",
        ArchiveRoute::BybitTradingDaily => "bybit_trading_daily",
    };
    let extension = match route.format() {
        ArchiveFormat::ZipCsv => "zip",
        ArchiveFormat::GzCsv => "csv.gz",
    };
    let directory = root.join(route_name);
    let file = directory.join(format!("{market}-{day}.{extension}"));
    // Resolve links before cleanup or a download can touch the destination.
    check_destination(root, &file).map_err(super::transient)?;
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let part = file.with_file_name(format!(
        "{market}-{day}.{extension}.{}-{}.part",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    Ok(Paths {
        file,
        part,
        root: root.to_owned(),
    })
}

/// Keep an existing route or final-file link within the resolved archive root.
fn check_destination(root: &Path, file: &Path) -> std::io::Result<()> {
    let route = file.parent().expect("route directory");
    match std::fs::symlink_metadata(route) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        result => {
            result?;
        }
    }
    let root = root.canonicalize()?;
    let route = route.canonicalize()?;
    if !route.starts_with(&root) {
        return Err(std::io::Error::other("archive route leaves its directory"));
    }
    let file = route.join(file.file_name().expect("archive file"));
    match std::fs::symlink_metadata(&file) {
        Ok(_) if !file.canonicalize()?.starts_with(&root) => {
            Err(std::io::Error::other("archive file leaves its directory"))
        }
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Windows junctions and other reparse directories must be treated as links as well.
fn linked_directory(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        meta.file_attributes() & REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    meta.file_type().is_symlink()
}

type DayLocks = Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>;
static KEYS: OnceLock<DayLocks> = OnceLock::new();

/// One same-day lock user; the map entry leaves with the last user instead of the archive file.
pub(super) struct InFlight {
    path: PathBuf,
    key: Arc<Mutex<()>>,
}

impl InFlight {
    /// Serialize this caller with other current users of the same archive day.
    pub(super) fn lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.key.lock().unwrap_or_else(|error| error.into_inner())
    }
}

impl Drop for InFlight {
    /// Remove only the final reference: current and waiting users keep their shared lock alive.
    fn drop(&mut self) {
        let mut keys = KEYS
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        // Fields drop after this method returns, outside the map lock. Release our reference
        // here so the last two users cannot each count the other and leave the entry behind.
        drop(std::mem::take(&mut self.key));
        if keys
            .get(&self.path)
            .is_some_and(|key| Arc::strong_count(key) == 1)
        {
            keys.remove(&self.path);
        }
    }
}

/// Serialize callers for the same day even after its disposable file has been extracted.
pub(super) fn in_flight(path: &Path) -> InFlight {
    let key = KEYS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .entry(path.to_owned())
        .or_default()
        .clone();
    InFlight {
        path: path.to_owned(),
        key,
    }
}

#[cfg(test)]
/// Whether this archive day still has a process-global lock entry.
pub(super) fn contains_key(path: &Path) -> bool {
    KEYS.get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .contains_key(path)
}

/// Remove disposable files on every success and failure exit.
pub(super) struct Cleanup(Paths);
impl Cleanup {
    /// Own both paths before the first operation can fail.
    pub(super) fn new(paths: Paths) -> Self {
        Self(paths)
    }
    /// Return the final compressed path.
    pub(super) fn file(&self) -> &Path {
        &self.0.file
    }
    /// Return this caller's unique partial path.
    pub(super) fn part(&self) -> &Path {
        &self.0.part
    }

    /// Recheck the route and destination before writing or replacing the archive.
    pub(super) fn check_destination(&self) -> Result<(), ArchiveError> {
        check_destination(&self.0.root, self.file()).map_err(super::transient)
    }
}
impl Drop for Cleanup {
    /// Best-effort cleanup; startup sweeping recovers any interrupted or failed deletion.
    fn drop(&mut self) {
        if self.check_destination().is_ok() {
            let _ = std::fs::remove_file(&self.0.part);
            let _ = std::fs::remove_file(&self.0.file);
        }
    }
}

/// Sweep leftovers once per root before any new downloads for that root begin.
pub(super) fn sweep_once(root: &Path) -> std::io::Result<()> {
    static ROOTS: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
    let mut roots = ROOTS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if roots.contains(root) {
        return Ok(());
    }
    sweep(root)?;
    roots.insert(root.to_owned());
    Ok(())
}

/// Delete partials and archives older than one hour, skipping symlinked entries in the walk.
fn sweep(root: &Path) -> std::io::Result<()> {
    sweep_with_remove(root, &|path| std::fs::remove_file(path))
}

/// Sweep through the real directory walk while treating individual deletion failures as leftovers.
pub(super) fn sweep_with_remove(
    root: &Path,
    remove: &impl Fn(&Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let linked_root = match std::fs::symlink_metadata(root) {
        Ok(meta) if linked_directory(&meta) => root.canonicalize(),
        Ok(_) => return sweep_directory(root, remove),
        Err(error) => Err(error),
    };
    match linked_root {
        Ok(root) => sweep_directory(&root, remove),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Walk the physical archive root without traversing links below it.
fn sweep_directory(
    root: &Path,
    remove: &impl Fn(&Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if linked_directory(&meta) {
            continue;
        }
        if meta.is_dir() {
            sweep_directory(&path, remove)?;
        } else if meta.is_file() {
            let partial = path
                .extension()
                .is_some_and(|extension| extension == "part");
            let stale = meta
                .modified()
                .ok()
                .and_then(|time| time.elapsed().ok())
                .is_some_and(|age| age >= Duration::from_secs(3600));
            if partial || stale {
                let _ = remove(&path);
            }
        }
    }
    Ok(())
}
