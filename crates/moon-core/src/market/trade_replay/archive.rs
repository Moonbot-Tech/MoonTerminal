//! Adapt configured host paths and disk guards to the recorder archive.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use super::Coverage;
use super::gate::ReplayGate;
use super::venue_caps::ArchiveRoute;
use moon_market_record::disk::ArchiveReserve;
use moon_market_record::fetch::archive::{self, ArchiveStorage};

pub use moon_market_record::fetch::archive::{ArchiveError, ArchiveFill};
pub(crate) use moon_market_record::fetch::archive::{
    next_retry_at, publication_pending, transport, utc_days, utc_midnight_ms, with_pacing,
};

type DiskGuard = fn() -> Option<u64>;
static DISK_GUARD: Mutex<Option<DiskGuard>> = Mutex::new(None);

/// Preserve the desktop or station guard installed before the host starts a worker.
struct InstalledReserve;

impl ArchiveReserve for InstalledReserve {
    /// Read the current guard so the extraction preserves the host's reserve.
    fn limit(&self, _directory: &Path) -> Option<u64> {
        disk_budget()
    }
}

/// Ask the installed guard or use the existing fallback without resolving the data path.
fn disk_budget() -> Option<u64> {
    let guard = *DISK_GUARD.lock().unwrap_or_else(|error| error.into_inner());
    guard.map_or(Some(u64::MAX), |guard| guard())
}

/// Install the host's spendable-byte snapshot probe.
pub fn set_disk_guard(guard: DiskGuard) {
    *DISK_GUARD.lock().unwrap_or_else(|error| error.into_inner()) = Some(guard);
}

/// Locate temporary archive storage beneath the configured data root.
pub fn day_dir() -> PathBuf {
    archive::archive_dir(&crate::config::paths::data_dir())
}

/// Reserve storage for extraction and tape filing using the host's guard.
pub(crate) fn room_for(bytes: u64) -> bool {
    archive::fits_reserve(bytes, disk_budget())
}

/// Preserve the same reserve as the station on the terminal's configured data filesystem.
pub fn data_disk_budget() -> Option<u64> {
    let root = crate::config::paths::data_dir();
    let path = root.ancestors().find(|path| path.is_dir())?;
    let (free, total) = crate::disk_reserve::disk_space(path)?;
    crate::disk_reserve::spendable(free, total)
}

/// Fill published UTC days using the host archive root and disk reserve.
pub fn fill(
    route: ArchiveRoute,
    market: &str,
    spans: &Coverage,
    gate: &ReplayGate,
) -> Result<ArchiveFill, ArchiveError> {
    let root = crate::config::paths::data_dir();
    archive::fill(
        route,
        market,
        spans,
        gate,
        ArchiveStorage::with_reserve(&root, &InstalledReserve, u64::MAX),
    )
}

/// Fill the chart's archive days until the closing signal is set.
pub(super) fn fill_cancellable(
    route: ArchiveRoute,
    market: &str,
    spans: &Coverage,
    gate: &ReplayGate,
    cancel: &AtomicBool,
) -> Result<ArchiveFill, ArchiveError> {
    let root = crate::config::paths::data_dir();
    archive::fill_cancellable(
        route,
        market,
        spans,
        gate,
        ArchiveStorage::with_reserve(&root, &InstalledReserve, u64::MAX),
        cancel,
    )
}

/// Fill within the catch-up budget and return the received-byte count.
pub(crate) fn fill_counted(
    route: ArchiveRoute,
    market: &str,
    spans: &Coverage,
    gate: &ReplayGate,
    budget: u64,
) -> (Result<ArchiveFill, ArchiveError>, u64) {
    let root = crate::config::paths::data_dir();
    archive::fill_counted(
        route,
        market,
        spans,
        gate,
        ArchiveStorage::with_reserve(&root, &InstalledReserve, budget),
    )
}
