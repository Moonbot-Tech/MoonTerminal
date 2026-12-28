//! Adapt configured host paths and disk guards to the recorder archive.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::Coverage;
use super::gate::ReplayGate;
use super::venue_caps::ArchiveRoute;
use moon_market_record::disk::ArchiveReserve;
use moon_market_record::fetch::archive::{self, ArchiveStorage};
use moon_market_record::fetch::bulk::{self, Bulk, Cause, Event, Source};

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

/// Tie the two-file cache to the desktop application lifetime.
pub fn open_chart_files() -> Option<archive::ChartFiles> {
    archive::ChartFiles::start(day_dir())
        .inspect_err(|error| log::warn!("[x] chart file cache unavailable: {error}"))
        .ok()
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

/// The bulk client's background retries can last minutes. Give both planning and reading
/// one interactive budget, without cancelling the rest of the chart on expiry.
pub(super) fn bounded_read(
    cancel: &AtomicBool,
    budget: Duration,
    read: impl FnOnce(&AtomicBool) -> Result<ArchiveFill, ArchiveError>,
) -> Result<ArchiveFill, ArchiveError> {
    let stop = AtomicBool::new(false);
    let deadline = Instant::now() + budget;
    std::thread::scope(|scope| {
        let (done, wait) = mpsc::channel::<()>();
        let flag = &stop;
        std::thread::Builder::new()
            .name("chart-file-deadline".into())
            .spawn_scoped(scope, move || {
                loop {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() || cancel.load(Ordering::Relaxed) {
                        flag.store(true, Ordering::Relaxed);
                        break;
                    }
                    if !matches!(
                        wait.recv_timeout(left.min(Duration::from_millis(100))),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        break;
                    }
                }
            })
            .map_err(|error| ArchiveError::Transient(error.to_string()))?;
        let result = read(&stop);
        drop(done);
        result.map(|mut fill| {
            if stop.load(Ordering::Relaxed)
                && !cancel.load(Ordering::Relaxed)
                && fill.deferred.is_none()
            {
                fill.deferred = Some(ArchiveError::Transient("chart file deadline".into()));
            }
            fill
        })
    })
}

/// The recorder measured 3.2 MB/s on one stream (see [`bulk::STREAMS`]). Allow 2 MiB/s
/// for a chart's monthly file because decoding shares the same deadline.
pub(super) fn fits_interactive_file(file: &bulk::File, left: Duration) -> bool {
    const BYTES_PER_SECOND: u64 = 2 * 1024 * 1024;
    file.to_ms.saturating_sub(file.from_ms) < 86_400_000
        || file
            .bytes
            .is_none_or(|bytes| bytes <= left.as_secs().saturating_mul(BYTES_PER_SECOND))
}

/// Read only the requested neighborhoods from public files outside the daily reader
/// (Bybit spot, Gate and OKX). The shared bulk client owns host admission and cancellation.
/// A damaged file can retract a previous event, so publish nothing until validation ends.
pub(super) fn chart_files(
    venue: crate::venue::Venue,
    market: &str,
    focus: &Coverage,
    missing: &Coverage,
    now_ms: i64,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<ArchiveFill, ArchiveError> {
    let reach =
        bulk::reach(venue, Some(market), now_ms).map_err(|_| ArchiveError::UnknownSymbol)?;
    let reader = Bulk::new();
    let directory = day_dir();
    let mut fill = ArchiveFill {
        covered: Coverage::none(),
        ticks: Vec::new(),
        deferred: None,
    };
    for &span in focus.spans() {
        let wanted = missing.clip(&Coverage::one(span));
        let Some((from, to)) = wanted.hull() else {
            continue;
        };
        if to < reach.from_ms {
            continue;
        }
        let plan = match reader.plan(venue, market, from.max(reach.from_ms), to, now_ms, cancel) {
            Ok(plan) => plan,
            Err(error) => {
                fill.deferred = Some(ArchiveError::Transient(error.to_string()));
                break;
            }
        };
        if !read_chart_plan(
            &mut fill,
            plan,
            &wanted.clip(&Coverage::one((reach.from_ms, to))),
            deadline.saturating_duration_since(Instant::now()),
            disk_budget(),
            |plan, available, sink| reader.read_chart(plan, &directory, available, cancel, sink),
        ) {
            break;
        }
    }
    Ok(fill)
}

/// Read the eligible files, retaining only intervals whose validation has finished.
/// Return false when the next focus span should wait for a later opening.
pub(super) fn read_chart_plan(
    fill: &mut ArchiveFill,
    mut plan: bulk::Plan,
    wanted: &Coverage,
    left: Duration,
    available: Option<u64>,
    read: impl FnOnce(
        &bulk::Plan,
        u64,
        &mut dyn FnMut(Event<'_>) -> std::ops::ControlFlow<()>,
    ) -> Result<(), (bulk::BulkError, Option<i64>)>,
) -> bool {
    for piece in &mut plan.pieces {
        match &piece.source {
            Source::Pages(_) => piece.source = Source::None(Cause::OutOfRetention),
            Source::File(file) if !fits_interactive_file(file, left) => {
                piece.source = Source::None(Cause::NoSource);
                fill.deferred = Some(ArchiveError::BudgetDeferred);
            }
            _ => {}
        }
    }
    if !plan
        .pieces
        .iter()
        .any(|piece| matches!(piece.source, Source::File(_)))
    {
        if plan.gaps().any(|gap| gap.cause == Cause::NotPublished) {
            fill.deferred = Some(ArchiveError::NotPublished);
        }
        return true;
    }
    let Some(available) = available
        .filter(|&bytes| bytes > 0 && archive::fits_reserve(plan.weight().bytes, Some(bytes)))
    else {
        fill.deferred = Some(ArchiveError::NoRoom);
        return false;
    };
    let mut covered = wanted.clone();
    let result = read(&plan, available, &mut |event| {
        match event {
            Event::Prints { ticks, .. } => fill.ticks.extend(
                ticks
                    .iter()
                    .copied()
                    .filter(|tick| wanted.contains_ms(tick.time_ms as i64)),
            ),
            Event::Gap(gap) => {
                covered = covered.minus(&Coverage::one((gap.from_ms, gap.to_ms)));
                if gap.cause == Cause::NotPublished {
                    fill.deferred = Some(ArchiveError::NotPublished);
                }
            }
        }
        std::ops::ControlFlow::Continue(())
    });
    if let Err((error, validated)) = &result {
        covered = match validated {
            Some(through) => covered.clip(&Coverage::one((i64::MIN, *through))),
            None => Coverage::none(),
        };
        fill.deferred = Some(ArchiveError::Transient(error.to_string()));
    }
    for &piece in covered.spans() {
        fill.covered.add(piece);
    }
    fill.ticks
        .retain(|tick| fill.covered.contains_ms(tick.time_ms as i64));
    result.is_ok()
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
