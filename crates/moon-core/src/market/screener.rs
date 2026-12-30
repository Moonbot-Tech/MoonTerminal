//! Screener data (the "Coin Table"): a snapshot of ALL markets from a provider core.
//!
//! Catalog membership stays on the core's exchange/currency provider; market fields (volumes,
//! deltas, funding and price step) follow each market's quote-group tape on that exchange.
//! The `BTCUSDT@Bybit` market is identical across all cores on that exchange. Account fields are
//! specific to each core, so a row is a market ON ONE CORE: [`MarketDataSource::screener_rows`]
//! states the market half once and repeats it per supplied member with that member's own PnL,
//! Session, position and leverage. Until 2026-09-12 those were SUMMED across the members into one
//! row that carried the provider's name — a row reading "BinF1" while its Session was the whole
//! exchange's, which is what a chart caption on BinF1 then disagreed with. A caller that needs the
//! market half alone, such as the coin search, reads [`MarketDataSource::screener_market_rows`].
//!
//! Moonproto retained history computes the 1m/3m/5m volumes and short-term deltas. On the
//! provider it covers ALL exchange markets (`subscribe_all_trades` -> `TradeStorageScope::All`
//! plus automatic candles), so these columns need no per-market subscriptions.

use moonproto::{MoonTime, state::DerivedDeltaSnapshot};
use std::sync::Arc;

use crate::session::CoreId;

use super::day_move::{DAY_BARS, DayMove, DayScan};
use super::source::{MarketDataSource, max_order_notional, session_base_rate, session_to_usdt};

