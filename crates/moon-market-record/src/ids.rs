//! Stable identifiers and shared value types for recording and reading market history.

use std::collections::HashMap;
use std::time::Duration;

use crate::venue::Venue;
use moon_tape_model::coverage::Coverage;

/// Identifier of the core that owns a trade or supplies a market.
pub type CoreId = u64;

/// A venue and the persisted exchange key used to look up its archive.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ArchiveKey {
    pub venue: Option<Venue>,
    pub exchange_key: String,
}

/// One trade: the core that holds it and its report row. Thirty cores trading one coin open
/// thirty trades of one key within the same seconds, so stamps cannot tell them apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TradeId {
    pub core: u64,
    pub rec_id: i64,
}

/// What to keep, per `(exchange_key, market)` as the file spells them; a key absent from the
/// map keeps nothing of that market.
pub type KeepMap = HashMap<(String, String), Coverage>;

/// Whether any stretch of `held` reaches into the inclusive span.
pub(crate) fn reaches(held: &Coverage, (from_ms, to_ms): (i64, i64)) -> bool {
    let spans = held.spans();
    let first = spans.partition_point(|&(_, to)| to < from_ms);
    spans.get(first).is_some_and(|&(from, _)| from <= to_ms)
}

/// Longest a tape reader waits for a market's first archive answer.
///
/// The core answers in 0.3–2.3 s (27.09, 25 answers across six venues); the spacing above queues a
/// burst of markets behind each other at five a second. Past this the ring is copied as it stands
/// and the venue asked for the rest, as before the wait existed.
#[doc(hidden)]
pub const ARCHIVE_WAIT: Duration = Duration::from_secs(5);

/// How far back a core's chart archive serves trade prints.
pub const CORE_ARCHIVE_RETENTION_MS: i64 = 48 * 3_600_000;

/// The price a line point carries to say "no data here": the segments on either side of it are
/// not drawn, so a stretch nothing was recorded for stays empty instead of being bridged by a
/// straight line. Negative because a drawn price is always positive — every reader filters to
/// `price > 0` — and not NaN because shader compilers may fold a NaN test away under fast math.
pub const PRICE_LINE_GAP: f32 = -1.0;

/// Retained LastPrice or MarkPrice line point with time already converted to Unix milliseconds.
#[derive(Debug, Clone, Copy)]
pub struct PricePoint {
    pub time_ms: f64,
    pub price: f32,
}

impl PricePoint {
    /// A break in the line at `time_ms`: nothing is drawn to it or from it
    /// ([`PRICE_LINE_GAP`]).
    pub fn gap(time_ms: f64) -> Self {
        Self {
            time_ms,
            price: PRICE_LINE_GAP,
        }
    }

    /// Whether this point is a [`PricePoint::gap`] rather than a price.
    pub fn is_gap(&self) -> bool {
        self.price == PRICE_LINE_GAP
    }
}

#[cfg(test)]
mod tests;
