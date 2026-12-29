//! The only periodic run-file writer. Never reads an entity or enters GPUI.

mod state;

use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use moon_core::problem_report::{
    freezes,
    input::Origin,
    runs::{self, Fact, RunOwner},
};
use moon_core::util::now_unix_ms_i64;

use crate::diag::stall;

static START: OnceLock<Instant> = OnceLock::new();
static TICKS: state::Ticks = state::Ticks::new();
static RECOVERY: Recovery = Recovery {
    active: AtomicU64::new(0),
    ended: AtomicI64::new(0),
    published: AtomicU64::new(0),
    recovered: AtomicU64::new(0),
};
static SERVICE: OnceLock<Service> = OnceLock::new();

/// One queue orders paint receipts before shutdown releases the instance lock.
enum Request {
    Report(ReportAction),
    Shutdown { clean: bool, done: Sender<()> },
}

/// A pre-paint timeout disarms the guard without retiring the offer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReportAction {
    Prepare,
    Defer,
    Painted,
    Timeout,
    Release,
}

/// The UI requests a synced guard only once it has a painted group window.
pub(crate) enum Report {
    Pending,
    Ready(Box<Origin>),
}

/// Unpark avoids allocating or queueing messages on coordination ticks.
struct Service {
    thread: Thread,
    requests: Sender<Request>,
    reports: Mutex<Option<Receiver<Report>>>,
}

/// Only boot with an instance guard can claim the startup review.
pub(crate) fn reports(primary: bool) -> Option<Receiver<Report>> {
    SERVICE.get()?.take_reports(primary)
}

impl Service {
    /// A secondary launch must leave the primary's one-shot receiver untouched.
    fn take_reports(&self, primary: bool) -> Option<Receiver<Report>> {
        if !primary {
            return None;
        }
        self.reports.lock().ok()?.take()
    }
}

/// Keep all disk work on the single run owner.
fn request(message: Request) -> bool {
    let Some(service) = SERVICE.get() else {
        return false;
    };
    if service.requests.send(message).is_err() {
        return false;
    }
    service.thread.unpark();
    true
}

/// The UI never waits for a disk operation.
pub(crate) fn send_report(action: ReportAction) {
    request(Request::Report(action));
}

/// The same origin serves both threads, even when the wall clock changes.
fn elapsed() -> i64 {
    START.get().map_or(0, |t| t.elapsed().as_millis() as i64)
}

/// A later, faster hook cannot acknowledge another thread still inside its symbolizer.
#[derive(Default)]
struct Recovery {
    active: AtomicU64,
    ended: AtomicI64,
    published: AtomicU64,
    recovered: AtomicU64,
}

impl Recovery {
    /// Register before assigning a sequence, so no later sequence can pass this hook.
    fn begin(&self) {
        self.active.fetch_add(1, Ordering::AcqRel);
    }

    /// The last returning hook starts the grace period for the entire batch.
    fn end(&self, count: u64, now: i64) {
        self.ended.fetch_max(now, Ordering::Release);
        self.published.fetch_max(count, Ordering::Release);
        self.active.fetch_sub(1, Ordering::Release);
    }

    /// Only a real UI tick one second after return can prove continued liveness.
    fn stamp(&self, now: i64) -> bool {
        let pending = self.published.load(Ordering::Acquire);
        pending > self.recovered.load(Ordering::Relaxed)
            && self.active.load(Ordering::Acquire) == 0
            && now - self.ended.load(Ordering::Acquire) >= 1000
            && self.recovered.fetch_max(pending, Ordering::Release) < pending
    }
}

/// Measure the coordination interval independently of watchdog polling.
pub(crate) fn stamp() {
    let now = elapsed();
    TICKS.stamp(now);
    if RECOVERY.stamp(now)
        && let Some(service) = SERVICE.get()
    {
        service.thread.unpark();
    }
}

/// Enter only for a panic outside a guarded draw.
pub(crate) fn panic_started() {
    RECOVERY.begin();
}

/// Publish after the last potentially blocking operation of the hook.
pub(crate) fn panicked(count: u64) {
    RECOVERY.end(count, elapsed());
}