/// One market on one core: the provider's market data with that core's account fields.
#[derive(Clone, Debug, Default)]
pub struct ScreenerRow {
    /// Catalog provider identifying this row's exchange/currency universe. Individual market
    /// values may come from another quote group's tape on the same exchange.
    pub provider: CoreId,
    /// The core whose account fields this row states — the one a chart opened from it belongs to.
    /// Equal to `provider` on a market-only row, even when another quote group's tape serves it.
    pub core: CoreId,
    /// Canonical market name from `MarketHandle::name()` (exchange `bn_market_name`).
    /// `handles_by_name`, subscriptions, and searches use this key. The Moonbot display name
    /// (`market_name`) cannot open a chart and would produce an empty chart.
    pub market: String,
    /// Coin symbol, such as `BTC`.
    pub coin: String,
    /// The coin's cross-exchange identity, uppercase — [`super::source::MarketLabel::identity`]:
    /// `BONK` for a market one exchange spells `1kBONK` and another `1000BONK`. What a table uses
    /// to line one coin up across exchanges; [`Self::coin`] stays the token to write and filter by.
    pub identity: String,
    /// 24-hour volume from the server's market list, in the quote currency.
    pub vol_24h: f64,
    /// One-hour volume from 5-minute candles, in the quote currency.
    pub vol_1h: f64,
    /// Rolling trade volumes over 1-, 3-, and 5-minute windows, in the quote currency.
    pub vol_1m: f64,
    pub vol_3m: f64,
    pub vol_5m: f64,
    /// Best ask price.
    pub ask: f64,
    /// Highest price in the last hour across 5-minute candles and the current candle.
    pub high_1h: f64,
    /// Exchange maximum order size in the quote currency (Moonbot Max.Order).
    ///
    /// Derived by [`max_order_notional`], which is also what the trading toolbar's readout uses, so
    /// this column and that readout cannot disagree: a stated `max_notional` wins, and otherwise the
    /// quantity cap is converted — through `contract_size` on a coin-margined market, where quantity
    /// counts CONTRACTS, and through the ask elsewhere. Zero means no cap was provided, or that the
    /// price needed to convert one has not arrived yet.
    pub max_order: f64,
    /// Unsigned retained-history movement magnitudes matching the Moonbot Screener table.
    ///
    /// Every period uses MoonProto's combined max/min range contract. Its production-compatible
    /// 3h bucket covers roughly four hours, while 72h covers the available retained candle tail.
    pub d_24h: f64,
    pub d_3h: f64,
    pub d_1h: f64,
    pub d_15m: f64,
    pub d_1m: f64,
    pub d_72h: f64,
    /// Unsigned 5-minute retained-range magnitude, same contract as the other range periods.
    pub d_5m: f64,
    /// Signed 1-hour deviation from the retained average (MoonBot's Coin1hDelta), as the header
    /// ticker reads it. `None` when the market has no delta state yet.
    pub coin_delta_1h: Option<f64>,
    /// Signed 24-hour deviation from the retained average (Coin24hDelta). `None` as above.
    pub coin_delta_24h: Option<f64>,
    /// Where the last 24 hours took the price and by what way; `None` when the retained candles do
    /// not reach a day back, as on a market listed today.
    pub day_move: Option<DayMove>,
    /// Whether [`Self::d_5m`] is a measurement: retained history covers the 5-minute window
    /// ([`RangeEvidence::measures`]). False means the field is the neutral zero fallback, which a
    /// table shows as a dash rather than a real 0.
    pub range_5m_measured: bool,
    /// Whether [`Self::d_15m`] is a measurement, by the same rule over the 15-minute window.
    pub range_15m_measured: bool,
    /// Whether the core these deltas were read from is a Compact core (MoonBot's extreme RAM
    /// savings mode, `extreme_memory_mode` in its Ping).
    ///
    /// Such a core retains only about 25 hours of 5-minute candles, so [`Self::d_72h`] — the
    /// retained candle tail's range — covers about 25 hours there, not 72. The value is kept and
    /// the screener explains it in the cell's tooltip (decided by the developer 2026-12-03). False
    /// while the mode is unknown: a build older than 7.73 N6 never reports it and is a full core.
    pub compact_history: bool,
    /// Funding percentage, as the wire already states it.
    ///
    /// NOT `funding_rate * 100`, which this column printed until 2026-08-24: the value arrives in
    /// percent, so the multiplication showed a −23 % funding where the reference terminal showed
    /// −0.23 %. See `super::source::funding_from_wire`.
    pub funding_pct: f64,
    /// Mark-price deviation from the last price, in percent; `None` if no mark price arrived.
    pub mark_delta_pct: Option<f64>,
    /// Absolute chart price step.
    pub price_step: f64,
    /// Maximum market leverage; zero means spot or unknown.
    pub max_leverage: i32,
    /// Active account leverage on [`Self::core`]; zero means unset.
    pub leverage_x: i32,
    /// Whether margin is isolated on [`Self::core`]; `None` if leverage is unset.
    pub isolated: Option<bool>,
    /// The core's own per-coin profit counter (`b + l + s`), which MoonBot prints as `PnL`.
    ///
    /// NOT the Session counter — that one is [`Self::session`]. Zero on part of the venues even
    /// where MoonBot shows an amount, so a zero here is not "traded to break even". Stated RAW, as
    /// the chart's `PnL` caption prints it: on a coin-margined venue the exchange states it in the
    /// settlement coin, and neither surface converts it. Until 2026-09-12 this column was titled
    /// "Session", which is how it came to disagree with the chart caption of that name.
    pub core_pnl: f64,
    /// The Session counter MoonBot's markets table resets, in USDT through [`session_to_usdt`] —
    /// the rule the chart caption reads, so the two print one number for one core.
    ///
    /// `None` when the core cannot state it: a build predating the protocol field, a base currency
    /// the terminal cannot value in USDT, or no balance row for this market on this core. A real
    /// zero is `Some(0.0)`.
    pub session: Option<f64>,
    /// Open position on [`Self::core`], denominated in the coin.
    pub pos_size: f64,
    /// Open orders for this market on [`Self::core`]. The UI overlay fills this from
    /// `CoreData.orders` because the market layer does not see orders.
    pub orders: u32,
    /// Whether the catalog's `futures_type` is set on this market — the core's own cross-listing
    /// flag, which means something only on some venues; see
    /// [`super::listing::futures_flag_means_listing`]. Evidence for [`Self::listing`], not a
    /// column of its own.
    pub futures_flag: bool,
    /// Whether the coin trades on both market kinds of this exchange or on this one alone.
    ///
    /// Filled by [`MarketDataSource::screener_rows`] and left unknown by
    /// [`MarketDataSource::screener_market_rows`]: the answer costs a read of every connected
    /// core, which the coin search — on the UI thread — must not pay for.
    pub listing: super::listing::Listing,
}

