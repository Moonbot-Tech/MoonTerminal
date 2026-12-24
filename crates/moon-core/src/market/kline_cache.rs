//! Terminal-facing kline cache exports. Host paths are supplied by the callers.

#[cfg(test)]
pub(crate) use moon_market_record::kline::cache::Op;
pub(crate) use moon_market_record::kline::cache::retention_days;
pub use moon_market_record::kline::cache::{
    KIND_5M_MS, KeptDay, KlineCache, MergeItem, MinuteInventory, PendingPrefixRead, PrefixPoll,
    PrefixReadRequest, PrefixRows, RING_5M_KIND, TapesHeld,
};
