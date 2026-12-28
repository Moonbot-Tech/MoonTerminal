//! The only periodic run-file writer. Never reads an entity or enters GPUI.

mod state;

use std::sync::OnceLock;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use moon_core::problem_report::{
    freezes,
    runs::{self, Fact, RunOwner, Verdict},
};
use moon_core::util::now_unix_ms_i64;

use crate::diag::stall;

static STAMP: AtomicI64 = AtomicI64::new(0);
static PANIC: AtomicU64 = AtomicU64::new(0);
static RECOVERED: AtomicU64 = AtomicU64::new(0);
static SERVICE: OnceLock<Service> = OnceLock::new();

/// Shutdown must have a durable acknowledgement before the instance lock goes away.
struct Shutdown {
    clean: bool,
    done: Sender<()>,
}

/// Unpark avoids allocating or queueing messages on coordination ticks.
struct Service {
    thread: Thread,
    shutdown: Sender<Shutdown>,
}

/// Record one UTC stamp, waking the watchdog early only for a pending panic.
pub(crate) fn stamp() {
    let pending = PANIC.swap(0, Ordering::Acquire);
    STAMP.store(now_unix_ms_i64(), Ordering::Release);
    if pending != 0 {
        RECOVERED.fetch_max(pending, Ordering::Release);
        if let Some(service) = SERVICE.get() {
            service.thread.unpark();
        }
    }
}

/// A later UI tick must acknowledge the newest panic, even with concurrent hooks.
pub(crate) fn panicked(count: u64) {
    PANIC.fetch_max(count, Ordering::Release);
}

/// Called once, with the install lock held, before native crash handlers are armed.
pub(crate) fn start() {
    let now = now_unix_ms_i64();
    let Ok(owner) = RunOwner::open(
        option_env!("MOONTERMINAL_GIT_REV").unwrap_or("unknown"),
        now,
    ) else {
        log::warn!("run diagnostics unavailable");
        return;
    };
    match runs::review_previous(now) {
        Ok(previous) => {
            let verdict = runs::newest_unseen(&previous, now);
            let (kind, at) = match verdict.map(|(_, assessment)| assessment.verdict) {
                Some(Verdict::Crash { at }) => ("crash", Some(at)),
                Some(Verdict::Frozen { since, .. }) => ("frozen", Some(since)),
                _ => ("none", None),
            };
            log::info!(target: "moon_core", "run verdict={kind} utc_ms={at:?}");
        }
        Err(e) => log::warn!("run history unavailable: {}", e.kind()),
    }
    stall::watch_ui();
    #[cfg(windows)]
    let ui = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
    #[cfg(not(windows))]
    let ui = 0;
    let (shutdown, rx) = mpsc::channel();
    match thread::Builder::new()
        .name("moon-watchdog".into())
        .spawn(move || watch(owner, rx, ui, now))
    {
        Ok(handle) => {
            let _ = SERVICE.set(Service {
                thread: handle.thread().clone(),
                shutdown,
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
    let Some(service) = SERVICE.get() else { return };
    let (done, ack) = mpsc::channel();
    if service.shutdown.send(Shutdown { clean, done }).is_ok() {
        service.thread.unpark();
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

/// Own the run descriptor until the clean mark. No UI lock spans a disk operation.
fn watch(mut owner: RunOwner, rx: Receiver<Shutdown>, ui: u32, start: i64) {
    let mut monitor = state::Monitor::new(start);
    let mut writing = 0;
    let mut retry = false;
    let mut synced = 0;
    loop {
        thread::park_timeout(Duration::from_millis(250));
        if let Ok(request) = rx.try_recv() {
            if let Err(e) = owner.shutdown(now_unix_ms_i64(), request.clean) {
                log::warn!("run shutdown mark failed: {}", e.kind());
            }
            let _ = request.done.send(());
            if request.clean {
                return;
            }
            continue;
        }
        let recovered = RECOVERED.load(Ordering::Acquire);
        let pending = if recovered > synced { recovered } else { 0 };
        let stamp = STAMP.load(Ordering::Acquire);
        let stamp = (stamp > 0).then_some(stamp);
        let now = now_unix_ms_i64();
        let update = monitor.advance(now, stamp, writing, pending, stall::operation, || hung(ui));
        writing = 0;
        if let Some(freeze) = update.finished {
            freezes::finish(freeze);
        }
        if update.sample
            && let Some(rss_mb) = moon_core::metrics::last_rss_mb()
        {
            runs::note(Fact::Memory { at: now, rss_mb });
        }
        if update.save || retry {
            let started = Instant::now();
            let saved = owner.checkpoint(
                now,
                stamp,
                monitor.open.clone(),
                update.sample || retry,
                pending,
            );
            writing = started.elapsed().as_millis() as i64;
            if let Err(e) = saved {
                if !retry {
                    log::warn!("run checkpoint failed: {}", e.kind());
                }
                retry = true;
            } else {
                retry = false;
                if update.recovery {
                    synced = recovered;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
