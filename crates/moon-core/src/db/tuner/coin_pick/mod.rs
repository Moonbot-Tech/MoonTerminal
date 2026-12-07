//! Train-only coin-list selection with an untouched chronological holdout.
//! The noise floor is 5% of absolute Fact profit or the manual-filtered holdout's
//! sample deviation times the square root of trades removed from Manual, whichever is larger.

use crate::db::ReadResult;
use crate::db::analytics::Query;
use crate::db::read_fail::read_fail_on;

mod batch_read;
pub use batch_read::{saved_lists_for, suggest_coins_by_strategy};
pub use moon_tape_model::coin_pick::{
    BatchProgress, CoinPick, CoinPickParams, CoinSuggestion, CoinTrade, DEFAULT_HOLDOUT_PCT,
    DEFAULT_MIN_TRADES, HOLDOUT_PCT_RANGE, KeyedTrade, MAX_PICK, MIN_HOLDOUT_TOUCHED,
    MIN_HOLDOUT_TRADES, ManualLists, NOISE_ABS_SHARE, NoiseReason, PickSettings, PickVerdict,
    T_GATE, coin_pick_from_rows, coin_picks_from_rows,
};

/// Materialize query trades in the tuner's pinned valuation snapshot, then fit in memory.
/// Run on a background executor because this scans the query period.
pub fn suggest_coins(q: &Query, p: &CoinPickParams) -> ReadResult<CoinPick> {
    let rows = super::read_tuner_rows(q, |conn, q, src| {
        let ctx = "tuner: suggest_coins";
        let sql = format!("SELECT o.coin, COALESCE(o.closedate,0), COALESCE(o.pnl,0) FROM {src}");
        let mut stmt = conn.prepare(&sql).map_err(|e| read_fail_on(conn, ctx, e))?;
        let mapped = stmt
            .query_map(rusqlite::params![q.from, q.to], |r| {
                Ok(CoinTrade {
                    // Raw report name: `coin_pick_from_rows` owns the normalization.
                    token: r.get(0)?,
                    close: r.get(1)?,
                    profit: r.get(2)?,
                })
            })
            .map_err(|e| read_fail_on(conn, ctx, e))?;
        mapped
            .map(|r| r.map_err(|e| read_fail_on(conn, ctx, e)))
            .collect::<ReadResult<Vec<_>>>()
    })?;
    Ok(coin_pick_from_rows(&rows, p))
}

#[cfg(test)]
mod tests;
