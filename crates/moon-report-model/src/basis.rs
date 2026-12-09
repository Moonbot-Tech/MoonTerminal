//! Spend-basis votes and row-level traded notional.

use std::collections::HashMap;

/// Relative tolerance for the match between margin times leverage and traded notional.
///
/// The two candidates differ by leverage, but posted margin can include fees and rounding.
pub const MATCH_TOLERANCE: f64 = 0.02;

/// Per-core vote counts for one report source.
///
/// Sources vote independently before their winning core sets are combined.
#[derive(Default)]
pub struct BasisProbe {
    votes: HashMap<i64, (i64, i64)>,
}

impl BasisProbe {
    /// Count one closed, leveraged, usable row.
    ///
    /// The reader supplies the distance from a margin match in its native arithmetic.
    /// An absent distance still counts against a majority, matching an indeterminate ratio.
    pub fn observe(&mut self, core_uid: i64, distance: Option<f64>) {
        let (margin_like, total) = self.votes.entry(core_uid).or_default();
        *margin_like += i64::from(distance.is_some_and(|distance| distance < MATCH_TOLERANCE));
        *total += 1;
    }

    /// Keep cores whose margin-like rows beat a strict majority of all eligible rows.
    pub fn margin_cores(self) -> impl Iterator<Item = u64> {
        self.votes
            .into_iter()
            .filter_map(|(core, (margin_like, total))| {
                (margin_like * 2 > total).then_some(core as u64)
            })
    }
}

/// Convert the reported spend to notional, flooring absent or sub-unit leverage at one.
pub fn traded_notional(spent: f64, leverage: Option<f64>, uses_margin: bool) -> f64 {
    if uses_margin {
        spent * leverage.unwrap_or(1.0).max(1.0)
    } else {
        spent
    }
}