/// One member's account values over an immutable market half shared across the exchange group.
#[derive(Clone, Debug, Default)]
pub struct SharedScreenerRow {
    /// Market fields and identity read once per exchange, without per-member string copies.
    pub market_data: Arc<ScreenerRow>,
    /// Member whose account values and chart this row describes.
    pub core: CoreId,
    /// Active account leverage, or zero when unset.
    pub leverage_x: i32,
    /// Margin mode, absent until leverage is known.
    pub isolated: Option<bool>,
    /// This member's raw profit counter.
    pub core_pnl: f64,
    /// This member's Session counter in USDT, when available.
    pub session: Option<f64>,
    /// This member's open position in the coin.
    pub pos_size: f64,
    /// Exact-market open-order count supplied by the UI store.
    pub orders: u32,
}

impl std::ops::Deref for SharedScreenerRow {
    type Target = ScreenerRow;
    /// Read shared exchange fields while member fields remain explicit on the row.
    fn deref(&self) -> &Self::Target {
        &self.market_data
    }
}

impl SharedScreenerRow {
    /// Create a member row with neutral account values without allocating another market half.
    fn of_market(market_data: Arc<ScreenerRow>, core: CoreId) -> Self {
        Self {
            market_data,
            core,
            leverage_x: 0,
            isolated: None,
            core_pnl: 0.0,
            session: None,
            pos_size: 0.0,
            orders: 0,
        }
    }
}

impl From<ScreenerRow> for SharedScreenerRow {
    /// Move an owned row into a shared publication without changing any account values.
    fn from(row: ScreenerRow) -> Self {
        Self {
            core: row.core,
            leverage_x: row.leverage_x,
            isolated: row.isolated,
            core_pnl: row.core_pnl,
            session: row.session,
            pos_size: row.pos_size,
            orders: row.orders,
            market_data: Arc::new(row),
        }
    }
}

impl ScreenerRow {
    /// Apply one coherent retained-history delta snapshot to every Screener period.
    ///
    /// Args:
    ///     deltas: Combined range deltas, or `None` before retained history is available.
    ///     evidence: What the history store retained, which decides per window whether the short
    ///         ranges were measured. An allocated but still empty store publishes an all-zero
    ///         snapshot, which is not a measured flat market.
    ///
    /// Returns:
    ///     Nothing; all seven delta fields are replaced, missing history becoming neutral zero
    ///     with its window marked unmeasured.
    fn apply_range_deltas(
        &mut self,
        deltas: Option<DerivedDeltaSnapshot>,
        evidence: RangeEvidence,
    ) {
        let has = deltas.is_some();
        self.range_5m_measured = has && evidence.measures(FIVE_MINUTES_MS);
        self.range_15m_measured = has && evidence.measures(FIFTEEN_MINUTES_MS);
        let deltas = deltas.unwrap_or_default();
        self.d_5m = deltas.five_minutes;
        self.d_24h = deltas.twenty_four_hours;
        self.d_3h = deltas.three_hours;
        self.d_1h = deltas.one_hour;
        self.d_15m = deltas.fifteen_minutes;
        self.d_1m = deltas.one_minute;
        self.d_72h = deltas.seventy_two_hours;
    }

    /// Apply the market's signed hour and day deltas, read as the header ticker reads them.
    ///
    /// Each delta is read through [`measured_signed_delta`].
    ///
    /// Args:
    ///     delta: The market's delta state, or `None` while it is unavailable.
    fn apply_signed_deltas(&mut self, delta: Option<moonproto::state::MarketDeltaState>) {
        self.coin_delta_1h =
            delta.and_then(|d| measured_signed_delta(d.coin_1h_avg, d.coin_1h_delta));
        self.coin_delta_24h =
            delta.and_then(|d| measured_signed_delta(d.coin_24h_avg, d.coin_24h_delta));
    }
}

/// Narrow a provider's rows to what one core holds and state them for that core.
///
/// Args:
///     rows: The provider's market rows.
///     carries: The core's own Compact catalog test, or `None` for a full core that holds every
///         market its provider lists.
///     core: The consuming core the rows are stated for.
///
/// Returns:
///     The rows the core can open, each with `core` set to it.
pub fn narrow_to_catalog(
    mut rows: Vec<ScreenerRow>,
    carries: Option<impl Fn(&str) -> bool>,
    core: CoreId,
) -> Vec<ScreenerRow> {
    if let Some(carries) = carries {
        rows.retain(|row| carries(&row.market));
    }
    for row in &mut rows {
        row.core = core;
    }
    rows
}

