//! Public daily trade archives and their offline CSV decoders.

pub(super) mod csv;
pub(super) mod day_cache;
pub use day_cache::ChartFiles;
#[doc(hidden)]
pub mod transport;

use std::collections::HashMap;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::gate::ReplayGate;
use super::venue_caps::{ArchiveFormat, ArchiveRoute};
use crate::disk::ArchiveReserve;
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::Offset;
use moon_tape_model::coverage::Coverage;
use moon_tape_model::tape::Tick;

// Reserve room for tape filing after the compressed day has been extracted.
const EXTRACT_HEADROOM: u64 = 4;

/// Retry conditions for paid body failures and definitive missing daily files.
enum DayLatch {
    Missing,
    Disk { available: u64 },
    Transfer { error: ArchiveError, until: Instant },
}

/// Failed bodies share a per-day allowance until their transfer cooldown expires.
#[derive(Default)]
struct DayFailures {
    attempts: u8,
    latched: Option<DayLatch>,
    /// Deadline after which this resolved path and its preserved retry allowance both expire.
    resolved: Option<Instant>,
}

/// Per-day retry state plus a time-ordered index of resolutions awaiting bounded retention.
#[derive(Default)]
struct FailureBook {
    days: HashMap<PathBuf, DayFailures>,
    resolved: std::collections::BTreeMap<Instant, std::collections::HashSet<PathBuf>>,
}

static DAY_FAILURES: OnceLock<Mutex<FailureBook>> = OnceLock::new();

/// Remove a path's old resolution index without touching its retry allowance.
fn unindex_resolution(book: &mut FailureBook, path: &std::path::Path) {
    let Some(expiry) = book.days.get(path).and_then(|day| day.resolved) else {
        return;
    };
    let remove = book.resolved.get_mut(&expiry).is_some_and(|paths| {
        paths.remove(path);
        paths.is_empty()
    });
    if remove {
        book.resolved.remove(&expiry);
    }
}

/// Return a failure entry with any previous resolution cleared, preserving its attempt count.
fn failure_mut<'a>(book: &'a mut FailureBook, path: &std::path::Path) -> &'a mut DayFailures {
    unindex_resolution(book, path);
    let day = book.days.entry(path.to_owned()).or_default();
    day.resolved = None;
    day
}

/// Expire only resolutions whose 24-hour retry-preservation deadline has passed.
fn expire_resolved(book: &mut FailureBook, now: Instant) {
    while let Some((&expiry, _)) = book.resolved.first_key_value() {
        if expiry > now {
            break;
        }
        let paths = book.resolved.remove(&expiry).unwrap_or_default();
        for path in paths {
            if book
                .days
                .get(&path)
                .is_some_and(|day| day.resolved == Some(expiry))
            {
                book.days.remove(&path);
            }
        }
    }
}

/// Retry failed bodies after a cooldown or after the disk budget has grown.
fn day_refusal(
    path: &std::path::Path,
    guard: &impl Fn() -> Option<u64>,
    now: Instant,
) -> Option<ArchiveError> {
    let mut book = DAY_FAILURES
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    expire_resolved(&mut book, now);
    let day = book.days.get_mut(path)?;
    let (error, retry) = match day.latched.as_ref()? {
        DayLatch::Missing => return Some(ArchiveError::UnknownSymbol),
        DayLatch::Disk { available } => (
            ArchiveError::NoRoom,
            guard().is_some_and(|room| room > *available),
        ),
        DayLatch::Transfer { error, until } => (error.clone(), now >= *until),
    };
    if !retry {
        return Some(error);
    }
    if matches!(day.latched, Some(DayLatch::Transfer { .. })) {
        book.days.remove(path);
    } else {
        // More disk room releases the latch but never renews the failed-body allowance.
        day.latched = None;
    }
    None
}