/// Called once, with the install lock held, before native crash handlers are armed.
pub(crate) fn start() {
    let now = now_unix_ms_i64();
    let _ = START.set(Instant::now());
    let owner = match RunOwner::open(
        option_env!("MOONTERMINAL_GIT_REV").unwrap_or("unknown"),
        now,
    ) {
        Ok(owner) => owner,
        Err(e) => {
            log::warn!("run diagnostics unavailable: {}", e.kind());
            return;
        }
    };
    stall::watch_ui();
    #[cfg(windows)]
    let ui = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
    #[cfg(not(windows))]
    let ui = 0;
    let (requests, rx) = mpsc::channel();
    let (send, reports) = mpsc::channel();
    match thread::Builder::new()
        .name("moon-watchdog".into())
        .spawn(move || watch(owner, rx, send, ui, now))
    {
        Ok(handle) => {
            let _ = SERVICE.set(Service {
                thread: handle.thread().clone(),
                requests,
                reports: Mutex::new(Some(reports)),
            });
        }
        Err(e) => log::warn!("watchdog unavailable: {}", e.kind()),
    }
}

/// The quit future owns the finalizer even if GPUI times out before polling it.
pub(crate) struct FinishRun;

impl Drop for FinishRun {
    /// Never label fatal unwinding as an orderly exit.
    fn drop(&mut self) {
        if !std::thread::panicking() {
            shutdown(true);
        }
    }
}

/// The synchronous quit observer and the lock owner send distinct, ordered marks.
pub(crate) fn shutdown(clean: bool) {
    let (done, ack) = mpsc::channel();
    if request(Request::Shutdown { clean, done }) {
        let _ = ack.recv_timeout(Duration::from_secs(2));
    }
}

/// Check the native UI thread only after five seconds without a coordination tick.
#[cfg(windows)]
fn hung(ui: u32) -> bool {
    use windows::Win32::Foundation::{
        ERROR_SUCCESS, ERROR_TIMEOUT, GetLastError, HWND, LPARAM, SetLastError, WPARAM,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumThreadWindows, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_NULL,
    };

    /// A single top-level window suffices: every window on this thread uses the same queue.
    unsafe extern "system" fn probe(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
        // SAFETY: EnumThreadWindows calls synchronously with a pointer to our local result.
        unsafe {
            SetLastError(ERROR_SUCCESS);
            let sent = SendMessageTimeoutW(
                hwnd,
                WM_NULL,
                WPARAM(0),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                200,
                None,
            );
            *(data.0 as *mut bool) =
                sent.0 == 0 && matches!(GetLastError(), ERROR_SUCCESS | ERROR_TIMEOUT);
        }
        false.into()
    }
    let mut timeout = false;
    unsafe {
        let _ = EnumThreadWindows(
            ui,
            Some(probe),
            LPARAM(std::ptr::addr_of_mut!(timeout) as isize),
        );
    }
    timeout
}

/// Other platforms rely on coordination progress alone.
#[cfg(not(windows))]
fn hung(_: u32) -> bool {
    true
}

/// The handoff needs only the three disk operations on a single pending report.
trait ReportOwner<R> {
    /// Return the origin only after arming the opening guard.
    fn prepare(&mut self, report: &R) -> std::io::Result<Origin>;
    /// Acknowledge the reported incidents.
    fn paint(&mut self, report: &R) -> std::io::Result<()>;
    /// Clear the guard independently of acknowledgement.
    fn release(&mut self) -> std::io::Result<()>;
}

impl ReportOwner<runs::PendingReport> for RunOwner {
    /// Sync the guard before returning the origin to the UI.
    fn prepare(&mut self, report: &runs::PendingReport) -> std::io::Result<Origin> {
        self.begin_report(report)
    }

    /// Acknowledge even when presentation came after the timeout.
    fn paint(&mut self, report: &runs::PendingReport) -> std::io::Result<()> {
        self.paint_report(report)
    }

    /// Never change history merely because the guard ended.
    fn release(&mut self) -> std::io::Result<()> {
        self.release_report()
    }
}

/// The same evidence and reply channel survive any number of lost hosts.
struct Offer<R> {
    report: R,
    reply: Sender<Report>,
}

