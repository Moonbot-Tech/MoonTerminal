//! MoonTerminal feed, settings and path adapters for the shared price recorder.

use std::sync::{Arc, LazyLock, OnceLock};

use moon_market_record::ids::{KeepMap, TradeId};
use moon_market_record::price::{self, Row, Runtime, RuntimeConfig, Window, Writer, source::Claim};
use moonproto::state::MarketsState;

use crate::config::paths::{market_prices_db_path, market_prices_db_path_no_create};
use crate::session::CoreId;

pub mod remote;

pub use price::{PriceSample, PriceSpan, StoredPriceLines, StoredPriceSpan};

#[cfg(feature = "test-support")]
pub(super) use price::{read_at as read_golden_fixture, write_golden_fixture};

/// Resolve the database on the recorder thread and sample live settings on every use.
const RUNTIME_CONFIG: RuntimeConfig = RuntimeConfig {
    database_path: market_prices_db_path,
    window: || {
        let window = crate::market::trade_replay::window_settings();
        Window {
            margin_ms: window.margin_ms(),
            long_ms: window.long_position_ms(),
            tail_ms: window.record_tail_ms(),
        }
    },
    retention_edge_ms: |now_ms| {
        if crate::feed::station::enabled() {
            crate::market::tape_recorder::catchup::retention_edge_ms(now_ms)
        } else {
            None
        }
    },
    // A station makes no runs, and its prices follow its own tape's rules.
    tapes: || {
        if crate::feed::station::enabled() {
            Ok(KeepMap::new())
        } else {
            (crate::market::keep::TAPES_HELD.stretches)()
        }
    },
};

/// Read the live window input that the price worker samples on its next flush.
#[cfg(test)]
pub(super) fn live_price_window() -> Window {
    (RUNTIME_CONFIG.window)()
}

static WRITER: LazyLock<Writer> = LazyLock::new(Writer::default);

/// Stop the configured host writer and return any failure of its final flush.
pub fn shutdown(timeout: std::time::Duration) -> Result<(), price::ShutdownError> {
    WRITER.shutdown(timeout)
}

/// Read the first list stamp recorded by the host for the market's currency group.
pub fn recording_since_ms(exchange_key: &str) -> Option<i64> {
    WRITER.recording_since_ms(exchange_key)
}

/// Lazily bind the host to its single recorder without resolving the path on every feed update.
fn runtime() -> Option<Runtime<'static>> {
    static RUNTIME: OnceLock<Option<Runtime<'static>>> = OnceLock::new();
    *RUNTIME.get_or_init(|| WRITER.start(RUNTIME_CONFIG).ok())
}

/// Read the held price stretches after resolving the original terminal database directory.
pub fn read(
    exchange_key: &str,
    market: &str,
    from_ms: i64,
    to_ms: i64,
) -> rusqlite::Result<Vec<PriceSpan>> {
    price::read_at(
        &market_prices_db_path(),
        exchange_key,
        market,
        from_ms,
        to_ms,
    )
}

/// Read under a decode budget without creating the database directory or running migrations.
pub fn read_bounded(
    exchange_key: &str,
    market: &str,
    from_ms: i64,
    to_ms: i64,
) -> anyhow::Result<Vec<PriceSpan>> {
    price::read_bounded_at(
        &market_prices_db_path_no_create(),
        exchange_key,
        market,
        from_ms,
        to_ms,
    )
}

/// Read the saved chart lines, preserving the original database path initialization.
pub fn load_lines(
    exchange_key: &str,
    market: &str,
    from_ms: i64,
    to_ms: i64,
) -> rusqlite::Result<StoredPriceLines> {
    price::load_lines_at(
        &market_prices_db_path(),
        exchange_key,
        market,
        from_ms,
        to_ms,
    )
}

/// Whether this process records: everywhere but a `Reports` station.
pub fn enabled() -> bool {
    crate::feed::station::profile() != Some(crate::feed::station::Profile::Reports)
}

/// Register an exchange (the replay address's spelling) and normalized account currency.
pub fn core_exchange(core: CoreId, exchange_key: &str, currency: Option<Box<str>>) {
    if enabled() {
        price::source::set_exchange(core, exchange_key, currency);
    }
}

/// A core was removed, or its feed restarts with a new configuration.
pub fn core_down(core: CoreId) {
    price::source::forget(core);
}

/// A core's feed read its Compact mode: a Compact core yields its currency group's list to a core
/// that is not Compact.
pub fn core_compact(core: CoreId, compact: Option<bool>) {
    if enabled() {
        price::source::set_compact(core, compact);
    }
}

