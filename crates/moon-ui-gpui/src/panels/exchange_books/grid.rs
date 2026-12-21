//! Price alignment and passive order prices for one exchange on the chart grid.

use std::ops::RangeInclusive;

use moon_chart::ladder::tick_decimals;

/// A single exchange level with quantity in base units.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BookLevel {
    pub(crate) price: f64,
    pub(crate) qty: f64,
    pub(crate) ask: bool,
}

/// Both sides of a chart tick. The volume fields hold quote units when conversion is unavailable.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GridRow {
    pub(crate) price_ticks: i64,
    pub(crate) bid_value: f64,
    pub(crate) ask_value: f64,
    pub(crate) in_usd: bool,
    pub(crate) buy: bool,
    pub(crate) sell: bool,
}

/// Exchange ticks are decimal, so each precision can be expressed in one common integer unit.
/// Widen products before dividing back to i64 ticks.
struct Ticks {
    col: i64,
    grid: i64,
    exchange_units: i64,
    col_scale: f64,
}

impl Ticks {
    /// Normalize each tick at its own precision so a noisy coarse tick stays a multiple.
    fn new(col_tick: f64, grid_tick: f64) -> Option<Self> {
        let col_scale = 10f64.powi(tick_decimals(col_tick) as i32);
        let grid_scale = 10f64.powi(tick_decimals(grid_tick) as i32);
        let scale = col_scale.max(grid_scale);
        let exchange_units = (col_tick * col_scale).round();
        let grid = (grid_tick * grid_scale).round() * (scale / grid_scale);
        let ratio = col_tick / grid_tick;
        let col = if ratio >= 1.0 && (ratio - ratio.round()).abs() <= ratio * 1e-6 {
            ratio.round() * grid
        } else {
            exchange_units * (scale / col_scale)
        };
        if !(1.0..i64::MAX as f64).contains(&col) || !(1.0..i64::MAX as f64).contains(&grid) {
            return None;
        }
        Some(Self {
            col: col as i64,
            grid: grid as i64,
            exchange_units: exchange_units as i64,
            col_scale,
        })
    }

    /// Keep ratio tolerance out of both the submitted order price and the notional.
    fn price(&self, index: i64) -> f64 {
        (i128::from(index) * i128::from(self.exchange_units)) as f64 / self.col_scale
    }

    /// Every finer book can quote a passive edge. Coarse gaps must stay blank.
    fn accepts_volume(&self, row: i64) -> bool {
        self.col <= self.grid
            || (i128::from(row) * i128::from(self.grid)) % i128::from(self.col) == 0
    }

    /// A price between finer ticks rounds outwards, even when depth at that price would be
    /// displayed in the adjacent bucket. Coarse books still require an exact common price.
    fn passive_price(&self, row: i64, short: bool) -> Option<f64> {
        if row <= 0 || !self.accepts_volume(row) {
            return None;
        }
        let price = i128::from(row) * i128::from(self.grid);
        let col = i128::from(self.col);
        let index = ((price + if short { col - 1 } else { 0 }) / col)
            .try_into()
            .ok()?;
        Some(self.price(index))
    }

    /// Map an exchange tick outward by side, or to the nearest coarse row.
    fn row(&self, index: i64, ask: bool) -> Option<i64> {
        let price = i128::from(index) * i128::from(self.col);
        let grid = i128::from(self.grid);
        let offset = if self.col > self.grid {
            grid / 2
        } else if ask {
            grid - 1
        } else {
            0
        };
        (price + offset).div_euclid(grid).try_into().ok()
    }
}

/// Sum snapped level notionals in descending rows, preserving quote units without a USD rate.
pub(crate) fn align(
    levels: &[BookLevel],
    col_tick: f64,
    grid_tick: f64,
    rows: RangeInclusive<i64>,
    usd_rate: Option<f64>,
) -> Vec<GridRow> {
    let ticks = Ticks::new(col_tick, grid_tick);
    let usd_rate = usd_rate.filter(|rate| rate.is_finite() && *rate > 0.0);
    let rate = usd_rate.unwrap_or(1.0);
    let can_place = |row, short| {
        ticks
            .as_ref()
            .and_then(|t| t.passive_price(row, short))
            .is_some()
    };
    let mut result: Vec<_> = rows
        .clone()
        .rev()
        .map(|price_ticks| GridRow {
            price_ticks,
            bid_value: 0.0,
            ask_value: 0.0,
            in_usd: usd_rate.is_some(),
            buy: can_place(price_ticks, false),
            sell: can_place(price_ticks, true),
        })
        .collect();
    let Some(ticks) = ticks else {
        return result;
    };
    for level in levels {
        let index = (level.price * ticks.col_scale / ticks.exchange_units as f64).round();
        if !(1.0..i64::MAX as f64).contains(&index) || !level.qty.is_finite() || level.qty <= 0.0 {
            continue;
        }
        let index = index as i64;
        let Some(row) = ticks.row(index, level.ask) else {
            continue;
        };
        if !rows.contains(&row) {
            continue;
        }
        let cell = &mut result[(*rows.end() - row) as usize];
        if ticks.accepts_volume(row) {
            let volume = level.qty * ticks.price(index) * rate;
            if level.ask {
                cell.ask_value += volume;
            } else {
                cell.bid_value += volume;
            }
        }
    }
    result
}

/// Round a buy down or a sell up on a finer book and reject coarse gaps.
pub(crate) fn passive_price(
    row_ticks: i64,
    grid_tick: f64,
    col_tick: f64,
    short: bool,
) -> Option<f64> {
    Ticks::new(col_tick, grid_tick)?.passive_price(row_ticks, short)
}

/// Keep the ladder still while the midpoint remains in the middle third of the window.
pub(crate) fn anchor(mid_ticks: i64, rows_visible: i64, prev_center: Option<i64>) -> i64 {
    prev_center
        .filter(|center| center.abs_diff(mid_ticks) <= rows_visible.max(0) as u64 / 6)
        .unwrap_or(mid_ticks)
}

#[cfg(test)]
mod tests;