/// Cache definitive 404s; suppress only failures that actually received body bytes.
fn note_day_result(
    path: PathBuf,
    result: &Result<Coverage, ArchiveError>,
    received: u64,
    available: Option<u64>,
    now: Instant,
) {
    let mut book = DAY_FAILURES
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    expire_resolved(&mut book, now);
    if result.is_ok() {
        // Success resolves the path but does not renew its failed-body allowance.
        unindex_resolution(&mut book, &path);
        let expiry = now + Duration::from_secs(24 * 60 * 60);
        if let Some(day) = book.days.get_mut(&path) {
            day.resolved = Some(expiry);
            book.resolved.entry(expiry).or_default().insert(path);
        }
        return;
    }
    let Err(error) = result else {
        return;
    };
    match error {
        ArchiveError::UnknownSymbol => {
            failure_mut(&mut book, &path).latched = Some(DayLatch::Missing);
        }
        ArchiveError::NoRoom if received > 0 => {
            if let Some(available) = available {
                failure_mut(&mut book, &path).latched = Some(DayLatch::Disk { available });
            }
        }
        ArchiveError::Transient(_) | ArchiveError::Corrupt(_) if received > 0 => {
            let day = failure_mut(&mut book, &path);
            day.attempts = day.attempts.saturating_add(1);
            if day.attempts >= 3 {
                day.latched = Some(DayLatch::Transfer {
                    error: error.clone(),
                    until: now + Duration::from_secs(24 * 60 * 60),
                });
            }
        }
        _ => {}
    }
}

thread_local! { static PACING: std::cell::Cell<Option<fn()>> = const { std::cell::Cell::new(None) }; }

/// Scope pacing to the catch-up thread; terminal archive requests retain their own policy.
#[doc(hidden)]
pub fn with_pacing<T>(pace: fn(), run: impl FnOnce() -> T) -> T {
    /// Restore the previous hook even if a decoder unwinds.
    struct Restore(Option<fn()>);
    impl Drop for Restore {
        /// The hook belongs only to this recovery operation.
        fn drop(&mut self) {
            PACING.with(|slot| slot.set(self.0));
        }
    }
    let _restore = Restore(PACING.with(|slot| slot.replace(Some(pace))));
    run()
}

/// Poll the optional caller's pacing between bounded download and decode operations.
pub(super) fn pace() {
    PACING.with(|slot| {
        if let Some(pace) = slot.get() {
            pace();
        }
    });
}
/// Host locks remain reusable across fills and do not serialize distinct archive services.
type DownloadLocks = Mutex<HashMap<&'static str, Arc<Mutex<()>>>>;
static DOWNLOAD: OnceLock<DownloadLocks> = OnceLock::new();

/// Completed days survive later refusals; stopping errors take precedence over skipped days.
#[derive(Clone, Debug)]
pub struct ArchiveFill {
    pub covered: Coverage,
    pub ticks: Vec<Tick>,
    pub deferred: Option<ArchiveError>,
}

/// Serialize downloads per archive host without blocking unrelated venues.
fn download_lock(host: &'static str) -> Arc<Mutex<()>> {
    DOWNLOAD
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(host)
        .or_default()
        .clone()
}

/// Resolve the recorder-owned archive directory below the caller's data directory.
pub fn archive_dir(root: &Path) -> PathBuf {
    root.join(day_cache::ARCHIVE_DIRECTORY)
}

/// Parent data directory, reserve and transfer allowance for one archive walk.
pub struct ArchiveStorage<'a> {
    root: &'a Path,
    reserve: Option<&'a dyn ArchiveReserve>,
    budget: u64,
}

impl<'a> ArchiveStorage<'a> {
    /// Set a standalone byte cap for the transfer and its temporary storage.
    pub fn bounded(root: &'a Path, cap: u64) -> Self {
        Self {
            root,
            reserve: None,
            budget: cap,
        }
    }

    /// Use the host's available storage measurement and a separate transfer allowance.
    pub fn with_reserve(root: &'a Path, reserve: &'a dyn ArchiveReserve, budget: u64) -> Self {
        Self {
            root,
            reserve: Some(reserve),
            budget,
        }
    }

    /// Preserve room for extraction and subsequent tape filing.
    fn disk_budget(&self) -> Option<u64> {
        match self.reserve {
            Some(reserve) => reserve.limit(self.root),
            None => Some(self.budget),
        }
    }

    /// Whether a transfer leaves enough room after applying the extraction allowance.
    pub fn room_for(&self, bytes: u64) -> bool {
        fits_reserve(bytes, self.disk_budget())
    }
}

