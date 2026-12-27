//! Computes dirty markets from a batch of domain events: which markets the chart must reread
//! (history/orderbook/meta). Global events without a market identity narrow to provider-wanted
//! markets, while targeted events mark their own market even when it is outside `wanted`.

use std::collections::HashMap;

use moonproto::Event;
use moonproto::state::{
    CandlesSnapshotEvent, CoinCardCandlesEvent, MarketHistoryEvent, MarketsEvent, OrderBookEvent,
    TradesEvent,
};

use crate::feed::{MarketDirty, MarketDirtyFlags};

fn push_dirty(
    dirty: &mut HashMap<String, MarketDirtyFlags>,
    market: &str,
    flags: MarketDirtyFlags,
) {
    if let Some(existing) = dirty.get_mut(market) {
        // `BitOr` exists; `BitOrAssign` does not, so `|=` does not compile.
        *existing = existing.union(flags);
    } else {
        dirty.insert(market.to_owned(), flags);
    }
}

fn push_wanted_dirty(
    dirty: &mut HashMap<String, MarketDirtyFlags>,
    wanted: &[String],
    flags: MarketDirtyFlags,
) {
    for market in wanted {
        push_dirty(dirty, market, flags);
    }
}

/// Publish a read-model change even without chart subscriptions; names remain chart-local hints.
/// `None` means no relevant input, while `Some(empty)` still wakes snapshot readers such as Screener.
pub(crate) fn market_dirty_from_events(
    events: &[Event],
    wanted: &[String],
    force_sample: bool,
) -> Option<Vec<MarketDirty>> {
    let mut dirty = HashMap::<String, MarketDirtyFlags>::new();
    // Wanted-market flags are OR'd across the batch and applied once at the end.
    let mut wanted_flags = if force_sample {
        MarketDirtyFlags::ALL
    } else {
        MarketDirtyFlags::NONE
    };

    for event in events {
        match event {
            Event::OrderBook(OrderBookEvent::Apply {
                market_name: Some(market),
                ..
            }) => {
                push_dirty(&mut dirty, market, MarketDirtyFlags::ORDERBOOK);
            }
            // TradesEvent carries no market name. Wake only wanted charts for this batch.
            Event::Trade(TradesEvent::Applied { .. })
            | Event::Markets(
                MarketsEvent::PricesUpdated { .. } | MarketsEvent::StatsUpdated { .. },
            )
            | Event::CandlesSnapshot(CandlesSnapshotEvent::Ready { .. }) => {
                wanted_flags = wanted_flags.union(MarketDirtyFlags::HISTORY);
            }
            // The core's chart archive was merged into this market's retained rings. `Ready` is an
            // apply barrier in MoonProto, so the older rows are already readable here. They sit
            // BEHIND every chart cursor, hence the archive flag on top of the history wake: only a
            // full reset re-reads the window and picks them up.
            Event::MarketHistory(MarketHistoryEvent::Ready { ticket, .. }) => {
                push_dirty(
                    &mut dirty,
                    &ticket.market,
                    MarketDirtyFlags::HISTORY | MarketDirtyFlags::HISTORY_ARCHIVE,
                );
            }
            // Deep CoinCard history arrived (authoritative OHLC for chart candles), so wake this
            // market's chart to rebuild the series.
            Event::CoinCardCandles(CoinCardCandlesEvent::Updated { market, .. }) => {
                push_dirty(&mut dirty, market, MarketDirtyFlags::HISTORY);
            }
            // A live-timeframe bar from a `subscribe_candles` subscription was applied to the
            // retained tf_candles. Wake the chart: a new bucket changes the deep-series signature
            // and requires a series rebuild, while quiet coins without trade events would
            // otherwise never wake at all.
            Event::LiveCandle(ev) if ev.applied_to_history => {
                push_dirty(&mut dirty, &ev.market_name, MarketDirtyFlags::HISTORY);
            }
            Event::Markets(
                MarketsEvent::MarketsListReplaced { .. }
                | MarketsEvent::NewMarketsAdded { .. }
                | MarketsEvent::IndexesUpdated { .. },
            ) => {
                wanted_flags = wanted_flags.union(MarketDirtyFlags::MARKET_META);
            }
            _ => {}
        }
    }

    if wanted_flags != MarketDirtyFlags::NONE {
        push_wanted_dirty(&mut dirty, wanted, wanted_flags);
    } else if dirty.is_empty() {
        return None;
    }
    Some(
        dirty
            .into_iter()
            .map(|(market, flags)| MarketDirty::new(market, flags))
            .collect(),
    )
}

#[cfg(test)]
mod tests;
