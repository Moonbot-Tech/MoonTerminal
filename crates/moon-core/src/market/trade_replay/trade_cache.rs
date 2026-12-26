//! Terminal replay cache entry point and compatibility re-exports.

use std::sync::OnceLock;

pub use moon_market_record::store::trade::{
    CleaningHold, Compact, CompactFail, FilingChanges, Inventory, KeepMap, RowWeight, StoredSpan,
    TRADES_MAX_MB, TapeFile, TradeCache, TrimProgress, TrimReport, cleanings, decode_prints,
    encode_prints, filed_since, filing_changes_since, join_stretches, let_go_since, part_of,
    station_filing_revision,
};
pub(super) use moon_market_record::store::trade::{market_revision, note_filed};

/// The one process-wide cache, started on first use. Startup errors are warned once.
/// An asynchronous file error closes the worker channel, and the process does not retry.
static CACHE: OnceLock<Option<TradeCache>> = OnceLock::new();
/// The cache shared by replay and maintenance; starts its worker on first use.
pub fn handle() -> Option<TradeCache> {
    CACHE
        .get_or_init(|| {
            let path = crate::config::paths::trades_db_path();
            TradeCache::open_sparing(path.clone(), crate::market::keep::saved_stretches)
                .inspect_err(|error| {
                    log::warn!("trade cache startup failed {}: {error}", path.display())
                })
                .ok()
        })
        .clone()
}
