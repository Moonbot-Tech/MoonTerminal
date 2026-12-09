//! Complete-only valuation coverage aggregated across report sources.

use crate::quote::{UsdtTotal, ValuationCoverage};

/// Mutable aggregation of coverage rows across typed and legacy report sources.
#[derive(Default)]
pub struct CoverageAggregate {
    eligible: i64,
    valued: i64,
    unavailable: i64,
    profit_usdt: f64,
    spent_usdt: f64,
    spent_rows: i64,
}

impl CoverageAggregate {
    /// Add one physical source's coverage aggregate.
    ///
    /// Args:
    ///     eligible: Known-quote rows.
    ///     valued: Identity or prepared rows.
    ///     unavailable: Terminal unavailable rows; always zero for historical routing.
    ///     profit_usdt: Sum over valued rows only.
    ///     spent_usdt: Sum over valued rows carrying numeric spend.
    ///     spent_rows: Valued rows carrying numeric spend.
    pub fn add(
        &mut self,
        eligible: i64,
        valued: i64,
        unavailable: i64,
        profit_usdt: f64,
        spent_usdt: f64,
        spent_rows: i64,
    ) {
        self.eligible += eligible;
        self.valued += valued;
        self.unavailable += unavailable;
        self.profit_usdt += profit_usdt;
        self.spent_usdt += spent_usdt;
        self.spent_rows += spent_rows;
    }

    /// Finish complete-only public coverage without exposing a partial monetary sum.
    ///
    /// Returns:
    ///     Coverage whose USDT total exists only when every eligible row is valued.
    pub fn finish(self) -> ValuationCoverage {
        let complete = self.eligible == self.valued && self.unavailable == 0;
        ValuationCoverage {
            eligible_orders: self.eligible,
            valued_orders: self.valued,
            unavailable_orders: self.unavailable,
            usdt: complete.then_some(UsdtTotal {
                profit: self.profit_usdt,
                spent: (self.spent_rows == self.valued).then_some(self.spent_usdt),
            }),
        }
    }
}
