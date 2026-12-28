//! Clock-fed monitor. Only consecutive UI ticks can prove a completed freeze.

use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};

use moon_core::problem_report::{freezes::Freeze, runs::OpenFreeze};

/// Milliseconds since startup and the corresponding wall-clock label.
#[derive(Clone, Copy)]
pub(super) struct Time {
    pub mono: i64,
    pub utc: i64,
}

impl Time {
    /// Apply a duration without charging a wall-clock correction to the UI.
    pub fn label(self, tick: i64) -> i64 {
        self.utc.saturating_sub(self.mono.saturating_sub(tick))
    }
}

/// Single UI producer. Pack duration and the low end bits together for an atomic maximum.
pub(super) struct Ticks {
    last: AtomicI64,
    longest: AtomicU64,
}

impl Ticks {
    /// Zero is a valid tick, including immediately after startup.
    pub const fn new() -> Self {
        Self {
            last: AtomicI64::new(-1),
            longest: AtomicU64::new(0),
        }
    }

    /// No watchdog delay can lengthen the gap between two real stamps.
    pub fn stamp(&self, now: i64) {
        let last = self.last.swap(now, Ordering::Release);
        if last >= 0 && now - last >= 1000 {
            let duration = (now - last).min(u32::MAX as i64) as u64;
            self.longest
                .fetch_max(duration << 32 | now as u32 as u64, Ordering::Release);
        }
    }

    /// Reconstruct the end in the current monotonic epoch, including across a low-word wrap.
    pub fn take(&self, now: i64) -> Progress {
        let gap = self.longest.swap(0, Ordering::Acquire);
        let last = self.last.load(Ordering::Acquire);
        let end = now - (now as u32).wrapping_sub(gap as u32) as i32 as i64;
        Progress {
            stamp: (last >= 0).then_some(last),
            gap: (gap != 0).then_some((end - (gap >> 32) as i64, end)),
        }
    }
}

/// One poll can observe many stamps but only the longest completed interval.
#[derive(Default)]
pub(super) struct Progress {
    pub stamp: Option<i64>,
    pub gap: Option<(i64, i64)>,
}

/// Publication counters sampled before the corresponding snapshot.
#[derive(Default)]
pub(super) struct Changes {
    pub logs: u64,
    pub recovery: bool,
    pub caught: u64,
}

/// Timers use the monotonic clock. The wall delta only detects sleep on platforms pausing it.
pub(super) struct Monitor {
    tick: Time,
    saved: i64,
    sampled: i64,
    logs: u64,
    dirty: Option<i64>,
    caught: u64,
    stamp: Option<i64>,
    baseline: i64,
    ignore_before: i64,
    measuring: Option<OpenFreeze>,
    pub open: Option<OpenFreeze>,
}

/// Actions to apply on the service thread.
#[derive(Default)]
pub(super) struct Update {
    pub save: bool,
    pub sample: bool,
    pub facts: bool,
    pub finished: Option<Freeze>,
}

impl Monitor {
    /// Startup has no UI clock until the first coordination tick.
    pub fn new(utc: i64) -> Self {
        Self {
            tick: Time { mono: 0, utc },
            saved: 0,
            sampled: 0,
            logs: 0,
            dirty: None,
            caught: 0,
            stamp: None,
            baseline: 0,
            ignore_before: 0,
            measuring: None,
            open: None,
        }
    }

    /// Exclude the entire service turn from the sleep detector, including blocked logging.
    pub fn advance(
        &mut self,
        time: Time,
        progress: Progress,
        writing: i64,
        changes: Changes,
        operation: impl FnOnce() -> Option<String>,
        hung: impl FnOnce() -> bool,
    ) -> Update {
        let now = time.mono;
        let elapsed = now - self.tick.mono;
        let slept = elapsed - writing > 2000
            || time
                .utc
                .saturating_sub(self.tick.utc)
                .saturating_sub(elapsed)
                > 2000;
        self.tick = time;
        let mut update = Update::default();
        if slept {
            self.baseline = now;
            self.ignore_before = now;
            self.measuring = None;
            update.save = self.open.take().is_some();
        }
        if let Some((start, end)) = progress.gap
            && start >= self.ignore_before
        {
            update.finished = Some(Freeze {
                since: time.label(start),
                end: time.label(end),
                operation: (start == self.baseline)
                    .then(|| self.measuring.take()?.operation)
                    .flatten(),
            });
        }
        if let Some(ui) = progress.stamp {
            update.sample = self.stamp.is_none() || now - self.sampled >= 60_000;
            if self.stamp != Some(ui) {
                update.save |= self.open.take().is_some();
                self.measuring = None;
                self.stamp = Some(ui);
                self.baseline = ui.max(self.ignore_before);
            }
            let age = now - self.baseline;
            if age >= 1000 && self.measuring.is_none() {
                self.measuring = Some(OpenFreeze {
                    since: time.label(self.baseline),
                    operation: operation(),
                });
            }
            if age >= 5000 && self.open.is_none() {
                if hung() {
                    self.open = self.measuring.clone();
                    update.save = true;
                } else {
                    self.measuring = None;
                    self.ignore_before = now;
                    self.baseline = now;
                }
            }
        }
        if changes.logs != self.logs {
            self.dirty.get_or_insert(now);
        }
        update.facts = update.sample || self.dirty.is_some_and(|first| now - first >= 2000);
        if update.facts {
            self.logs = changes.logs;
            self.dirty = None;
        }
        if update.sample {
            self.sampled = now;
        }
        update.save |= update.facts
            || changes.recovery
            || now - self.saved >= 10_000
            || (changes.caught > self.caught && now - self.saved >= 2000);
        if update.save {
            self.saved = now;
            self.caught = changes.caught;
        }
        update
    }
}
