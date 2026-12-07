//! Read the recorded ticker around a deal into the tape model.

use std::sync::Arc;

use super::Deal;
use crate::market::price_recorder;

pub use moon_tape_model::ticks::quotes::*;

/// How far past the close the list is read: the stops' ticker samples up to the tape's tail.
const AFTER_CLOSE_MS: i64 = 60_000;

/// The recorded ticker of a trade, off the terminal's price file: from the run-up before its entry
/// order through a minute past its close.
///
/// Args:
///     exchange_key: The recorder's key of the trade's exchange (`"{code}:{dex:08x}"`).
///     market: The market as the core spells it.
///     deal: The trade.
///
/// Returns:
///     The track, `None` where nothing was recorded or the file could not be read.
pub fn read_for(exchange_key: &str, market: &str, deal: &Deal) -> Option<Arc<QuoteTrack>> {
    let (from, _) = super::deltas::eval_span(deal);
    let to = deal.close_ms.saturating_add(AFTER_CLOSE_MS);
    let spans = price_recorder::read(
        exchange_key,
        market,
        from.saturating_add(LIST_DELAY_MS),
        to.saturating_add(LIST_DELAY_MS),
    )
    .map_err(|e| log::debug!("[x] tuner quotes: {market} on {exchange_key}: {e}"))
    .ok()?;
    QuoteTrack::new(&spans, deal).map(Arc::new)
}