/// Check the extraction allowance from an already measured byte budget without accessing storage.
#[doc(hidden)]
pub fn fits_reserve(bytes: u64, budget: Option<u64>) -> bool {
    budget.is_some_and(|available| bytes.saturating_mul(EXTRACT_HEADROOM) <= available)
}

/// Streaming response boundary; tests provide readers instead of making HTTP requests.
struct DayResponse {
    status: u16,
    retry_after_s: Option<u32>,
    content_length: Option<u64>,
    reader: Box<dyn Read>,
}

/// Fetch a daily body with a dedicated long-lived HTTPS client and no body buffering.
fn fetch_day(url: &str) -> Result<DayResponse, ArchiveError> {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    let agent = AGENT.get_or_init(|| {
        use ureq::unversioned::transport::{Connector, DefaultConnector};
        ureq::Agent::with_parts(
            ureq::Agent::config_builder()
                .timeout_connect(Some(Duration::from_secs(30)))
                .https_only(true)
                .http_status_as_error(false)
                .build(),
            DefaultConnector::default().chain(transport::ReadTimeout),
            ureq::unversioned::resolver::DefaultResolver::default(),
        )
    });
    let response = agent.get(url).call().map_err(transient)?;
    let status = response.status().as_u16();
    let retry_after_s = response
        .headers()
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse().ok());
    let (_, body) = response.into_parts();
    let content_length = body.content_length();
    Ok(DayResponse {
        status,
        retry_after_s,
        content_length,
        reader: Box::new(body.into_reader()),
    })
}

/// Fill published UTC days, retaining only requested ticks and deleting every downloaded file.
pub fn fill(
    route: ArchiveRoute,
    market: &str,
    spans: &Coverage,
    gate: &ReplayGate,
    storage: ArchiveStorage<'_>,
) -> Result<ArchiveFill, ArchiveError> {
    fill_counted(route, market, spans, gate, storage).0
}

/// Fill a chart's days until it closes, returning only fully decoded days.
#[doc(hidden)]
pub fn fill_cancellable(
    route: ArchiveRoute,
    market: &str,
    spans: &Coverage,
    gate: &ReplayGate,
    storage: ArchiveStorage<'_>,
    cancel: &AtomicBool,
) -> Result<ArchiveFill, ArchiveError> {
    fill_counted_with_cancel(route, market, spans, gate, storage, Some(cancel), fetch_day).0
}

/// Return only this call's received bytes, including bodies that fail before any day completes.
#[doc(hidden)]
pub fn fill_counted(
    route: ArchiveRoute,
    market: &str,
    spans: &Coverage,
    gate: &ReplayGate,
    storage: ArchiveStorage<'_>,
) -> (Result<ArchiveFill, ArchiveError>, u64) {
    fill_counted_with_cancel(route, market, spans, gate, storage, None, fetch_day)
}

/// Count the shared transfer path with optional cancellation for chart requests.
fn fill_counted_with_cancel(
    route: ArchiveRoute,
    market: &str,
    spans: &Coverage,
    gate: &ReplayGate,
    storage: ArchiveStorage<'_>,
    cancel: Option<&AtomicBool>,
    fetch: impl Fn(&str) -> Result<DayResponse, ArchiveError>,
) -> (Result<ArchiveFill, ArchiveError>, u64) {
    let mut remaining = storage.budget;
    let now_ms = crate::clock::now_unix_ms_i64();
    let pending = publication_pending(route, spans, now_ms);
    let root = archive_dir(storage.root);
    let result = fill_at(
        route,
        market,
        spans,
        gate,
        ArchiveRun {
            root: &root,
            days: utc_days_at(spans, now_ms, route.publish_lag_ms()),
            now: Instant::now,
            cancel,
        },
        (|| storage.disk_budget(), &mut remaining),
        fetch,
    );
    let result = result.and_then(|mut fill| {
        if !cancelled(cancel) && pending.is_some() && fill.deferred.is_none() {
            if fill.covered.is_empty() {
                return Err(ArchiveError::NotPublished);
            }
            fill.deferred = Some(ArchiveError::NotPublished);
        }
        Ok(fill)
    });
    (result, storage.budget - remaining)
}

