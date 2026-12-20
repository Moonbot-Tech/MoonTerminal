//! Price alignment and passive order prices for one exchange on the chart grid.

#![cfg_attr(not(test), allow(dead_code))] // Consumed by the panel adapter in the next batch.

use std::ops::RangeInclusive;

use moon_chart::ladder::tick_decimals;

/// A single exchange level with quantity in base units.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BookLevel {
    pub(crate) price: f64,
    pub(crate) qty: f64,
    pub(crate) ask: bool,
}

/// Both sides of one chart tick, including empty spread and skipped exchange rows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GridRow {
    pub(crate) price_ticks: i64,
    pub(crate) bid_usdt: f64,
    pub(crate) ask_usdt: f64,
    pub(crate) clickable: bool,
}

/// Tick sizes in a common decimal unit. Widen products before dividing back to i64 ticks.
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

    /// Keep a coarse exchange's intervening rows blank even if a level rounds onto one.
    fn clickable(&self, row: i64) -> bool {
        self.col <= self.grid
            || (i128::from(row) * i128::from(self.grid)) % i128::from(self.col) == 0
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

/// Build the inclusive descending window and sum each level at its own snapped price.
pub(crate) fn align(
    levels: &[BookLevel],
    col_tick: f64,
    grid_tick: f64,
    rows: RangeInclusive<i64>,
) -> Vec<GridRow> {
    let ticks = Ticks::new(col_tick, grid_tick);
    let mut result: Vec<_> = rows
        .clone()
        .rev()
        .map(|price_ticks| GridRow {
            price_ticks,
            bid_usdt: 0.0,
            ask_usdt: 0.0,
            clickable: ticks.as_ref().is_some_and(|t| t.clickable(price_ticks)),
        })
        .collect();
    let Some(ticks) = ticks else {
        return result;
    };
    for level in levels {
        let index = (level.price * ticks.col_scale / ticks.exchange_units as f64).round();
        if !(1.0..i64::MAX as f64).contains(&index) || !level.qty.is_finite() {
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
        if cell.clickable {
            let volume = level.qty * ticks.price(index);
            if level.ask {
                cell.ask_usdt += volume;
            } else {
                cell.bid_usdt += volume;
            }
        }
    }
    result
}

/// Round a buy down or a sell up, rejecting prices that would appear on another row.
pub(crate) fn passive_price(
    row_ticks: i64,
    grid_tick: f64,
    col_tick: f64,
    short: bool,
) -> Option<f64> {
    let ticks = Ticks::new(col_tick, grid_tick)?;
    if row_ticks <= 0 || !ticks.clickable(row_ticks) {
        return None;
    }
    let price = i128::from(row_ticks) * i128::from(ticks.grid);
    let col = i128::from(ticks.col);
    let index = ((price + if short { col - 1 } else { 0 }) / col)
        .try_into()
        .ok()?;
    (ticks.row(index, short)? == row_ticks).then(|| ticks.price(index))
}

/// Keep the ladder still while the midpoint remains in the middle third of the window.
pub(crate) fn anchor(mid_ticks: i64, rows_visible: i64, prev_center: Option<i64>) -> i64 {
    prev_center
        .filter(|center| center.abs_diff(mid_ticks) <= rows_visible.max(0) as u64 / 6)
        .unwrap_or(mid_ticks)
}

#[cfg(test)]
mod tests;
