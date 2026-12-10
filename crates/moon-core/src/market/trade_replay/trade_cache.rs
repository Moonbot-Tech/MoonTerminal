//! Terminal replay cache entry point and compatibility re-exports.

use std::sync::OnceLock;

pub use moon_market_record::store::trade::{
    Compact, CompactFail, Inventory, KeepMap, StoredSpan, TRADES_MAX_MB, TapeFile, TradeCache,
    TrimOutcome, TrimProgress, TrimReport, decode_prints, encode_prints, filed_since,
};
pub(super) use moon_market_record::store::trade::{market_revision, note_filed};

/// The one process-wide cache, started on first use. `None` only
/// when its thread could not be spawned; a file that fails to open leaves the handle in place
/// with a dead channel behind it (see [`TradeCache::open`]), and the process does not retry —
/// it would only repeat the warning on every tick stage.
static CACHE: OnceLock<Option<TradeCache>> = OnceLock::new();
/// The cache shared by replay and maintenance; starts its worker on first use.
pub fn handle() -> Option<TradeCache> {
    CACHE
        .get_or_init(|| TradeCache::open(crate::config::paths::trades_db_path()).ok())
        .clone()
}