/// Earliest future daily publication touched by the uncovered focus, using the route's lag.
#[doc(hidden)]
pub fn publication_pending(route: ArchiveRoute, spans: &Coverage, now_ms: i64) -> Option<i64> {
    const DAY_MS: i64 = 86_400_000;
    spans
        .spans()
        .iter()
        .filter_map(|&(from, to)| {
            let first = from.div_euclid(DAY_MS);
            let last = to.div_euclid(DAY_MS);
            let first_pending = now_ms
                .saturating_sub(route.publish_lag_ms())
                .div_euclid(DAY_MS);
            let day = first.max(first_pending);
            (day <= last).then(|| {
                day.saturating_add(1)
                    .saturating_mul(DAY_MS)
                    .saturating_add(route.publish_lag_ms())
            })
        })
        .min()
}

/// Retry a late daily file on the next UTC hour, matching recorder catch-up's `next_pass` policy.
#[doc(hidden)]
pub fn next_retry_at(now_ms: i64) -> i64 {
    const HOUR_MS: i64 = 3_600_000;
    now_ms
        .div_euclid(HOUR_MS)
        .saturating_add(1)
        .saturating_mul(HOUR_MS)
}

/// Execute the archive pipeline with injectable transport, clock, root and disk guard.
#[cfg(test)]
fn fill_with(
    route: ArchiveRoute,
    market: &str,
    spans: &Coverage,
    gate: &ReplayGate,
    storage: (&std::path::Path, Vec<Date>),
    limits: (impl Fn() -> Option<u64>, u64),
    fetch: impl Fn(&str) -> Result<DayResponse, ArchiveError>,
) -> Result<ArchiveFill, ArchiveError> {
    let (guard, mut budget) = limits;
    fill_at(
        route,
        market,
        spans,
        gate,
        ArchiveRun {
            root: storage.0,
            days: storage.1,
            now: Instant::now,
            cancel: None,
        },
        (guard, &mut budget),
        fetch,
    )
}

/// Per-run inputs shared by production archive downloads and offline fixtures.
struct ArchiveRun<'a, Clock> {
    root: &'a std::path::Path,
    days: Vec<Date>,
    now: Clock,
    cancel: Option<&'a AtomicBool>,
}

/// Check the chart's close signal without imposing cancellation on other callers.
fn cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|flag| flag.load(Ordering::Relaxed))
}

/// Keep background downloads serialized while letting an expired chart leave the queue.
fn lock_until_cancelled<'a>(
    lock: &'a Mutex<()>,
    cancel: Option<&AtomicBool>,
) -> Option<std::sync::MutexGuard<'a, ()>> {
    let Some(stop) = cancel else {
        return Some(lock.lock().unwrap_or_else(|error| error.into_inner()));
    };
    while !stop.load(Ordering::Relaxed) {
        match lock.try_lock() {
            Ok(guard) => return Some(guard),
            Err(std::sync::TryLockError::Poisoned(error)) => return Some(error.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => {
                std::thread::sleep(Duration::from_millis(20))
            }
        }
    }
    None
}

