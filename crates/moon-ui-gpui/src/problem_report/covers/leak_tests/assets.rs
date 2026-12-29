//! Holdings, positions, reported balances and a transferable spot wallet.

use moon_core::feed::{FeedMsg, TransferAssetRow};

/// Keep quantity and notional independent from the common market price.
pub(super) fn seed(core: &mut moon_core::session::store::CoreData, suffix: char, position: bool) {
    let mut assets = core.assets.clone();
    let qty = if suffix == 'B' { 42.25 } else { 41.25 };
    let row = &mut assets.rows[0];
    row.qty = qty;
    row.qty_full = qty;
    row.value_usdt = qty * 10.;
    if position {
        row.pos_size = qty;
        row.pnl_usdt = qty + 10.;
        row.pnl_live = true;
    }
    assets.global.usd_rate_known = true;
    assets.global.free_usdt = qty * 20.;
    assets.global.total_usdt = qty * 30.;
    core.apply(FeedMsg::Assets(assets));
}

/// The available and total amounts differ, forcing both to appear.
pub(super) fn wallet(suffix: char) -> TransferAssetRow {
    let amount = if suffix == 'A' { 61.25 } else { 62.25 };
    TransferAssetRow {
        currency: "XALPHA".into(),
        amount,
        total: amount + 10.,
        value_usdt: amount + 20.,
    }
}
