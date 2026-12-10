//! The shared application wall clock and Unix-time readings.

use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How far the application's clock stands from the system's, in milliseconds.
///
/// Zero in every ordinary run. [`pin_clock`] sets it once, for a run that has to show one known
/// moment rather than whenever it happens to be started.
static CLOCK_SHIFT_MS: AtomicI64 = AtomicI64::new(0);

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    /// Fixture time scoped to its caller and explicitly inherited by its writer threads.
    static FROZEN_CLOCK: std::cell::Cell<Option<SystemTime>> = const { std::cell::Cell::new(None) };
}

/// Read the fixture time to pass to a writer before starting its thread.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn frozen_clock() -> Option<SystemTime> {
    FROZEN_CLOCK.get()
}

/// Restores the previous fixture scope on the same thread, including on unwind.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub struct FrozenClock(Option<SystemTime>, std::marker::PhantomData<*const ()>);

#[cfg(any(test, feature = "test-support"))]
impl Drop for FrozenClock {
    /// Reinstates the prior reading on the same thread.
    fn drop(&mut self) {
        FROZEN_CLOCK.set(self.0);
    }
}

/// Freeze wall-clock reads on the current thread until the returned guard is dropped.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn freeze_clock(clock: Option<SystemTime>) -> FrozenClock {
    FrozenClock(FROZEN_CLOCK.replace(clock), std::marker::PhantomData)
}

/// Start the application's clock at `at_ms` (Unix milliseconds) and let it run from there.
///
/// For the UI capture build: its pictures describe a recorded month of trades, and against the
/// system clock every period the interface offers — today, this month, the calendar, the chart's
/// live edge — falls in a month with no trades at all, and two runs a day apart describe two
/// different applications. Time still RUNS from the new origin: a stopped clock would freeze every
/// timer that waits for a wall-clock boundary and stamp every synthetic tick with one instant.
///
/// Only for a run on its own data folder with no live service: [`now_unix_secs`] and its siblings
/// follow the pin, so what they stamp lands in that folder at the pinned date, and what they compare
/// with an outside clock — a rate limit's reset from the update server, Telegram's `auth_date` — is
/// misjudged by the whole shift.
///
/// Call it before anything reads the clock: a reader that already holds a system-time reading and
/// later compares it with this clock sees the shift as a jump.
///
/// Args:
///     at_ms: The moment the clock reads right now, in Unix milliseconds.
pub fn pin_clock(at_ms: i64) {
    let real = unix_ms_i64_of(SystemTime::now());
    CLOCK_SHIFT_MS.store(at_ms.saturating_sub(real), Ordering::Relaxed);
}

/// The application's current time: the system clock, moved by [`pin_clock`] when a run pinned it.
///
/// For a reading of "now" that is shown, or compared with what the application stores. Direct
/// `SystemTime::now()` remains where it cannot matter or must not move: readings compared only with
/// each other (how long the Strategies window was closed, the Assets render cadence), a file's age,
/// a random seed, a key's expiry from a live core, and the moment a licence was accepted.
pub fn now() -> SystemTime {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(clock) = frozen_clock() {
        return clock;
    }
    shifted(SystemTime::now(), CLOCK_SHIFT_MS.load(Ordering::Relaxed))
}

/// `real` moved by `shift_ms`, either way; `real` itself when the result would leave `SystemTime`'s
/// range, so a pinned clock can never make the application's time unreadable.
fn shifted(real: SystemTime, shift_ms: i64) -> SystemTime {
    let by = Duration::from_millis(shift_ms.unsigned_abs());
    let moved = if shift_ms >= 0 {
        real.checked_add(by)
    } else {
        real.checked_sub(by)
    };
    moved.unwrap_or(real)
}

/// Current Unix time in whole seconds (`u64`) for absolute network scheduling deadlines.
/// Returns `0` if the system clock precedes the Unix epoch.
pub fn now_unix_secs() -> u64 {
    now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Current Unix time in milliseconds (`f64`), on the same scale as market tick `time_ms` values.
/// Returns `0.0` if `duration_since(UNIX_EPOCH)` fails because the system time precedes the epoch.
pub fn now_unix_ms() -> f64 {
    now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

/// Current Unix time in whole milliseconds (`i64`) for log timestamps and database records.
/// Returns `0` if `duration_since(UNIX_EPOCH)` fails because the system time precedes the epoch.
pub fn now_unix_ms_i64() -> i64 {
    now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Whole Unix milliseconds (`i64`) of an arbitrary `SystemTime`, for stamping a value whose clock
/// reading the caller already holds. Returns `0` for a time before the epoch, like its siblings.
pub fn unix_ms_i64_of(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests;