/// A market's price with its signed hour and day deltas, each `None` until measured.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeasuredTicker {
    pub last: f64,
    pub delta_1h: Option<f64>,
    pub delta_24h: Option<f64>,
}

/// The 5-minute short-range window, in milliseconds.
pub const FIVE_MINUTES_MS: i64 = 5 * 60_000;
/// The 15-minute short-range window, in milliseconds.
pub const FIFTEEN_MINUTES_MS: i64 = 15 * 60_000;
/// Sealed 5-minute candles MoonProto's derived accumulator needs before its candle path counts
/// (`history_store/derived.rs::closed_candle_derived_one_pass`: fewer leave every candle range 0).
const MIN_SEALED_CANDLES: usize = 3;

/// What a market's history store retained, as far as the short ranges are concerned.
///
/// Mirrors MoonProto's derived accumulator per window: the candle path stands once at least
/// [`MIN_SEALED_CANDLES`] sealed candles exist, and covers a window only when a candle (stamped at
/// its period's END) falls inside it; the last-price path covers a window holding two price
/// points, the least a range can be measured from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RangeEvidence {
    /// Sealed 5-minute candles retained (counted up to [`MIN_SEALED_CANDLES`]).
    pub sealed_candles: usize,
    /// Age of the newest candle, sealed or current, in milliseconds.
    pub newest_candle_age_ms: Option<i64>,
    /// Ages of the newest last-price points, newest first, in milliseconds.
    pub price_ages_ms: [Option<i64>; 2],
}

impl RangeEvidence {
    /// Whether a range over the last `window_ms` was measured.
    pub fn measures(&self, window_ms: i64) -> bool {
        let in_window = |age: Option<i64>| age.is_some_and(|a| (0..window_ms).contains(&a));
        let candles =
            self.sealed_candles >= MIN_SEALED_CANDLES && in_window(self.newest_candle_age_ms);
        let prices = self.price_ages_ms.iter().all(|a| in_window(*a));
        candles || prices
    }
}

/// A signed coin delta (MoonBot's Coin1hDelta / Coin24hDelta) as a measurement, or `None`.
///
/// MoonProto zeroes a delta whose average baseline is unavailable, and on installing a baseline
/// sets the average without computing the delta until the next price update. The state carries no
/// marker telling a computed delta from that placeholder, so the rule is: a delta is measured only
/// over a positive baseline AND when it is not exactly zero. A computed delta is exactly zero only
/// when the price equals the average to the last bit; that rare case shows as a dash too, which is
/// the honest cost of never printing an uncomputed 0 as a flat market.
///
/// Args:
///     avg: The delta's retained average (`coin_1h_avg` / `coin_24h_avg`).
///     value: The delta itself.
pub fn measured_signed_delta(avg: f64, value: f64) -> Option<f64> {
    (avg > 0.0 && value.is_finite() && value != 0.0).then_some(value)
}

/// The retained ring excludes the unfinished candle. Feed it last, as for the Screener's
/// daily move, so a change of scale is inferred from neighbouring prices on the same tape.
fn signed_price_change<C>(
    mut scan: DayScan,
    (front, back): (&[C], &[C]),
    candle: impl Fn(&C) -> (i64, f64, f64),
    running: Option<(f64, f64)>,
    now_ms: i64,
    price: f64,
) -> Option<f64> {
    for (time, low, high) in front.iter().chain(back).map(candle) {
        scan.bar(time, low, high);
    }
    if let Some((low, high)) = running {
        scan.bar(now_ms, low, high);
    }
    let change = scan.finish(price)?.change_pct;
    change.is_finite().then_some(change)
}

