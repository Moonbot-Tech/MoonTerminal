//! Pure calendar cells, aggregates and hour profiles.

/// Everything one calendar cell or comparison period aggregates.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CellTotals {
    /// Sum of the ACTIVE profit metric: quote money, or percent return per trade.
    pub profit: f64,
    /// Trades in the cell, funding rows excluded.
    pub trades: i64,
    /// Winning trades in the cell; losses equal `trades - wins`.
    pub wins: i64,
    /// Traded notional in the projection's currency, or `None` when it cannot be summed.
    pub volume: Option<f64>,
    /// Execution cost over the same trades, or `None` when it cannot be summed.
    pub fee: Option<f64>,
    /// Trades that actually contributed to `fee`; below `trades` when a source lacks prices.
    pub fee_trades: i64,
    /// Summed trade duration in seconds, for the cell's average.
    pub duration_secs: i64,
    /// Funding booked in this cell, deduplicated across cores, or `None` when money cannot be
    /// summed in this projection.
    ///
    /// Already included in [`Self::profit`]; the split exists because funding is not a trading
    /// result — it accrues for holding a position, and a month can be green on trades and red on
    /// funding alone.
    pub funding: Option<f64>,
}

impl CellTotals {
    /// Average trade duration in seconds, or `None` without trades.
    pub fn avg_duration_secs(&self) -> Option<f64> {
        (self.trades > 0).then(|| self.duration_secs as f64 / self.trades as f64)
    }

    /// Win rate over counted trades, or `None` without any.
    pub fn winrate(&self) -> Option<f64> {
        (self.trades > 0).then(|| self.wins as f64 / self.trades as f64 * 100.0)
    }

    /// Fold one cell into a running period total.
    ///
    /// `None` money means "this cell contributed no summable money" — a percent projection, or a
    /// day whose only rows were funding. It therefore adds nothing rather than poisoning the sum:
    /// a month of ordinary days plus one funding-only day still has a turnover. The total stays
    /// `None` only while EVERY folded cell was `None`, which is what a percent projection produces
    /// and what the UI reads to hide the money tiles entirely.
    ///
    /// Args:
    ///     other: Cell to add.
    pub fn merge(&mut self, other: &Self) {
        self.profit += other.profit;
        self.trades += other.trades;
        self.wins += other.wins;
        self.fee_trades += other.fee_trades;
        self.duration_secs += other.duration_secs;
        self.volume = merge_money(self.volume, other.volume);
        self.fee = merge_money(self.fee, other.fee);
        self.funding = merge_money(self.funding, other.funding);
    }

    /// Whether the fee covers every trade the cell counted.
    ///
    /// A source without execution prices contributes no fee, and a total that silently omits those
    /// trades reads as complete. Callers label the figure approximate when this is false.
    pub fn fee_is_complete(&self) -> bool {
        self.fee.is_some() && self.fee_trades == self.trades
    }
}

/// Add two optional money figures, keeping `None` only when neither side had one.
fn merge_money(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (None, None) => None,
        (a, b) => Some(a.unwrap_or(0.0) + b.unwrap_or(0.0)),
    }
}

/// A calendar heatmap cell containing one selected-zone civil day or hour aggregate.
#[derive(Clone, Debug, Default)]
pub struct DayCell {
    /// Cell start in UTC Unix seconds.
    pub start: i64,
    /// Trade aggregates for this cell.
    pub totals: CellTotals,
}

impl DayCell {
    /// Whether the cell has anything to show: a trade, or money booked without one.
    ///
    /// A day whose only row is funding counts zero trades yet moved real money, so emptiness
    /// cannot be decided on the trade count alone.
    pub fn has_activity(&self) -> bool {
        self.totals.trades > 0 || self.totals.profit != 0.0
    }
}

/// Current Calendar cells and the optional previous-period aggregate from one SQLite snapshot.
#[derive(Clone, Debug, Default)]
pub struct CalendarPeriod {
    /// Daily or hourly cells for the visible Calendar scope.
    pub current: Vec<DayCell>,
    /// Previous-period totals used by the Month KPI deltas.
    pub previous: Option<CellTotals>,
}

/// Selected-zone hour-of-day profile (0..23): PnL, trades, and wins across the period.
/// This supplies a cell in the Tuning by-time lower heatmap.
#[derive(Clone, Copy, Debug, Default)]
pub struct HourStat {
    pub profit: f64,
    pub trades: i64,
    pub wins: i64,
}