/// A list was applied on `core`'s client: when this core is its currency group's source, read the rows
/// and queue them. Called on the core's feed thread before any event filter; costs one lock when
/// another core is the source.
///
/// Args:
///     core: The core whose list arrived.
///     included_funding: Whether the list carried funding.
///     after_gap: Whether earlier lists were overwritten before the feed read this snapshot.
///     client: That core's client, its markets already updated.
pub fn on_prices_updated(
    core: CoreId,
    included_funding: bool,
    after_gap: bool,
    client: &moonproto::MoonClient,
) {
    if !enabled() {
        return;
    }
    let now_ms = crate::util::now_unix_ms_i64();
    let Some(claim) = price::source::claim(core, now_ms) else {
        return;
    };
    let Some(snapshot) = client.snapshot() else {
        return;
    };
    let rows = rows_of(snapshot.markets(), included_funding, &claim);
    drop(snapshot);
    if let Some(runtime) = runtime() {
        if after_gap {
            runtime.record_prices_after_gap(claim.ring_key(), now_ms, rows);
        } else {
            runtime.record_prices(claim.ring_key(), now_ms, rows);
        }
    }
}

/// A trade opened on `exchange_key`/`market` at `open_ms` (true UTC).
///
/// `emulator`: the row's emulator flag; an emulator trade is left out while the tape leaves it
/// out, and an unknown one is recorded.
pub fn trade_opened(
    exchange_key: &str,
    market: &str,
    trade: TradeId,
    open_ms: i64,
    emulator: Option<bool>,
) {
    if !enabled() || excluded(emulator) {
        return;
    }
    if let Some(runtime) = runtime() {
        runtime.trade_opened(exchange_key, market, trade, open_ms);
    }
}

/// A trade closed on `exchange_key`/`market` (true UTC). An emulator trade the tape leaves out
/// is dropped from its key, so what is still due of it is not filed.
pub fn trade_closed(
    exchange_key: &str,
    market: &str,
    trade: TradeId,
    open_ms: i64,
    close_ms: i64,
    emulator: Option<bool>,
) {
    if !enabled() {
        return;
    }
    let excluded = excluded(emulator);
    if let Some(runtime) = runtime() {
        if excluded {
            runtime.drop_trade(exchange_key, market, trade);
        } else {
            runtime.trade_closed(exchange_key, market, trade, open_ms, close_ms);
        }
    }
}

/// The station's tape retention built `keep` — per market, the ground its tape keeps — under a
/// narrowed emulator or tuner-only switch: drop the price history of the same trades.
pub fn apply_keep(keep: Arc<KeepMap>) {
    if !enabled() {
        return;
    }
    if let Some(runtime) = runtime() {
        runtime.apply_keep(keep);
    }
}

/// Whether a trade with this emulator flag is left out, by the tape's own setting.
fn excluded(emulator: Option<bool>) -> bool {
    emulator == Some(true) && !crate::market::tape_recorder::catchup::record_emulator()
}

/// The marked rows assigned to this owner's currency group from the list just applied.
///
/// moonproto clears every market's "mark found" before it applies a list and sets it on the rows
/// that carry one, so this reads exactly the futures rows of the latest list. Spot carries no
/// mark and drops out. Prices only, read through `MarketHandle::price` — never a copy of the
/// whole market (`STATION.md` §7.7 measured what that costs).
///
/// A market absent from a list and one the list carried without a mark look the same here, and
/// both keep their last recorded state: the client itself cannot tell them apart, and its prices
/// stand as they were until a list changes them.
///
/// Args:
///     markets: The client's markets, right after `PricesUpdated`.
///     included_funding: Whether the list carried funding at all.
///     claim: The elected owner's routing snapshot.
fn rows_of(markets: &MarketsState, included_funding: bool, claim: &Claim) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut quotes = Vec::new();
    for handle in markets.iter() {
        let accepted = handle.with(|row| {
            let (quote, accepted) = claim.route_market(handle.name(), Some(&row.base_currency));
            quotes.push((handle.name().to_owned(), quote.to_ascii_uppercase().into()));
            accepted
        });
        if !accepted {
            continue;
        }
        let price = handle.price();
        if !price.mark_price_found {
            continue;
        }
        let funding = included_funding.then(|| {
            let next_ms = price.funding_time().unix_millis();
            (price.funding_rate, next_ms)
        });
        rows.push(Row {
            market: handle.name().to_owned(),
            bid: price.bid,
            ask: price.ask,
            mark: price.mark_price,
            funding,
        });
    }
    claim.remember_quotes(quotes);
    rows
}

#[cfg(test)]
mod tests;