/// Inject the pass clock so failure expiry can be checked without sleeping.
fn fill_at(
    route: ArchiveRoute,
    market: &str,
    spans: &Coverage,
    gate: &ReplayGate,
    run: ArchiveRun<'_, impl Fn() -> Instant>,
    limits: (impl Fn() -> Option<u64>, &mut u64),
    fetch: impl Fn(&str) -> Result<DayResponse, ArchiveError>,
) -> Result<ArchiveFill, ArchiveError> {
    let mut covered = Coverage::none();
    let mut ticks = Vec::new();
    let mut deferred = None;
    let requested = run.days.len();
    let mut unknown = 0;
    let (guard, budget) = limits;
    let ArchiveRun {
        root,
        days,
        now,
        cancel,
    } = run;
    day_cache::sweep_once(root).map_err(transient)?;
    for day in days {
        if cancelled(cancel) {
            break;
        }
        let before = ticks.len();
        let mut latched = false;
        let mut available = None;
        let before_day = *budget;
        let paths = day_cache::paths(root, route, market, day)?;
        let day_path = paths.file.clone();
        let key = day_cache::in_flight(&day_path);
        let Some(_key) = key.lock(cancel) else { break };
        let result = (|| {
            if cancelled(cancel) {
                return Ok(None);
            }
            let start = utc_midnight_ms(day);
            let inside = spans.clip(&Coverage::one((start, start + 86_400_000 - 1)));
            let url = route.day_url(market, day);
            if cancel.is_some() {
                if let Some(file) = day_cache::cached(root, &url) {
                    extract(route, file, &inside, &mut ticks)?;
                    return Ok(Some(inside));
                }
            }
            if let Some(error) = day_refusal(&paths.file, &guard, now()) {
                latched = true;
                return Err(error);
            }
            let cleanup = day_cache::Cleanup::new(paths);
            // Preserve the host reserve before HTTP without guessing the day's size.
            let snapshot = guard().ok_or(ArchiveError::NoRoom)?;
            available = Some(snapshot);
            let fits = |bytes: u64| bytes.saturating_mul(EXTRACT_HEADROOM) <= snapshot;
            pace();
            {
                let download = download_lock(route.host());
                let Some(_download) = lock_until_cancelled(&download, cancel) else {
                    return Ok(None);
                };
                if cancelled(cancel) {
                    return Ok(None);
                }
                let asked_at = gate.pace_at(route.host(), route.page_interval());
                if cancelled(cancel) {
                    return Ok(None);
                }
                gate.claim(route.host(), Instant::now())
                    .map_err(|seconds| ArchiveError::Throttled {
                        retry_after_s: Some(seconds),
                    })?;
                let response = fetch(&url).inspect_err(|_| {
                    gate.refuse(route.host(), Instant::now());
                })?;
                match response.status {
                    404 => {
                        return Err(missing_day(route, day, crate::clock::now_unix_ms_i64()));
                    }
                    418 | 429 => {
                        match response.retry_after_s {
                            Some(seconds) => {
                                gate.honour_retry_after(route.host(), Instant::now(), seconds)
                            }
                            None => gate.refuse(route.host(), Instant::now()),
                        }
                        return Err(ArchiveError::Throttled {
                            retry_after_s: response.retry_after_s,
                        });
                    }
                    200..=299 => gate.clear(route.host(), asked_at),
                    status => {
                        gate.refuse(route.host(), Instant::now());
                        return Err(ArchiveError::Http(status));
                    }
                }
                // Honor any refusal headers from the request before abandoning its body.
                if cancelled(cancel) {
                    return Ok(None);
                }
                if response
                    .content_length
                    .is_some_and(|length| length > *budget)
                {
                    return Err(ArchiveError::BudgetDeferred);
                }
                if response.content_length.is_some_and(|length| !fits(length)) {
                    return Err(ArchiveError::NoRoom);
                }
                std::fs::create_dir_all(cleanup.file().parent().expect("route directory"))
                    .map_err(transient)?;
                cleanup.check_destination()?;
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(cleanup.part())
                    .map_err(transient)?;
                let expected = response.content_length;
                let copied =
                    copy_bounded(response.reader, &mut file, budget, expected, fits, cancel);
                let received = match copied {
                    Ok(Some(received)) => received,
                    Ok(None) => return Ok(None),
                    Err(ArchiveError::NoRoom) => return Err(ArchiveError::NoRoom),
                    Err(error) => {
                        gate.refuse(route.host(), Instant::now());
                        return Err(error);
                    }
                };
                if expected.is_some_and(|length| length != received) {
                    gate.refuse(route.host(), Instant::now());
                    return Err(ArchiveError::Transient("short archive body".into()));
                }
                drop(file);
                cleanup.check_destination()?;
                std::fs::rename(cleanup.part(), cleanup.file()).map_err(transient)?;
            }
            extract(
                route,
                std::fs::File::open(cleanup.file()).map_err(transient)?,
                &inside,
                &mut ticks,
            )?;
            if cancel.is_some() {
                day_cache::keep_day(root, url, cleanup.file());
            }
            Ok(Some(inside))
        })();
        let result = match result {
            Ok(Some(inside)) => Ok(inside),
            // Cleanup drops the incomplete day without recording a transport failure.
            Ok(None) => break,
            Err(error) => Err(error),
        };
        if !latched {
            note_day_result(day_path, &result, before_day - *budget, available, now());
        }
        match result {
            Ok(inside) => {
                for &span in inside.spans() {
                    covered.add(span);
                }
            }
            Err(error) => {
                ticks.truncate(before);
                let skip = latched
                    || matches!(
                        error,
                        ArchiveError::NotPublished
                            | ArchiveError::UnknownSymbol
                            | ArchiveError::Corrupt(_)
                    );
                if error == ArchiveError::UnknownSymbol {
                    unknown += 1;
                }
                if deferred.is_none() || !skip {
                    deferred = Some(error);
                }
                if !skip {
                    break;
                }
            }
        }
    }
    ticks.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
    // UnknownSymbol describes a whole request only when every requested daily file was missing.
    if unknown > 0 && unknown != requested && deferred == Some(ArchiveError::UnknownSymbol) {
        deferred = Some(ArchiveError::NotPublished);
    }
    if covered.is_empty() {
        if let Some(error) = deferred {
            return Err(error);
        }
    }
    Ok(ArchiveFill {
        covered,
        ticks,
        deferred,
    })
}