impl MarketDataSource {
    /// Builds one screener row per market PER MEMBER core of a group on one exchange.
    ///
    /// `provider` is the group's market-data provider core (see
    /// [`MarketDataSource::provider_of`]); `members` are the cores whose account fields the rows
    /// state, one row each per market. In core-filtered mode it may exclude `provider`. A member
    /// whose snapshot lacks a market — or has no snapshot at all yet — still gets every market's
    /// row, with account fields at their defaults: the market exists on the exchange, this core
    /// just states nothing for it, and a Screener filtered to a core still connecting shows the
    /// exchange rather than an unexplained blank. The one exception is a Compact member whose own
    /// list has arrived (`MarketDataSource::compact_catalog`): it loads only its whitelisted
    /// markets and cannot open any other, so it gets rows for those alone. Empty only when the
    /// provider has no snapshot.
    ///
    /// Args:
    ///     provider: The group's market-data provider core.
    ///     members: The cores to state a row for, in the order the rows come out.
    ///
    /// Returns:
    ///     Rows grouped by member, each member's in the provider's market order.
    pub fn screener_rows(&self, provider: CoreId, members: &[CoreId]) -> Vec<SharedScreenerRow> {
        let mut market_rows = self.screener_market_rows(provider);
        if market_rows.is_empty() {
            return Vec::new();
        }
        // Signed here and not in the market half above, which the coin search also reads: the
        // book behind it is rebuilt from every connected core when it ages out, and this method's
        // one caller is the Screener's background publication.
        self.sign_listings(
            provider,
            &mut market_rows,
            crate::util::time::now_unix_ms_i64(),
        );
        let market_rows: Vec<Arc<ScreenerRow>> = market_rows.into_iter().map(Arc::new).collect();
        // Account snapshots come from exactly the supplied members; the provider is not implicit.
        // Each carries its Session base rate, resolved ONCE per member: the rate is a property of
        // the account, and the loop below asks for it on every market of the exchange.
        let member_snaps: Vec<_> = members
            .iter()
            .map(|&core| {
                let snap = self
                    .core_client(core)
                    .and_then(|client| client.snapshot_versioned())
                    .map(|snap| {
                        let rate = session_base_rate(&snap);
                        (snap, rate)
                    });
                (core, snap)
            })
            .collect();
        let mut rows = Vec::with_capacity(market_rows.len() * member_snaps.len());
        for (core, msnap) in &member_snaps {
            let markets = msnap.as_ref().map(|(snap, _)| snap.markets());
            // A Compact member is stated only for the markets it loaded: a row for any other
            // would offer a chart and an order the core cannot take (`compact_catalog`).
            let own = self.compact_catalog(*core);
            for market_row in &market_rows {
                if own
                    .as_ref()
                    .is_some_and(|own| !own.carries(&market_row.market))
                {
                    continue;
                }
                let mut row = SharedScreenerRow::of_market(Arc::clone(market_row), *core);
                if let Some((mh, rate)) = markets
                    .and_then(|markets| markets.get(&row.market))
                    .zip(msnap.as_ref().map(|(_, rate)| *rate))
                {
                    // The Session counter is read inside the same lock as the balance fields
                    // rather than through `MarketHandle::session_profit`, which would take it a
                    // second time per market per member. A core without a balance row for this
                    // market is not a core without a counter: the sparse snapshot states zero for
                    // every market it omits, so `Some(0.0)` lands here.
                    let session = mh.with(|m| {
                        row.core_pnl = m.total_profit();
                        row.pos_size = crate::feed::assets::held_size(
                            m.pos_size,
                            m.pos_dir,
                            m.long_pos_size,
                            m.short_pos_size,
                        );
                        if m.leverage_x != 0 {
                            row.leverage_x = m.leverage_x;
                            row.isolated = Some(m.position_type.is_isolated());
                        }
                        m.session_profit
                    });
                    row.session = session_to_usdt(session, rate);
                }
                rows.push(row);
            }
        }
        rows
    }

    /// The header ticker for one market with its signed deltas read as measurements
    /// ([`measured_signed_delta`]): the price, and each delta only when it was computed.
    ///
    /// Args:
    ///     core: The core the market is read for.
    ///     market: Its canonical market name.
    ///
    /// Returns:
    ///     `None` when the market's provider, snapshot or price is unavailable.
    pub fn measured_ticker(&self, core: CoreId, market: &str) -> Option<MeasuredTicker> {
        let (last, state) = self.market_ticker_state(core, market)?;
        Some(MeasuredTicker {
            last,
            delta_1h: state.and_then(|d| measured_signed_delta(d.coin_1h_avg, d.coin_1h_delta)),
            delta_24h: state.and_then(|d| measured_signed_delta(d.coin_24h_avg, d.coin_24h_delta)),
        })
    }

