//! How long runs take.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use moon_tape_model::ticks::KIND_MOONHOOK;
use moon_tape_model::ticks::batch_search::GROUP;
use moon_tape_model::ticks::entry::KIND_MOONSHOT;
use moon_tape_model::ticks::exit::sell_order::KIND_SPREAD;

/// What one deal costs one thread on the reference machine, in microseconds: a run whatever it
/// carries, and each variant of the batch beside it. Measured with twelve runs at a time on
/// 24 threads (2026-12-23); one run alone is about twice as fast.
///
/// The library prices variants of the shot, the spread, the hook and the EMA kinds over one pass of
/// the market; any other kind gains nothing from a batch.
fn cost_us(kind: &str) -> (u64, u64) {
    match kind {
        KIND_MOONSHOT => (3_000, 21_000),
        KIND_SPREAD | KIND_MOONHOOK | "EMA" => (33_000, 8_000),
        _ => (5_000, 25_000),
    }
}

/// The work of running `variants` over deals of these kinds, one thread's time.
pub(super) fn expected<'a>(kinds: impl Iterator<Item = &'a str>, variants: usize) -> Duration {
    let runs = variants.div_ceil(GROUP) as u64;
    let us = kinds
        .map(|kind| {
            let (run, variant) = cost_us(kind);
            run * runs + variant * variants as u64
        })
        .sum();
    Duration::from_micros(us)
}

/// This machine against the reference one: what its runs were expected to take and took.
#[derive(Default)]
pub(super) struct Pace {
    expected_us: AtomicU64,
    took_us: AtomicU64,
}

impl Pace {
    /// Note a finished piece of work.
    pub(super) fn learn(&self, expected: Duration, took: Duration) {
        for (sum, part) in [(&self.expected_us, expected), (&self.took_us, took)] {
            sum.fetch_add(part.as_micros() as u64, Ordering::Relaxed);
        }
    }

    /// The time a piece of work will take here.
    pub(super) fn scale(&self, expected: Duration) -> Duration {
        let known = self.expected_us.load(Ordering::Relaxed);
        if known == 0 {
            return expected;
        }
        expected.mul_f64(self.took_us.load(Ordering::Relaxed) as f64 / known as f64)
    }
}