/// Classify a daily 404 by publication age before caching it for this process.
fn missing_day(route: ArchiveRoute, day: Date, now_ms: i64) -> ArchiveError {
    let end = utc_midnight_ms(day).saturating_add(86_400_000);
    if now_ms.saturating_sub(end) > route.publish_lag_ms() + 7 * 86_400_000 {
        ArchiveError::UnknownSymbol
    } else {
        ArchiveError::NotPublished
    }
}

/// Check cancellation between reads and headroom every 64 MiB and at EOF.
fn copy_bounded(
    mut reader: impl Read,
    writer: &mut impl std::io::Write,
    budget: &mut u64,
    expected: Option<u64>,
    guard: impl Fn(u64) -> bool,
    cancel: Option<&AtomicBool>,
) -> Result<Option<u64>, ArchiveError> {
    let limit = *budget;
    let mut buffer = [0_u8; 64 * 1024];
    const CHECK_EVERY: u64 = 64 * 1024 * 1024;
    let mut next_check = CHECK_EVERY;
    if !guard(0) {
        return Err(ArchiveError::NoRoom);
    }
    loop {
        if cancelled(cancel) {
            return Ok(None);
        }
        if *budget == 0 {
            return if expected == Some(limit) {
                Ok(Some(limit))
            } else {
                Err(ArchiveError::BudgetDeferred)
            };
        }
        let available = (*budget).min(buffer.len() as u64) as usize;
        // Charge bytes actually received, even if this read also cancelled the request
        // or the following disk write fails.
        let count = reader
            .read(&mut buffer[..available])
            .inspect(|&n| *budget -= n as u64);
        if cancelled(cancel) {
            return Ok(None);
        }
        let count = count.map_err(transient)?;
        let total = limit - *budget;
        if count == 0 {
            return if guard(total) {
                Ok(Some(total))
            } else {
                Err(ArchiveError::NoRoom)
            };
        }
        if total >= next_check {
            if !guard(total) {
                return Err(ArchiveError::NoRoom);
            }
            next_check = total.saturating_add(CHECK_EVERY);
        }
        writer.write_all(&buffer[..count]).map_err(transient)?;
    }
}

/// Stream the compression envelope into the venue parser without materializing the whole day.
fn extract(
    route: ArchiveRoute,
    file: impl Read + std::io::Seek,
    spans: &Coverage,
    out: &mut Vec<Tick>,
) -> Result<(), ArchiveError> {
    pace();
    match route.format() {
        ArchiveFormat::ZipCsv => {
            let mut archive = zip::ZipArchive::new(file).map_err(corrupt)?;
            let csv = PacedRead::new(archive.by_index(0).map_err(corrupt)?);
            csv::parse_binance_agg(BufReader::new(csv), spans, out).map_err(decode_error)?;
        }
        ArchiveFormat::GzCsv => {
            csv::parse_bybit_trading(
                BufReader::new(PacedRead::new(flate2::read::MultiGzDecoder::new(file))),
                spans,
                out,
            )
            .map_err(decode_error)?;
        }
    }
    Ok(())
}