    /// Signed price change over one, three or twenty-four hours from the Screener's tape.
    /// A range magnitude or a deviation from the moving average would tell a different story.
    /// The provider, ring and price must all be available on the same snapshot.
    pub fn signed_price_change(
        &self,
        core: CoreId,
        market: &str,
        window: crate::config::LabelWindow,
    ) -> Option<f64> {
        let provider = self.provider_of_market(core, market)?;
        let data = self.core_client(provider)?.snapshot_versioned()?;
        let price = data.markets().price(market)?.p_last;
        let derived = data.market_history_derived_snapshot_now(market);
        let candles = data.market_history_readers(market)?.candles_5m?;
        let now_ms = MoonTime::now().unix_millis();
        let (scan, limit) = DayScan::for_window(now_ms, window)?;
        let running = derived
            .and_then(|d| d.current_candle)
            .map(|c| (f64::from(c.low()), f64::from(c.high())));
        candles.with_last(limit, |view| {
            signed_price_change(
                scan,
                view.as_slices(),
                |c| {
                    (
                        c.time().unix_millis(),
                        f64::from(c.low()),
                        f64::from(c.high()),
                    )
                },
                running,
                now_ms,
                price,
            )
        })
    }

    /// Rows one core can open: its provider's market rows, narrowed to its own Compact catalog
    /// and stated for that core.
    ///
    /// Only for a core with a catalog ([`Self::catalog_revision`]): one with no live client gets an
    /// empty list, except in a capture run, whose catalog is the sample one.
    ///
    /// Args:
    ///     core: The core whose openable markets are wanted (a chart core).
    ///
    /// Returns:
    ///     Rows in the provider's market order with `core` set to `core`; empty when the core has
    ///     no provider, its provider no catalog, or no snapshot yet.
    pub fn openable_market_rows(&self, core: CoreId) -> Vec<ScreenerRow> {
        let Some((provider, ..)) = self.catalog_revision(core) else {
            return Vec::new();
        };
        let own = self.compact_catalog(core);
        narrow_to_catalog(
            self.screener_market_rows(provider),
            own.as_ref().map(|own| |market: &str| own.carries(market)),
            core,
        )
    }