impl<R> Offer<R> {
    /// Return whether a later UI request is still expected.
    fn handle(&self, owner: &mut impl ReportOwner<R>, action: ReportAction) -> bool {
        match action {
            ReportAction::Prepare => match owner.prepare(&self.report) {
                Ok(origin) => {
                    if self.reply.send(Report::Ready(Box::new(origin))).is_ok() {
                        return true;
                    }
                    Self::release(owner);
                    false
                }
                Err(e) => {
                    log::warn!("report opening skipped: {}", e.kind());
                    false
                }
            },
            ReportAction::Painted => {
                if let Err(e) = owner.paint(&self.report) {
                    log::warn!("report acknowledgement failed: {}", e.kind());
                }
                log::info!(target: "moon_core", "run report painted");
                true
            }
            ReportAction::Timeout => {
                Self::release(owner);
                true
            }
            ReportAction::Defer | ReportAction::Release => {
                Self::release(owner);
                action == ReportAction::Defer && self.reply.send(Report::Pending).is_ok()
            }
        }
    }

    /// Preserve the warning when a failed sync leaves the previous checkpoint on disk.
    fn release(owner: &mut impl ReportOwner<R>) {
        match owner.release() {
            Ok(()) => log::info!(target: "moon_core", "run report released"),
            Err(e) => log::warn!("report guard release failed: {}", e.kind()),
        }
    }
}

/// Own the run descriptor until the clean mark. No UI lock spans a disk operation.
fn watch(mut owner: RunOwner, rx: Receiver<Request>, reports: Sender<Report>, ui: u32, start: i64) {
    let mut offer = match owner.review_previous(start) {
        Ok(Some(report)) if reports.send(Report::Pending).is_ok() => Some(Offer {
            report,
            reply: reports,
        }),
        Ok(_) => {
            drop(reports);
            None
        }
        Err(e) => {
            drop(reports);
            log::warn!("run history unavailable: {}", e.kind());
            None
        }
    };
    let mut monitor = state::Monitor::new(start);
    let mut writing = 0;
    let mut retry = false;
    let mut synced = 0;
    loop {
        thread::park_timeout(Duration::from_millis(250));
        let started = Instant::now();
        while let Ok(request) = rx.try_recv() {
            match request {
                Request::Report(action) => {
                    if offer
                        .as_ref()
                        .is_some_and(|o| !o.handle(&mut owner, action))
                    {
                        offer = None;
                    }
                }
                Request::Shutdown { clean, done } => {
                    if let Err(e) = owner.shutdown(
                        now_unix_ms_i64(),
                        clean,
                        RECOVERY.recovered.load(Ordering::Acquire),
                    ) {
                        log::warn!("run shutdown mark failed: {}", e.kind());
                    }
                    let _ = done.send(());
                    if clean {
                        return;
                    }
                }
            }
        }
        // A guarded hook bypasses panic_started. Only the catch knows it returned.
        if let Some(sequence) = runs::crash_log().and_then(runs::CrashLog::take_unmarked_return) {
            RECOVERY.begin();
            RECOVERY.end(sequence, elapsed());
        }
        let recovered = RECOVERY.recovered.load(Ordering::Acquire);
        let pending = if recovered > synced { recovered } else { 0 };
        let time = state::Time {
            mono: elapsed(),
            utc: now_unix_ms_i64(),
        };
        let progress = TICKS.take(time.mono);
        let stamp = progress.stamp.map(|t| time.label(t));
        let now = time.utc;
        let changes = state::Changes {
            logs: runs::log_revision(),
            recovery: pending != 0,
        };
        let update = monitor.advance(time, progress, writing, changes, stall::operation, || {
            hung(ui)
        });
        if let Some(freeze) = update.finished {
            freezes::finish(freeze);
        }
        if update.sample
            && let Some(rss_mb) = moon_core::metrics::last_rss_mb()
        {
            runs::note(Fact::Memory { at: now, rss_mb });
        }
        if update.save || retry {
            let saved = owner.checkpoint(
                now,
                stamp,
                monitor.open.clone(),
                update.facts || retry,
                pending,
            );
            if let Err(e) = saved {
                if !retry {
                    log::warn!("run checkpoint failed: {}", e.kind());
                }
                retry = true;
            } else {
                retry = false;
                synced = recovered;
            }
        }
        writing = started.elapsed().as_millis() as i64;
    }
}

#[cfg(test)]
mod tests;
