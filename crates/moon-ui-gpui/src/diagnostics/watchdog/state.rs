//! Clock-fed monitor. No GPUI, filesystem, sleeps or system clock reads.

use moon_core::problem_report::{freezes::Freeze, runs::OpenFreeze};

/// The UI's last real stamp is kept apart from the baseline after waking from sleep.
pub(super) struct Monitor {
    tick: i64,
    saved: i64,
    sampled: i64,
    stamp: Option<i64>,
    baseline: i64,
    responsive: bool,
    measuring: Option<OpenFreeze>,
    pub open: Option<OpenFreeze>,
}

/// Actions to apply on the service thread.
#[derive(Default)]
pub(super) struct Update {
    pub save: bool,
    pub sample: bool,
    pub recovery: bool,
    pub finished: Option<Freeze>,
}

impl Monitor {
    /// Startup has no UI clock until the first coordination tick.
    pub fn new(now: i64) -> Self {
        Self {
            tick: now,
            saved: now,
            sampled: now,
            stamp: None,
            baseline: now,
            responsive: false,
            measuring: None,
            open: None,
        }
    }

    /// The duration of our own writes cannot be evidence of suspend.
    pub fn advance(
        &mut self,
        now: i64,
        stamp: Option<i64>,
        writing: i64,
        recovered: u64,
        operation: impl FnOnce() -> Option<String>,
        hung: impl FnOnce() -> bool,
    ) -> Update {
        let elapsed = now.saturating_sub(self.tick);
        self.tick = now;
        let mut update = Update {
            sample: stamp.is_some()
                && (self.stamp.is_none() || now.saturating_sub(self.sampled) >= 60_000),
            recovery: recovered != 0,
            ..Default::default()
        };
        let slept = elapsed < 0 || elapsed.saturating_sub(writing) > 2000;
        if slept {
            self.baseline = now;
            self.responsive = false;
            self.measuring = None;
            update.save = self.open.take().is_some();
            if elapsed < 0 {
                self.sampled = now;
                self.saved = now;
            }
        }
        if let Some(ui) = stamp {
            if self.stamp != stamp {
                if self.stamp.is_some()
                    && !self.responsive
                    && !slept
                    && ui.saturating_sub(self.baseline) >= 1000
                {
                    update.finished = Some(Freeze {
                        since: self.baseline,
                        end: ui,
                        operation: self.measuring.take().and_then(|f| f.operation),
                    });
                }
                update.save |= self.stamp.is_none() || self.open.take().is_some();
                self.measuring = None;
                self.responsive = false;
                self.stamp = stamp;
                self.baseline = if slept { now } else { ui };
            }
            let age = now.saturating_sub(self.baseline);
            if age >= 1000 && self.measuring.is_none() {
                self.measuring = Some(OpenFreeze {
                    since: self.baseline,
                    operation: operation(),
                });
            }
            if age >= 5000 && self.open.is_none() {
                if hung() {
                    self.open = self.measuring.clone();
                    self.responsive = false;
                    update.save = true;
                } else {
                    self.responsive = true;
                    self.measuring = None;
                    self.baseline = now;
                }
            }
        }
        update.save |= update.sample || update.recovery || now.saturating_sub(self.saved) >= 10_000;
        if update.sample {
            self.sampled = now;
        }
        if update.save {
            self.saved = now;
        }
        update
    }
}