    /// Builds the market half of the screener: the catalog provider's list, no account fields.
    ///
    /// Each market's volumes, deltas, funding and caps follow its quote-group tape. `core` remains
    /// the catalog provider and the account fields stay at their defaults; a
    /// caller that wants them per core goes through [`Self::screener_rows`], which builds on this.
    ///
    /// Args:
    ///     provider: A market-data provider core (see [`MarketDataSource::provider_of`]).
    ///
    /// Returns:
    ///     Rows in the provider's market order; empty when it has no client or snapshot yet,
    ///     except on a synthetic core in a fixture run, which answers from `fixture::sample`.
    pub fn screener_market_rows(&self, provider: CoreId) -> Vec<ScreenerRow> {
        let Some(client) = self.core_client(provider) else {
            return crate::fixture::sample::screener_rows(provider);
        };
        let Some(snap) = client.snapshot_versioned() else {
            return Vec::new();
        };
        // Closed 5-minute candles are timestamped at the END of their period, so the cutoff
        // accurately limits the high window to the last hour even for markets with no recent trades.
        let hour_cutoff_ms = MoonTime::now().unix_millis() - 3_600_000;

        let markets = snap.markets();
        // Capture each routed snapshot once for this scan, including unavailable tapes. Never
        // substitute the catalog's stale values when a market's elected tape has no snapshot.
        let mut snapshots = std::collections::HashMap::new();
        snapshots.insert(provider, Some(snap.clone()));
        let mut rows = Vec::with_capacity(markets.market_count());
        // Only copy routing state under the source lock; the scan and snapshot reads run outside it.
        let (catalog_provider, exchange, overrides, owners) = self
            .inner
            .read()
            .expect("market source poisoned")
            .market_routing(provider);
        for handle in markets.iter() {
            let name = handle.name();
            // A Compact-only group's market is read from the one core that owns its tape.
            let owner = owners.as_ref().and_then(|owners| owners.get(name).copied());
            let market_provider = owner.or_else(|| {
                handle.with(|m| {
                    super::source::routing::market_provider(
                        catalog_provider,
                        exchange,
                        overrides.as_ref(),
                        name,
                        Some(&m.base_currency),
                    )
                })
            });
            let Some(market_provider) = market_provider else {
                continue;
            };
            let data = snapshots.entry(market_provider).or_insert_with(|| {
                self.core_client(market_provider)
                    .and_then(|client| client.snapshot_versioned())
            });
            // The label's own rule, taken whole: the catalog's canonic where there is one, the
            // folded token otherwise, already uppercase. A second copy here would be a second
            // opinion about what one coin is. One pass under the market lock, and the token is
            // moved back out of the label rather than cloned twice.
            let (coin, identity, futures_flag) = handle.with(|m| {
                let label = super::source::MarketLabel {
                    coin: m.market_currency.clone(),
                    canonic: m.market_currency_canonic.clone(),
                    quote: String::new(),
                    contract: None,
                };
                let identity = label.identity();
                (
                    label.coin,
                    identity,
                    m.futures_type != moonproto::BaseCurrency::EMPTY,
                )
            });
            let mut row = ScreenerRow {
                provider,
                core: provider,
                market: name.to_string(),
                coin,
                identity,
                futures_flag,
                ..ScreenerRow::default()
            };
            let Some(data) = data.as_ref() else {
                rows.push(row);
                continue;
            };
            let Some(handle) = data.markets().get(name) else {
                rows.push(row);
                continue;
            };
            let (delta_state, last_price) = handle.with(|m| {
                row.vol_24h = m.volume;
                row.ask = m.price.ask;
                row.max_order = max_order_notional(
                    &m.base_currency,
                    m.max_notional(),
                    m.max_qty(),
                    m.price.ask,
                    m.contract_size(),
                )
                .value;
                row.funding_pct = m.funding_rate;
                row.mark_delta_pct =
                    (m.price.mark_price_found && m.price.p_last > 0.0 && m.price.mark_price > 0.0)
                        .then(|| (m.price.mark_price / m.price.p_last - 1.0) * 100.0);
                row.price_step = m.price.chart_price_step;
                row.max_leverage = m.max_leverage;
                (m.delta_state, m.price.p_last)
            });
            let derived = data.market_history_derived_snapshot_now(name);
            let readers = data.market_history_readers(name);
            // Evidence per window from the rings, not the snapshot, which an allocated but empty
            // store also publishes (as all zeros).
            let now_ms = MoonTime::now().unix_millis();
            let mut evidence = RangeEvidence::default();
            if let Some(r) = readers.as_ref() {
                if let Some(ring) = r.candles_5m.as_ref() {
                    ring.with_last(MIN_SEALED_CANDLES, |view| {
                        evidence.sealed_candles = view.len();
                        view.for_each(|c| {
                            evidence.newest_candle_age_ms = Some(now_ms - c.time().unix_millis());
                        });
                    });
                }
                if let Some(ring) = r.last_prices.as_ref() {
                    ring.with_last(2, |view| {
                        let mut ages = Vec::with_capacity(2);
                        view.for_each(|p| ages.push(now_ms - p.unix_millis()));
                        ages.reverse();
                        for (slot, age) in evidence.price_ages_ms.iter_mut().zip(ages) {
                            *slot = Some(age);
                        }
                    });
                }
            }
            if let Some(c) = derived.and_then(|d| d.current_candle) {
                evidence.newest_candle_age_ms = Some(now_ms - c.time().unix_millis());
            }
            row.apply_range_deltas(derived.map(|snapshot| snapshot.deltas), evidence);
            row.apply_signed_deltas(Some(delta_state));
            row.compact_history = data.kernel_health().extreme_memory_mode == Some(true);
            if let Some(d) = derived {
                row.vol_1h = d.candle_volumes.one_hour;
                row.vol_1m = d.trade_volumes.one_minute.total_value();
                row.vol_3m = d.trade_volumes.three_minutes.total_value();
                row.vol_5m = d.trade_volumes.five_minutes.total_value();
                if let Some(c) = d.current_candle {
                    row.high_1h = f64::from(c.high());
                }
            }
            if let Some(candles) = readers.and_then(|r| r.candles_5m) {
                let mut day = DayScan::new(now_ms);
                candles.with_last(DAY_BARS, |view| {
                    view.for_each(|c| {
                        let closed_ms = c.time().unix_millis();
                        if closed_ms >= hour_cutoff_ms {
                            row.high_1h = row.high_1h.max(f64::from(c.high()));
                        }
                        day.bar(closed_ms, f64::from(c.low()), f64::from(c.high()));
                    })
                });
                // The five minutes still running are not in the ring yet.
                if let Some(c) = derived.and_then(|d| d.current_candle) {
                    day.bar(now_ms, f64::from(c.low()), f64::from(c.high()));
                }
                row.day_move = day.finish(last_price);
            }
            rows.push(row);
        }
        rows
    }
}

#[cfg(test)]
mod tests;