/// Pace decompression and parsing by decoded bytes without holding a download host lock.
struct PacedRead<R> {
    reader: R,
    bytes: usize,
}

impl<R> PacedRead<R> {
    /// Start a fresh decode budget for each daily archive.
    fn new(reader: R) -> Self {
        Self { reader, bytes: 0 }
    }
}

impl<R: Read> Read for PacedRead<R> {
    /// Bound CPU work to roughly one megabyte of decoded CSV between pacing samples.
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.bytes >= 1_048_576 {
            pace();
            self.bytes = 0;
        }
        let len = buffer.len().min(64 * 1024);
        let received = self.reader.read(&mut buffer[..len])?;
        self.bytes += received;
        Ok(received)
    }
}

/// Compression reader failures describe a damaged published file, not HTTP transport.
fn decode_error(error: ArchiveError) -> ArchiveError {
    match error {
        ArchiveError::Transient(message) => ArchiveError::Corrupt(message),
        other => other,
    }
}

/// Preserve compression diagnostics while classifying damaged content permanently.
fn corrupt(error: impl std::fmt::Display) -> ArchiveError {
    ArchiveError::Corrupt(error.to_string())
}

/// Preserve transport and filesystem diagnostics for a later retry.
fn transient(error: impl std::fmt::Display) -> ArchiveError {
    ArchiveError::Transient(error.to_string())
}

/// Enumerate published days using the selected archive's publication lag.
#[doc(hidden)]
pub fn utc_days(route: ArchiveRoute, spans: &Coverage) -> Vec<Date> {
    utc_days_at(
        spans,
        crate::clock::now_unix_ms_i64(),
        route.publish_lag_ms(),
    )
}

/// Unix milliseconds of a UTC date's midnight.
///
/// Every date the archive handles came from a Unix millisecond value through [`utc_days`], so its
/// midnight is always representable.
pub fn utc_midnight_ms(day: Date) -> i64 {
    Offset::UTC
        .to_timestamp(day.to_datetime(jiff::civil::Time::midnight()))
        .expect("UTC midnight")
        .as_millisecond()
}

/// Enumerate unique UTC dates touched by spans, excluding days whose publication lag remains.
fn utc_days_at(spans: &Coverage, now_ms: i64, lag_ms: i64) -> Vec<Date> {
    let mut days = std::collections::BTreeSet::new();
    for &(from, to) in spans.spans() {
        let utc_day = |ms: i64| {
            Timestamp::from_millisecond(ms)
                .ok()
                .map(|time| Offset::UTC.to_datetime(time).date())
        };
        let Some(mut day) = utc_day(from) else {
            continue;
        };
        let Some(last) = utc_day(to) else {
            continue;
        };
        while day <= last {
            let end = utc_midnight_ms(day).saturating_add(86_400_000);
            if end.saturating_add(lag_ms) > now_ms {
                break;
            }
            days.insert(day);
            let Ok(next) = day.tomorrow() else {
                break;
            };
            day = next;
        }
    }
    days.into_iter().collect()
}

/// Why a public archive cannot currently fill the requested tape window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArchiveError {
    /// The daily archive has not been published yet.
    NotPublished,
    /// The venue does not recognize this market.
    UnknownSymbol,
    /// The host refused requests until its header wait or shared backoff expires.
    Throttled { retry_after_s: Option<u32> },
    /// Downloading or filing the archive would cross the host's disk reserve.
    NoRoom,
    /// The current pass cannot admit this response body; replay callers have no pass budget.
    BudgetDeferred,
    /// The archive host answered with this unexpected HTTP status; retried like a transport
    /// failure, kept apart only so the station can say the venue answered.
    Http(u16),
    /// Transport or local filesystem access requires a later retry.
    Transient(String),
    /// Published content is malformed and must not be retried as a transport failure.
    Corrupt(String),
}

#[cfg(test)]
mod tests;
