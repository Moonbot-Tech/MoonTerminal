//! Shared settings read live by the tape and price recorders.

use std::sync::Arc;
use std::sync::atomic::{AtomicU16, AtomicU32, Ordering};

use moon_tape_model::ticks::tail::{clamp_min_tail_s, record_tail_ms};

/// Clones share the current settings and the catch-up invalidation callback.
#[derive(Clone)]
pub struct LiveWindow(Arc<Values>);

/// The retention horizon is stored in days so its absolute edge can advance with the clock.
struct Values {
    margin_s: AtomicU32,
    min_tail_s: AtomicU32,
    long_position_min: AtomicU32,
    max_age_days: AtomicU16,
    window_changed: Box<dyn Fn() + Send + Sync>,
}

impl LiveWindow {
    /// Create an independent window. Host-specific picker bounds are applied before writing.
    pub fn new(
        margin_s: u32,
        min_tail_s: u32,
        long_position_min: u32,
        max_age_days: u16,
        window_changed: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(Values {
            margin_s: AtomicU32::new(margin_s),
            min_tail_s: AtomicU32::new(clamp_min_tail_s(min_tail_s)),
            long_position_min: AtomicU32::new(long_position_min),
            max_age_days: AtomicU16::new(max_age_days),
            window_changed: Box::new(window_changed),
        }))
    }

    /// Install persisted startup values before the host makes them visible to replay readers.
    #[doc(hidden)]
    pub fn initialize_replay(&self, margin_s: u32, long_position_min: u32) {
        self.0.margin_s.store(margin_s, Ordering::Relaxed);
        self.0
            .long_position_min
            .store(long_position_min, Ordering::Relaxed);
    }

    /// Read the configured lead and margin in seconds.
    pub fn margin_s(&self) -> u32 {
        self.0.margin_s.load(Ordering::Relaxed)
    }

    /// Read the current margin in the replay model's milliseconds.
    pub fn margin_ms(&self) -> i64 {
        i64::from(self.margin_s()) * 1_000
    }

    /// Change the margin and invalidate catch-up only when the effective setting changes.
    pub fn set_margin_s(&self, secs: u32) {
        if self.0.margin_s.swap(secs, Ordering::Relaxed) != secs {
            (self.0.window_changed)();
        }
    }

    /// Read the threshold in the host's picker units.
    pub fn long_position_min(&self) -> u32 {
        self.0.long_position_min.load(Ordering::Relaxed)
    }

    /// Read the threshold in milliseconds for window construction.
    pub fn long_position_ms(&self) -> i64 {
        i64::from(self.long_position_min()) * 60_000
    }

    /// Change the long-position threshold and invalidate settled catch-up windows.
    pub fn set_long_position_min(&self, minutes: u32) {
        if self.0.long_position_min.swap(minutes, Ordering::Relaxed) != minutes {
            (self.0.window_changed)();
        }
    }

    /// Read the tuner's current shortest-tail floor in seconds.
    pub fn min_tail_s(&self) -> u32 {
        self.0.min_tail_s.load(Ordering::Relaxed)
    }

    /// Read the required tail using the margin already captured by this consumer.
    pub fn tail_for_margin_ms(&self, margin_ms: i64) -> i64 {
        record_tail_ms(self.min_tail_s(), margin_ms)
    }

    /// Read the required tail when the consumer has not pinned a margin.
    pub fn record_tail_ms(&self) -> i64 {
        record_tail_ms(self.min_tail_s(), self.margin_ms())
    }

    /// Publish the clamped floor and invalidate only when the resulting tail changes.
    pub fn set_min_tail_s(&self, secs: u32) {
        let margin = self.margin_ms();
        let secs = clamp_min_tail_s(secs);
        let before = self.0.min_tail_s.swap(secs, Ordering::Relaxed);
        if record_tail_ms(before, margin) != record_tail_ms(secs, margin) {
            (self.0.window_changed)();
        }
    }

    /// Read the retention horizon in days, where zero retains all ages.
    pub fn max_age_days(&self) -> u16 {
        self.0.max_age_days.load(Ordering::Relaxed)
    }

    /// Publish the horizon and return its previous value for the caller's purge decisions.
    /// The host coordinates retention invalidation with its other switches.
    pub fn swap_max_age_days(&self, days: u16) -> u16 {
        self.0.max_age_days.swap(days, Ordering::Relaxed)
    }

    /// Compute the earliest retained timestamp for this pass, including the keep-forever case.
    pub fn retention_edge_ms(&self, now_ms: i64) -> Option<i64> {
        let days = self.max_age_days();
        (days != 0).then(|| now_ms.saturating_sub(i64::from(days) * 86_400_000))
    }
}

#[cfg(test)]
mod tests;
