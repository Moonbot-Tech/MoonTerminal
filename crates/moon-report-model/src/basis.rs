//! Spend-basis votes and row-level traded notional.

use std::collections::HashMap;

/// Relative tolerance for the match between margin times leverage and traded notional.
///
/// The two candidates differ by leverage, but posted margin can include fees and rounding.
pub const MATCH_TOLERANCE: f64 = 0.02;

/// Numeric storage and arithmetic coercion for a basis probe input.
#[derive(Clone, Copy, Default)]
pub enum BasisValue {
    /// SQL NULL, which cannot satisfy the eligibility comparisons.
    #[default]
    Null,
    /// An integer cell, which participates in integer arithmetic.
    Integer(i64),
    /// A real cell, which promotes arithmetic to real.
    Real(f64),
    /// A text or blob cell, which compares greater than numbers in the replica columns.
    NonNumeric(BasisNumber),
}

/// A cell's arithmetic value, including SQLite's coercion of text and blobs.
#[derive(Clone, Copy)]
pub enum BasisNumber {
    /// The arithmetic value is an integer.
    Integer(i64),
    /// The arithmetic value is a real.
    Real(f64),
}

impl BasisValue {
    /// Compare a stored input with the small integer bounds in the probe.
    fn greater_than(self, bound: i64) -> bool {
        match self {
            Self::Null => false,
            Self::Integer(value) => value > bound,
            Self::Real(value) => value > bound as f64,
            Self::NonNumeric(_) => true,
        }
    }

    /// Convert a non-NULL input to its arithmetic value.
    fn number(self) -> Option<BasisNumber> {
        match self {
            Self::Null => None,
            Self::Integer(value) => Some(BasisNumber::Integer(value)),
            Self::Real(value) => Some(BasisNumber::Real(value)),
            Self::NonNumeric(number) => Some(number),
        }
    }
}

impl BasisNumber {
    /// Promote an arithmetic operand to a SQL real.
    fn real(self) -> f64 {
        match self {
            Self::Integer(value) => value as f64,
            Self::Real(value) => value,
        }
    }

    /// Multiply with SQLite's integer overflow promotion.
    fn product(self, other: Self) -> Self {
        let integer = match (self, other) {
            (Self::Integer(left), Self::Integer(right)) => left.checked_mul(right),
            _ => None,
        };
        integer.map_or_else(|| Self::Real(self.real() * other.real()), Self::Integer)
    }

    /// Match the distance from one using SQLite's integer and real division rules.
    fn matches_ratio(self, divisor: Self) -> bool {
        let integer = match (self, divisor) {
            (Self::Integer(numerator), Self::Integer(denominator)) => {
                numerator.checked_div(denominator)
            }
            _ => None,
        };
        if let Some(ratio) = integer {
            // An integer ratio can satisfy the tolerance only when it is exactly one.
            return ratio == 1;
        }
        let denominator = divisor.real();
        denominator != 0.0 && (self.real() / denominator - 1.0).abs() < MATCH_TOLERANCE
    }
}

/// One report row's inputs for the basis vote, after source column affinity.
#[derive(Default)]
pub struct BasisRow {
    /// Stored close timestamp.
    pub closed: BasisValue,
    /// Whether the deletion flag is present and different from numeric zero.
    pub deleted: bool,
    /// Whether the row's sell reason is exactly the funding label.
    pub funding: bool,
    /// Stored trade leverage.
    pub lev: BasisValue,
    /// Stored spend.
    pub spentbtc: BasisValue,
    /// Bought quantity.
    pub boughtq: BasisValue,
    /// Entry price per unit.
    pub buyprice: BasisValue,
}

/// Classify a row as ineligible, an eligible miss, or an eligible margin vote.
pub fn basis_vote(row: &BasisRow) -> Option<bool> {
    if row.deleted
        || row.funding
        || !row.closed.greater_than(0)
        || !row.lev.greater_than(1)
        || !row.spentbtc.greater_than(0)
        || !row.boughtq.greater_than(0)
        || !row.buyprice.greater_than(0)
    {
        return None;
    }

    // Eligibility already excludes NULL operands. A NULL ratio still counts as a miss.
    let matched = row
        .spentbtc
        .number()
        .zip(row.lev.number())
        .zip(row.boughtq.number().zip(row.buyprice.number()))
        .is_some_and(|((spent, leverage), (quantity, price))| {
            spent
                .product(leverage)
                .matches_ratio(quantity.product(price))
        });
    Some(matched)
}

/// Per-core vote counts for one report source.
///
/// Sources vote independently before their winning core sets are combined.
#[derive(Default)]
pub struct BasisProbe {
    votes: HashMap<i64, (i64, i64)>,
}

impl BasisProbe {
    /// Add one core's aggregate vote from this report source.
    ///
    /// The reader counts every eligible row, including rows with an indeterminate ratio.
    pub fn observe_counts(&mut self, core_uid: i64, margin_like: i64, total: i64) {
        let counts = self.votes.entry(core_uid).or_default();
        counts.0 += margin_like;
        counts.1 += total;
    }

    /// Fold a single raw row into its source-local core vote.
    pub fn observe_row(&mut self, core_uid: i64, row: &BasisRow) {
        if let Some(margin_like) = basis_vote(row) {
            self.observe_counts(core_uid, i64::from(margin_like), 1);
        }
    }

    /// Read the margin-like and total eligible counts for this core.
    pub fn counts(&self, core_uid: i64) -> Option<(i64, i64)> {
        self.votes.get(&core_uid).copied()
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
