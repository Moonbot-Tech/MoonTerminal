//! Synthetic trade and tape shared by model tests and core's replay harness.

use super::{Deal, Deltas};
use crate::tape::{Side, Tick};

/// One print with a unit quantity.
pub fn tick(t_ms: i64, price: f64, side: Side) -> Tick {
    Tick {
        time_ms: t_ms as f64,
        price: price as f32,
        qty: 1.0,
        side,
    }
}

/// A tape of buy-side prints at `(t_ms, price)`.
pub fn tape(points: &[(i64, f64)]) -> Vec<Tick> {
    points.iter().map(|&(t, p)| tick(t, p, Side::Buy)).collect()
}

/// A closed MoonShot deal at fixed stamps and prices.
pub fn deal() -> Deal {
    Deal {
        report_uid: 1,
        record_id: 0,
        core_uid: 7,
        core_name: String::new(),
        strategy_id: 42,
        kind: "MoonShot".into(),
        coin: "ACE".into(),
        buy_ms: 10_000,
        close_ms: 20_000,
        buy_price: 99.0,
        sell_price: 100.0,
        spent: 1_000.0,
        is_short: false,
        sell_reason: "Sell Price".into(),
        fact_pnl: 10.0,
        sizing: None,
        pnl_pct: false,
        profit: None,
        deltas: Deltas::default(),
        tick: None,
        pre_spike_ask: None,
        archived_take: None,
        fact_modifier: None,
        hook_depth_pct: None,
        drops_detect: None,
        hook_stated_take_pct: None,
        strike_detect: None,
        step_lag_ms: 0.0,
        ticker_phase: None,
        round_trip_ms: None,
        leverage: None,
        stop_anchor: None,
        delta_track: None,
        quotes: None,
        bars: None,
        own_entry: None,
        buy_set_ms: None,
        corridor: None,
        entry_placed: None,
        gap: None,
    }
}
