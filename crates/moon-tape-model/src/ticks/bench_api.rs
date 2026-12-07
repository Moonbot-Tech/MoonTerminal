//! Model internals used by the terminal's offline replay harness.

use std::collections::HashMap;

use super::Deal;
use crate::tape::{Side, Tick};

/// Take placement delay used in replay and the offline stop-log comparison.
pub fn take_latency_ms(deal: &Deal, model: &super::ModelSettings) -> i64 {
    super::exit::line::take_latency_ms(deal, model)
}

/// Tape side sampled by a stop, shared with the offline stop-log comparison.
pub fn stop_side(long: bool) -> Side {
    super::exit::stops::stop_side(long)
}

/// Read the entry anchor used by MoonShot's replay to compare an archived line.
pub fn fact_anchor(deal: &Deal, line: Option<&[(i64, f64)]>) -> (i64, f64) {
    super::MshotEntry::fact_anchor(deal, line)
}

/// Read the formula that the model sees after strategy edits.
pub fn formula_source(values: &HashMap<String, String>) -> Option<&str> {
    super::params::formula_source(values)
}

/// Verification details read by the offline comparison harness.
pub mod verify {
    use crate::ticks::{Deal, ExitParams, verify};

    /// Read the archived fill found by the verifier.
    pub fn archived_fill(
        deal: &Deal,
        exit: &ExitParams,
        points: &[(i64, f64)],
    ) -> Option<(i64, f64)> {
        verify::ArchivedExit::of(deal, exit, points).fill
    }

    /// Read the stop activation threshold used by the verifier.
    pub fn stop_jump_level(
        deal: &Deal,
        exit: &ExitParams,
        points: Option<&[(i64, f64)]>,
    ) -> Option<f64> {
        verify::stop_jump_level(deal, exit, points)
    }

    /// Read the archived stop activation stamp used by the verifier.
    pub fn archived_stop_jump(
        deal: &Deal,
        exit: &ExitParams,
        level: f64,
        points: Option<&[(i64, f64)]>,
    ) -> Option<i64> {
        verify::archived_stop_jump(deal, exit, level, points)
    }

    /// Recognize the stop reasons that verification can judge.
    pub fn is_stop_reason(sell_reason: &str) -> bool {
        verify::is_stop_reason(sell_reason)
    }

    /// Match an archived reason with the verifier's prefix rules.
    pub fn reason_starts_with(reason: &str, prefix: &str) -> bool {
        verify::reason_starts_with(reason, prefix)
    }
}

/// The stop's price estimator exposed to the offline log comparison.
pub struct FastPriceState(super::exit::stops::FastPriceState);

impl FastPriceState {
    /// Start with the same empty state as the stop.
    pub fn new(rule: super::settings::FastPrice) -> Self {
        Self(super::exit::stops::FastPriceState::new(rule))
    }

    /// Feed a print to the stop's estimator.
    pub fn see(&mut self, tick: &Tick) {
        self.0.see(tick);
    }

    /// Read the estimated price at the current print.
    pub fn value(&self) -> Option<f64> {
        self.0.value()
    }
}
