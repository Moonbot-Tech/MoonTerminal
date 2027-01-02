//! Source read plane for revisions, prices, ticker data, search, and chart-history draining.

use crate::account::AccountIdentity;
use crate::data::OrderBookModel;
use crate::feed::SharedMoonClient;
use crate::market::source::{
    MarketLabel, MarketLimits, market_quantity_unit, max_order_notional, position_cap_quote,
    session_usdt,
};
use crate::session::CoreId;

use super::{
    ArbQuote, ArbVenue, CoinTag, DetectSnapshot, LatestPriceError, MarketContextReadout,
    MarketDataSource, MarketFiguresReadout, MarketRevisions, MarketTickerReadout,
    MarketWindowsReadout, OrderSizeRules, rows_to_ticks,
};
use crate::market::candles::ChartCandle;

fn last_row<T: moonproto::state::SeqRingRow>(
    reader: moonproto::state::SeqRingReader<T>,
) -> Option<T> {
    reader.with_last(1, |view| {
        let (head, tail) = view.as_slices();
        tail.last().or_else(|| head.last()).copied()
    })
}

impl super::MarketDataSourceInner {
    /// Keep execution rules on the chart core's catalog provider, independent of tape overrides.
    fn order_rule_provider(&self, core: CoreId) -> Option<CoreId> {
        self.core_provider.get(&core).copied()
    }
}

/// Why a core's exchange could not be addressed for a trade replay.
///
/// A venue this build's directory does not know is NOT a failure here: the address carries
/// `venue: None` ([`ReplayAddress::venue`]), and only the readers that need the venue's public
/// REST refuse it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplayAddressError {
    /// The core has no live market-data provider, so nothing about its exchange is knowable.
    NotConnected,
}

/// How one core's exchange is addressed by the trade replay, resolved from one source snapshot.
///
/// See [`MarketDataSource::replay_address`], which is the only thing that builds it.
///
/// Deliberately not `Debug`: the cache handle owns a channel into a worker thread and has no
/// printable state, and deriving it here would force a `Debug` impl onto that type purely to
/// satisfy a value nobody logs.
#[derive(Clone)]
pub struct ReplayAddress {
    /// Shared source retained for background archive reads against this captured exchange identity.
    pub(crate) history: MarketDataSource,
    /// The venue the core is connected to, as the exchange directory names it; `None` for a
    /// platform ordinal newer than the directory (a broker connected through MoonProto, Aster).
    /// Such an exchange has no public REST route here, but its cores still serve their own
    /// prints: the tape recorder records it and the trade window shows the core's ticks.
    pub venue: Option<crate::venue::Venue>,
    /// Kline-cache address shared by every core on this exchange.
    pub exchange_key: String,
    /// Handle to the ONE open kline cache, or `None` before the terminal supplied its path.
    ///
    /// Handed over rather than reopened: the cache owns a SQLite connection and a worker thread,
    /// and a second instance on the same file would mean a second of each.
    pub cache: Option<crate::market::kline_cache::KlineCache>,
}

impl ReplayAddress {
    /// Wait for `market`'s chart archive from this venue's cores — see
    /// [`MarketDataSource::await_core_archive`]. Blocks up to a few seconds: never on the UI
    /// thread.
    pub fn await_core_archive(&self, market: &str) {
        self.history.await_core_archive(self, market);
    }
}

/// What a market's position actually is: size signed by DIRECTION, with the entry and liquidation
/// prices of the leg that size came from.
///
/// Two facts the net figure alone gets wrong, and both are already handled this way in
/// `feed::assets` — the Assets panel lost short positions to each of them once:
///
/// 1. **Hedge mode keeps the legs separately.** A core holding only a short reports `pos_size == 0`
///    with `short_pos_size` set, and reading the net would call that market flat.
/// 2. **Direction is not always in the sign.** A core can report a POSITIVE NET size with
///    `pos_dir == Sell`, and taking the sign alone would paint that short as a long.
///
/// The second rule applies to the NET branch only, and that is not a shortcut: `OrderType::Sell` is
/// byte 0 and is also `OrderType::default()` — what a core writes when it states no direction at
/// all. A leg branch already knows its direction from the leg it read, so consulting `pos_dir`
/// there would turn every long-only hedge position into a short the moment that field was absent.
/// `feed::assets` draws the line in the same place.
pub(super) fn position_of(
    pos: &moonproto::state::MarketBalancePosition,
) -> (Option<f64>, f64, f64) {
    let size = crate::feed::assets::held_size(
        pos.pos_size,
        pos.pos_dir,
        pos.long_pos_size,
        pos.short_pos_size,
    );
    if !size.is_finite() || size == 0.0 {
        return (None, 0.0, 0.0);
    }
    let (price, liq) = if pos.pos_size != 0.0 {
        (pos.pos_price, pos.liq_price)
    } else if size < 0.0 {
        (pos.short_pos_price, pos.short_liq_price)
    } else {
        (pos.long_pos_price, pos.long_liq_price)
    };
    (Some(size), price, liq)
}

/// Deployer names out of one snapshot's `AuthCheck` response.
pub(super) fn dex_names_of(snapshot: &moonproto::MoonClientSnapshot) -> Vec<String> {
    snapshot
        .auth_info()
        .map(|info| info.known_dexes.iter().map(|d| d.name.clone()).collect())
        .unwrap_or_default()
}

/// Account identity out of one snapshot's `AuthCheck` response.
pub(super) fn account_identity_of(
    snapshot: &moonproto::MoonClientSnapshot,
) -> Option<AccountIdentity> {
    let info = snapshot.auth_info()?;
    AccountIdentity::from_auth(&info.account_id, &info.btc_address, info.binance_account_id)
}

/// The protocol's platform code for a raw wire byte.
///
/// `ArbPlatformCode::from_byte` is not public outside the protocol's diagnostics build, and the
/// named constants cover only what THAT build knew about — which is exactly the venue this terminal
/// then cannot read (the reference terminal shows an `OkxF` column whose code appears in no
/// constant). `hyper_deployer` is public and is a plain `50 + index` with wrapping arithmetic, so
/// it reaches every byte.
///
/// Ugly on purpose, and deliberately the ONLY place the numbering is bridged: see
/// docs-internal/FORK_BUGS.md, where a public byte constructor is asked for.
pub(super) fn platform_code(byte: u8) -> moonproto::ArbPlatformCode {
    moonproto::ArbPlatformCode::hyper_deployer(byte.wrapping_sub(ArbVenue::DEPLOYER_BASE))
}

/// A figure the venue states, or nothing.
///
/// Zero is how every unset double arrives from the wire — an absent bid, a spot market's mark, a
/// coin whose 24-hour volume has not been sent yet — and a caption that printed it would state a
/// fact the exchange never gave. Non-finite is the same case through a different door.
pub(super) fn positive(v: f64) -> Option<f64> {
    (v.is_finite() && v > 0.0).then_some(v)
}

/// The most grid steps a price may span and still be an exchange grid: nine significant figures.
///
/// Real grids stay well inside it (spot BTC on a cent is seven figures at 73 850, and keeps a
/// hundredfold margin), so no venue's tick is ever refused. It is deliberately not the `f32`
/// mantissa (`2^24` steps): that refused spot BTC's cent above ~167 772, and order lines and
/// figures print the tick from `f64`. The cost is that a placeholder priced below `0.01` still
/// passes as a grid.
const MAX_STEPS_PER_PRICE: f64 = 1e9;

/// The market's price tick, or the grid its price precision implies when the tick is not usable.
///
/// Both arrive as zero while unset, so a zero precision says nothing and is not read as a grid of
/// whole units. The precision is trusted only within `1..=12` decimals: past that the grid is
/// finer than an `f32` price can hold, and a negative count is not a precision.
///
/// Either candidate is a grid only against the price it divides: one finer than
/// [`MAX_STEPS_PER_PRICE`] steps per price is a placeholder. Hyperliquid stores `1e-11` there
/// and prices on five significant figures instead; read as the tick, it put 11 decimals on the
/// axis of a 277-dollar market and left the ladder without a readable row (#1289). A coin whose
/// price really sits that fine keeps the step. Without a price nothing can be judged, so the
/// answer waits for one rather than latching a placeholder.
///
/// Args:
///     tick: The market's tick size as the wire holds it.
///     precision: The market's price precision in decimals.
///     price: The market's last price.
///
/// Returns:
///     The step, or `None` while neither candidate is a usable grid at this price.
pub(super) fn tick_or_precision(tick: f64, precision: i32, price: f64) -> Option<f64> {
    let price = positive(price)?;
    let resolvable = |step: &f64| price / step <= MAX_STEPS_PER_PRICE;
    positive(tick).filter(resolvable).or_else(|| {
        (1..=12)
            .contains(&precision)
            .then(|| 10f64.powi(-precision))
            .filter(resolvable)
    })
}

/// Return a short exchange-type label from `server_info.exchange_type_mask`.
///
/// The core is i18n-agnostic, so spot and futures labels are plain Russian strings that the UI may
/// relocalize. The mask represents connection capabilities; a single connection usually sets one
/// trading bit.
fn exchange_kind_label(info: &moonproto::ServerInfo) -> String {
    use moonproto::ExchangeTypeMask as M;
    let spot = info.supports(M::SPOT);
    let fut = info.supports(M::FUTURES);
    let dex = info.supports(M::DEX);
    match (dex, fut, spot) {
        (true, _, _) => "DEX".to_string(),
        (false, true, false) => "Фьючи".to_string(),
        (false, false, true) => "Спот".to_string(),
        (false, true, true) => "Спот/Фьючи".to_string(),
        _ => String::new(),
    }
}

impl MarketDataSource {
    /// Version of the market CATALOG `core` reads — its provider's: which markets exist, their
    /// quotes and trading status. Unlike [`Self::snapshot_revision`] it does not move on price
    /// updates, so a consumer of [`Self::tradable_coins`] can key a cache on it.
    ///
    /// Returns:
    ///     `(provider, client epoch, catalog count)`, or `None` while there is no provider client;
    ///     a synthetic core in a capture run answers with the version of `fixture::sample`, under
    ///     epoch 0, which no installed client has.
    pub fn catalog_revision(&self, core: CoreId) -> Option<(CoreId, u64, u64)> {
        let inner = self.inner.read().expect("market source poisoned");
        let provider = inner.core_provider.get(&core).copied()?;
        #[cfg(feature = "test-support")]
        if let Some(markets) = inner.seeded.get(&provider) {
            return Some((provider, 0, markets.len() as u64));
        }
        let (epoch, catalog) = inner
            .clients
            .get(&provider)
            .and_then(SharedMoonClient::catalog_revision)
            .or_else(|| Some((0, crate::fixture::sample::catalog_version()?)))?;
        Some((provider, epoch, catalog))
    }

    /// Cheap hot-path revision for a consumer core. This reads one monotonic
    /// MoonProto snapshot number and does not clone the snapshot or drain rings.
    pub fn snapshot_revision(&self, core: CoreId) -> Option<(CoreId, u64)> {
        let (provider, client) = {
            let inner = self.inner.read().expect("market source poisoned");
            let provider = inner.core_provider.get(&core).copied()?;
            let client = inner.clients.get(&provider)?.get()?;
            (provider, client)
        };
        Some((provider, client.snapshot_revision().unwrap_or(0)))
    }

    /// Cheap revision of one consumer core's own account snapshot.
    ///
    /// Unlike [`Self::snapshot_revision`] and [`Self::market_revisions`], this deliberately does
    /// not follow provider deduplication: PnL and Session belong to the consumer core, whose reset
    /// or balance update need not move the shared provider's market-data revisions.
    ///
    /// Args:
    ///     core: Consumer core whose own client is read.
    ///
    /// Returns:
    ///     The client's monotonic snapshot revision, or `None` while no client is installed.
    pub fn account_revision(&self, core: CoreId) -> Option<u64> {
        self.core_client(core)?.snapshot_revision()
    }

    /// Cheap per-market wake revision for a consumer core.
    ///
    /// This is terminal-owned causality, not a MoonProto storage policy:
    /// feed threads mark the markets touched by domain events, and visible
    /// charts compare this one number before pulling retained rows or books.
    pub fn market_revisions(&self, core: CoreId, market: &str) -> Option<MarketRevisions> {
        let inner = self.inner.read().expect("market source poisoned");
        let provider = inner.market_provider(core, market)?;
        let generation = inner
            .provider_generations
            .get(&provider)
            .copied()
            .unwrap_or(0);
        let counters = inner
            .market_revisions
            .get(&provider)
            .and_then(|markets| markets.get(market))
            .copied()
            .unwrap_or_default();
        Some(MarketRevisions {
            provider,
            generation,
            history: counters.history,
            book: counters.book,
            meta: counters.meta,
            archive: counters.archive,
        })
    }

    /// Read the latest retained trade, last-price ring or catalog price from the market's tape.
    pub fn latest_price(&self, core: CoreId, market: &str) -> Result<f32, LatestPriceError> {
        let client = {
            let inner = self.inner.read().expect("market source poisoned");
            let provider = inner
                .market_provider(core, market)
                .ok_or(LatestPriceError::NoProvider)?;
            inner
                .clients
                .get(&provider)
                .and_then(SharedMoonClient::get)
                .ok_or(LatestPriceError::NoClient)?
        };
        let snapshot = client
            .snapshot_versioned()
            .ok_or(LatestPriceError::NoSnapshot)?;
        // History is an OPTIMIZATION here, not a requirement: moonproto builds a history store only
        // for markets inside the client's `TradeStorageScope`, so demanding readers used to fail
        // outright on a market whose `p_last` the snapshot holds — with the fallback below sitting
        // unreachable underneath. Every caller wants the last price, not the store it came from.
        if let Some(readers) = snapshot.market_history_readers(market) {
            if let Some(row) = readers
                .futures_trades
                .or(readers.spot_trades)
                .and_then(last_row)
            {
                if row.price.is_finite() && row.price > 0.0 {
                    return Ok(row.price);
                }
            }
            if let Some(row) = readers.last_prices.and_then(last_row) {
                let price = row.price();
                if price.is_finite() && price > 0.0 {
                    return Ok(price);
                }
            }
        }

        let price = snapshot
            .markets()
            .price(market)
            .map(|p| p.p_last as f32)
            .filter(|p| p.is_finite() && *p > 0.0)
            .ok_or(LatestPriceError::NoPrice)?;
        Ok(price)
    }

    /// The best price a marketable order on `market` meets: the best ask for a buy (`asks`), the
    /// best bid for a sell.
    ///
    /// Read from the core's own markets-list quote, the bid and ask Moonbot itself trades against.
    /// It refreshes every couple of seconds, so in a fast move it can trail the market by that
    /// much. The streamed order book is deliberately NOT used: switching a chart's book layer off
    /// stops its stream but leaves the last book in the store, with no timestamp to tell it is
    /// frozen, and a frozen ask would be worse than a quote two seconds old. `None` when the
    /// quote holds no finite positive price on that side.
    pub fn touch_price(&self, core: CoreId, market: &str, asks: bool) -> Option<f64> {
        let live = |p: f64| p.is_finite() && p > 0.0;
        let client = {
            let inner = self.inner.read().expect("market source poisoned");
            let provider = inner.market_provider(core, market)?;
            #[cfg(feature = "test-support")]
            if inner
                .seeded
                .get(&provider)
                .is_some_and(|m| m.contains_key(market))
            {
                let store = inner.store.read().expect("market store poisoned");
                let (bid, ask) = store.view(provider, market)?.book.best_bid_ask()?;
                return Some(f64::from(if asks { ask } else { bid })).filter(|p| live(*p));
            }
            inner
                .clients
                .get(&provider)
                .and_then(SharedMoonClient::get)?
        };
        let price = client.snapshot_versioned()?.markets().price(market)?;
        Some(if asks { price.ask } else { price.bid }).filter(|p| live(*p))
    }

    /// Return the core's time of the newest retained trade on `market`, in Unix milliseconds.
    ///
    /// Reads the ring directly rather than a chart's windowed copy, so a trade stamped ahead of
    /// the local clock is still seen. `None` when the provider, snapshot or trade store is missing
    /// or holds no trade yet.
    pub fn latest_trade_ms(&self, core: CoreId, market: &str) -> Option<i64> {
        let client = {
            let inner = self.inner.read().expect("market source poisoned");
            let provider = inner.market_provider(core, market)?;
            inner
                .clients
                .get(&provider)
                .and_then(SharedMoonClient::get)?
        };
        let snapshot = client.snapshot_versioned()?;
        let readers = snapshot.market_history_readers(market)?;
        let reader = readers.futures_trades.or(readers.spot_trades)?;
        Some(last_row(reader)?.unix_millis())
    }

    /// Return the USD rate for `currency`.
    ///
    /// A USD stablecoin maps to 1; otherwise this uses `p_last` for the coin's USDT market,
    /// whatever this exchange calls it. `None` means the provider, snapshot, market, or rate is
    /// unavailable. This uses the same linear model as `feed::assets`, without contract multipliers.
    pub fn currency_usd_rate(&self, core: CoreId, currency: &str) -> Option<f64> {
        if currency.is_empty() {
            return None;
        }
        if crate::symbol::is_usd_stable(currency) {
            return Some(1.0);
        }
        // Client and naming family come from ONE guard: read separately, a provider election
        // landing between them would price against one exchange's catalog while spelling the
        // market for another's.
        let (client, exchange) = {
            let inner = self.inner.read().expect("market source poisoned");
            let catalog_provider = inner.core_provider.get(&core).copied()?;
            let exchange = inner.exchange_of_provider(catalog_provider);
            // A split Compact-only group has no currency override: its coin/USDT market lives
            // with the core that owns it, whichever spelling the exchange uses.
            let owner = inner.market_owners.get(&core).and_then(|owners| {
                crate::symbol::parse::market_names_for(
                    &currency.to_ascii_uppercase(),
                    "USDT",
                    exchange,
                )
                .find_map(|name| owners.get(name.as_str()).copied())
            });
            let provider = match owner {
                Some(owner) => owner,
                None => super::routing::quote_provider(
                    Some(catalog_provider),
                    inner.market_provider_overrides.get(&core),
                    "USDT",
                )?,
            };
            let client = inner
                .clients
                .get(&provider)
                .and_then(SharedMoonClient::get)?;
            (client, exchange)
        };
        let snapshot = client.snapshot_versioned()?;
        // How the coin/USDT market is spelled depends on the exchange; the shared helper asks the
        // naming module instead of concatenating, which only ever produced Binance-style names.
        crate::feed::assets::price_of_pair(
            snapshot.markets(),
            &currency.to_ascii_uppercase(),
            "USDT",
            exchange,
        )
    }

    /// Everything a trade replay needs to address one core's exchange, resolved in ONE lock.
    ///
    /// This is the single bridge from a report row's `core_uid` to the public REST world, and it
    /// exists as one call rather than three because all three answers must come from the SAME
    /// snapshot: a provider election that moved between two reads would pair one core's venue with
    /// another's cache key and quietly file rows under the wrong exchange.
    ///
    /// It also carries the ONE honest limitation of the whole feature. Neither the venue nor the
    /// cache key is durable — the platform ordinal is reported by a LIVE core and is never written
    /// to `servers.enc` — so a trade whose core is offline, disabled, or since removed is refused
    /// here and the window says so by name. That is the same boundary the existing Report
    /// coin click already stops at; making it durable means widening the report replica's schema,
    /// which is a different change with a different blast radius.
    ///
    /// Args:
    ///     core: Core that recorded the report row.
    ///
    /// Returns:
    ///     The venue (`None` for a platform ordinal the exchange directory does not know), the
    ///     shared kline-cache address, and a handle to the cache itself; or
    ///     [`ReplayAddressError::NotConnected`] when this core has no live market-data provider.
    pub fn replay_address(&self, core: CoreId) -> Result<ReplayAddress, ReplayAddressError> {
        let inner = self.inner.read().expect("market source poisoned");
        let provider = inner
            .core_provider
            .get(&core)
            .copied()
            .ok_or(ReplayAddressError::NotConnected)?;
        let exchange = inner
            .provider_exchange
            .get(&provider)
            .copied()
            .ok_or(ReplayAddressError::NotConnected)?;
        Ok(ReplayAddress {
            history: self.clone(),
            // `venue` answers `None` for an ordinal this build does not know rather than guessing
            // a neighbour's. The address still resolves (LinKvo 15.10): the key and the core's
            // own prints need no directory, only a venue's public REST does — and every reader of
            // that REST refuses a `None` venue on its own.
            venue: crate::venue::venue(exchange.code),
            // The exact spelling the live path and the recorder already file rows under; a
            // divergence here would silently split the cache in two.
            exchange_key: format!("{}:{:08x}", exchange.code, exchange.dex),
            cache: inner.kline_cache.clone(),
        })
    }

    /// What a contract of the market's public trade route is worth, from the core's address and
    /// contract terms. A core that is not connected cannot say.
    pub fn replay_tick_value(
        &self,
        core: CoreId,
        market: &str,
    ) -> crate::market::trade_replay::venue_caps::TickValue {
        use crate::market::trade_replay::venue_caps::{TickValue, tick_value};
        let Ok(address) = self.replay_address(core) else {
            return TickValue::Unknown;
        };
        let terms = self.market_contract_terms(core, market);
        tick_value(
            address.venue,
            terms
                .as_ref()
                .map(|(quote, size, step)| (quote.as_str(), *size, *step)),
        )
    }

    /// The ONE open kline cache, or `None` before the terminal supplied its path — for a reader
    /// that needs history bars without a replay address (the tuner's live deltas).
    pub fn kline_cache(&self) -> Option<crate::market::kline_cache::KlineCache> {
        self.inner
            .read()
            .expect("market source poisoned")
            .kline_cache
            .clone()
    }

    /// The local kline cache and the exchange key one chart market's rows are filed under, or
    /// `None` while either is unknown.
    ///
    /// For a reader that turns the terminal's OWN candles into something else off the UI thread —
    /// the chart's auto figures — and must never ask a core for history to do it. Both answers come
    /// from one lock, for the reason [`Self::replay_address`] gives: a provider election between two
    /// reads would pair one exchange's key with another's rows.
    ///
    /// The bench (`--fixture`) files its candles under its own key and has no provider, so a market
    /// it covers answers with that key — the same branch `read_chart_history_into` takes.
    pub fn kline_address(
        &self,
        core: CoreId,
        market: &str,
    ) -> Option<(crate::market::kline_cache::KlineCache, String)> {
        let inner = self.inner.read().expect("market source poisoned");
        let cache = inner.kline_cache.clone()?;
        if let Some(fixture) = crate::fixture::active().filter(|f| f.covers(market)) {
            return Some((cache, fixture.exchange().to_owned()));
        }
        let provider = inner.market_provider(core, market)?;
        let exchange = inner.provider_exchange.get(&provider)?;
        // The exact spelling the live history path writes and reads (`history.rs`).
        Some((cache, format!("{}:{:08x}", exchange.code, exchange.dex)))
    }

    /// The catalog-verified market a report row's `coin` names on `core`, or `None`.
    ///
    /// Supports both historical formats of the stored value: a base (`M`) and an already complete
    /// market (`MUSDT`). A base is spelled into a market by `symbol::parse::market_names_for`,
    /// which knows each exchange's form, and the core's catalog must verify the result — a folded
    /// token (`1kRATS` for `1000RATSUSDT`) is connected to its market by the catalog's own label,
    /// never by reading the name. An empty universe is catalog-not-ready, never permission to
    /// return an unverified key.
    ///
    /// Where the catalog lists the token against several quotes, the market in the core's own
    /// account currency (BaseCheck `base_currency_name`) wins, and the quote setting only while
    /// the core has not stated one: the setting defaults to `BTCUSDT` and is not what the core
    /// trades in.
    ///
    /// Args:
    ///     core: Core that recorded the row.
    ///     quote: That core's quote setting (`ServerConfig::market`).
    ///     coin: Historical base coin or full market value from the row.
    ///
    /// Returns:
    ///     Catalog-verified market, or `None` while the core cannot resolve it.
    pub fn resolve_market(&self, core: CoreId, quote: &str, coin: &str) -> Option<String> {
        // One snapshot answers the search and the labels: `CatalogLookup` holds it.
        self.catalog_lookup(core)?
            .resolve_market(quote, self.traded_quote(core), coin)
    }

    /// The unverified names a report row's `coin` would carry on `core`'s exchange, for a coin
    /// whose catalog no longer lists it ([`super::CatalogLookup::unlisted_spellings`]).
    ///
    /// For a caller that confirms one against the local tape store after [`Self::resolve_market`]
    /// answered `None`, so a trade on a market delisted since keeps the prints it was filed with.
    ///
    /// Returns:
    ///     The candidates, or nothing while the core has no catalog yet.
    pub fn unlisted_spellings(&self, core: CoreId, quote: &str, coin: &str) -> Vec<String> {
        self.catalog_lookup(core)
            .map(|lookup| lookup.unlisted_spellings(quote, self.traded_quote(core), coin))
            .unwrap_or_default()
    }

    /// The quote currency `core` trades in — its account currency from BaseCheck
    /// (`base_currency_name`), uppercase — for choosing among one coin's markets in several
    /// quotes ([`crate::market::pick_market_for_coin`]).
    ///
    /// Read off the core's OWN client, not its market provider's: the account is the core's.
    /// BaseCheck is the first step of a connection, before the market list, so a core whose
    /// catalog is in has this too.
    ///
    /// Returns:
    ///     The currency, or `None` while the core is not connected or stated none.
    pub fn traded_quote(&self, core: CoreId) -> Option<String> {
        self.core_client(core)
            .and_then(|client| client.snapshot_versioned())
            .and_then(|snapshot| snapshot.server_info().base_currency_name.clone())
            .map(|name| name.trim().to_ascii_uppercase())
            .filter(|name| !name.is_empty())
    }

    /// The naming family of the exchange `core` reads market data from.
    ///
    /// It follows the market-data provider, because that is whose catalog the names come from.
    /// Before identity arrives the family is `Unknown`, which recognizes the name's shape.
    pub fn exchange_of(&self, core: CoreId) -> crate::symbol::Exchange {
        let inner = self.inner.read().expect("market source poisoned");
        let provider = inner.core_provider.get(&core).copied().unwrap_or(core);
        inner.exchange_of_provider(provider)
    }

    /// How a market is NAMED to the user: its coin token and quote currency.
    ///
    /// THE source of truth for every surface that shows a ticker — the search popup, the chart
    /// label, tab titles, the header list, detect cards, Alerts. The catalog answers first
    /// (`market_currency` / `base_currency`, the fields the core itself uses and matches its coin
    /// lists against), and the per-exchange name rules answer only for a market the catalog does
    /// not hold. Both live behind this one call so a caller cannot pick the weaker one by
    /// accident: that is how the same coin came to read three different ways in three panels.
    ///
    /// Resolve this where a market is ASSIGNED — a pane, a row, a search hit — and keep the
    /// result. It takes the source lock and reads a snapshot, so it does not belong in a
    /// per-frame render path.
    pub fn market_label(&self, core: CoreId, market: &str) -> MarketLabel {
        let mut labels = self.market_labels(core, std::slice::from_ref(&market));
        debug_assert_eq!(labels.len(), 1, "market_labels is parallel to its input");
        labels.pop().unwrap_or_default()
    }

    /// [`Self::market_label`] for many markets of ONE core, resolved under a single lock and a
    /// single snapshot.
    ///
    /// A search popup asks about dozens of markets per keystroke; asking one at a time would take
    /// the source lock once per row. The result is parallel to `markets`.
    pub fn market_labels(&self, core: CoreId, markets: &[&str]) -> Vec<MarketLabel> {
        let (client, exchange) = {
            let inner = self.inner.read().expect("market source poisoned");
            let provider = inner.core_provider.get(&core).copied().unwrap_or(core);
            let client = inner.clients.get(&provider).and_then(SharedMoonClient::get);
            (client, inner.exchange_of_provider(provider))
        };
        let snapshot = client.and_then(|client| client.snapshot_versioned());
        let catalog = snapshot.as_ref().map(|snapshot| snapshot.markets());
        markets
            .iter()
            .map(|market| super::catalog_lookup::label_in(catalog, market, exchange))
            .collect()
    }

    /// Return the USD rate for the quote currency of `market`.
    ///
    /// This converts `quantity * price` notional into USD. A USDT quote maps to 1, while a BTC quote
    /// uses the BTC/USDT rate. `None` means the rate is unknown.
    pub fn quote_usd_rate(&self, core: CoreId, market: &str) -> Option<f64> {
        // Read by SHAPE, without the exchange: this sits on the chart's per-frame order-label
        // rebuild, and taking the market-source lock to learn the family would cost one there for
        // every label — while the shape reading lands on the same quote for every name a core
        // lists (asserted over the real-name fixture in `tests/market_naming.rs`).
        let quote = crate::symbol::resolve_quote(market);
        if quote.is_empty() {
            // HL/HIP-3 DEX perpetuals use names such as `xyz:BIRD`, consisting of a DEX prefix and
            // coin. Their USDC quote is absent from the name, so the suffix parser cannot find it.
            // These markets are nevertheless quoted in USDC, a USD stablecoin with a rate near 1.
            // Without this fallback, `quote_usd` was None and the size label fell back from a USD
            // notional such as `$50` to a coin quantity such as `11.8`.
            return Some(1.0);
        }
        self.currency_usd_rate(core, &quote)
    }

    /// Return the market-data provider core for a consumer core.
    ///
    /// This is the catalog deduplication key: cores in the same exchange/currency group share it,
    /// except in a group split between its Compact cores, where each Ready Compact core with a
    /// listed catalog is its own catalog provider (the group's other cores keep the elected one).
    /// Individual market values use [`Self::provider_of_market`] instead.
    pub fn provider_of(&self, core: CoreId) -> Option<CoreId> {
        self.inner
            .read()
            .expect("market source poisoned")
            .core_provider
            .get(&core)
            .copied()
    }

    /// Return the core whose tape serves this market for `core`: the market's owner when a split
    /// Compact-only group on the core's exchange owns it, else the provider of the market's quote
    /// group, else the core's catalog provider. Separate mode publishes no overrides or owners, so
    /// every market stays on its own core.
    pub fn provider_of_market(&self, core: CoreId, market: &str) -> Option<CoreId> {
        self.inner
            .read()
            .expect("market source poisoned")
            .market_provider(core, market)
    }

    /// Return the live MoonProto client for the specific core, not its market-data provider.
    ///
    /// Every reader of an ACCOUNT field goes through this — the screener, `market_figures` and
    /// `market_limits`'s position cap — because those differ between cores sharing one provider.
    pub(crate) fn core_client(
        &self,
        core: CoreId,
    ) -> Option<std::sync::Arc<moonproto::MoonClient>> {
        let inner = self.inner.read().expect("market source poisoned");
        inner.clients.get(&core).and_then(SharedMoonClient::get)
    }

    /// The newest live-trade stamp across every market of `core`'s own client.
    ///
    /// MoonProto stamps a market (`MarketTradeState::last_got_all_trades_ms` for futures,
    /// `last_got_spot_trades_ms` for spot) with its receive clock on every trade row it applies
    /// from the stream, and only for markets its trade scope keeps. Only a change is meaningful:
    /// the caller compares two readings and never the clock, so the stamp's units do not matter —
    /// and the clock is the client's own, restarting with every new client.
    ///
    /// Returns:
    ///     The maximum stamp, or `None` while the core has no client or its catalog lists nothing.
    pub(crate) fn trade_tail_mark(&self, core: CoreId) -> Option<i64> {
        let snapshot = self.core_client(core)?.snapshot()?;
        snapshot
            .markets()
            .iter()
            .map(|handle| {
                let tail = handle.trade_state();
                tail.last_got_all_trades_ms
                    .max(tail.last_got_spot_trades_ms)
            })
            .max()
    }

    /// The upper-cased tickers `core` can receive trades for: one per market of its OWN catalog
    /// quoted in its account currency, the only markets a core subscribes its trade stream to.
    ///
    /// Returns:
    ///     The tickers, or `None` while the core has no client or its catalog lists nothing.
    pub(crate) fn traded_tickers(&self, core: CoreId) -> Option<Vec<String>> {
        #[cfg(test)]
        {
            let inner = self.inner.read().expect("market source poisoned");
            if let Some(tickers) = inner.test_tickers.get(&core) {
                return Some(tickers.clone());
            }
        }
        let snapshot = self.core_client(core)?.snapshot_versioned()?;
        let tickers: Vec<String> = snapshot
            .markets()
            .iter()
            .filter_map(|handle| {
                handle.with(|m| {
                    m.is_btc_market
                        .then(|| m.market_currency.trim().to_ascii_uppercase())
                })
            })
            .collect();
        (!tickers.is_empty()).then_some(tickers)
    }

    /// Connection proof accepted by the owning feed after its lifecycle validation.
    pub(crate) fn core_automation_origin(
        &self,
        core: CoreId,
    ) -> Option<crate::automation::ConnectionOrigin> {
        let inner = self.inner.read().expect("market source poisoned");
        inner
            .clients
            .get(&core)
            .and_then(SharedMoonClient::automation_origin)
    }

    /// Return MoonProto's `chart_price_step` for a market: the CHART's aggregation step, not the
    /// exchange's tick. moonproto derives it from the ask as `max(eps, ask / 5000)` (Delphi
    /// `AddNewAksPrice`), so it is off the market's price grid — COOL at ~0.0019 reads
    /// 0.00000038 against a tick of 0.000001 (2026-09-26). It suits what the chart groups by (the
    /// HVol bins); a caller that needs the price grid itself — a level an order can stand at —
    /// must not read it as one. `None` means the provider, snapshot, or market is unavailable, or
    /// the step is non-positive; callers then fall back to their own rule rather than inventing a
    /// step.
    pub fn price_step(&self, core: CoreId, market: &str) -> Option<f64> {
        let client = {
            let inner = self.inner.read().expect("market source poisoned");
            let provider = inner.order_rule_provider(core)?;
            inner
                .clients
                .get(&provider)
                .and_then(SharedMoonClient::get)?
        };
        let snapshot = client.snapshot_versioned()?;
        let step = snapshot.markets().price(market)?.chart_price_step;
        (step.is_finite() && step > 0.0).then_some(step)
    }

    /// Return the exchange's price tick for a market: the grid a resting order's price stands on,
    /// unlike [`Self::price_step`]. The chart's price ladder buckets the book by it.
    ///
    /// A market whose tick did not arrive falls back to its price precision (`10^-precision`), the
    /// grid the exchange prints prices at. Either figure is judged against the market's last price
    /// (`tick_or_precision`), so a placeholder far finer than that price is not taken for the
    /// grid. `None` means the provider, snapshot, market or price is unavailable, or neither
    /// figure is usable; the ladder then keeps the glass instead of inventing a grid, and the
    /// labels print at the price's magnitude. A synthetic core in a capture run has no client and
    /// answers from `fixture::sample`.
    pub fn price_tick(&self, core: CoreId, market: &str) -> Option<f64> {
        let client = {
            let inner = self.inner.read().expect("market source poisoned");
            let provider = inner.order_rule_provider(core)?;
            #[cfg(feature = "test-support")]
            if let Some((tick, _)) = inner.seeded.get(&provider).and_then(|m| m.get(market)) {
                return Some(*tick);
            }
            inner.clients.get(&provider).and_then(SharedMoonClient::get)
        };
        let Some(client) = client else {
            return crate::fixture::sample::price_tick(market);
        };
        let snapshot = client.snapshot_versioned()?;
        let markets = snapshot.markets();
        let (tick, precision) = markets
            .get(market)?
            .with(|m| (m.tick_size(), m.price_precision()));
        let price = markets.price(market).map_or(0.0, |p| p.p_last);
        tick_or_precision(tick, precision, price)
    }

    /// Return the last price and signed 1-hour and 24-hour percentage deltas for a market.
    ///
    /// MoonProto's `MarketDeltaState` defines `coin_1h_delta` and `coin_24h_delta` as deviations
    /// from retained averages, matching MoonBot's Coin1hDelta semantics. This feeds the header
    /// ticker; the Screener uses unsigned retained-range deltas instead. `None` means the provider,
    /// snapshot, or market is unavailable.
    pub fn market_ticker(&self, core: CoreId, market: &str) -> Option<MarketTickerReadout> {
        let (last, delta) = self.market_ticker_state(core, market)?;
        let delta = delta.unwrap_or_default();
        Some(MarketTickerReadout {
            last,
            delta_1h_pct: delta.coin_1h_delta,
            delta_24h_pct: delta.coin_24h_delta,
        })
    }

    /// One lookup of a market's last price and raw delta state, shared by the ticker readers.
    ///
    /// Returns:
    ///     The last price and the delta state (`None` while the market has none); `None` when the
    ///     provider, its snapshot or a positive price is unavailable. A synthetic core in a capture
    ///     run has no client and answers from `fixture::sample`.
    pub(crate) fn market_ticker_state(
        &self,
        core: CoreId,
        market: &str,
    ) -> Option<(f64, Option<moonproto::state::MarketDeltaState>)> {
        let client = {
            let inner = self.inner.read().expect("market source poisoned");
            let provider = inner.market_provider(core, market)?;
            inner.clients.get(&provider).and_then(SharedMoonClient::get)
        };
        let Some(client) = client else {
            return crate::fixture::sample::ticker(market).map(|(last, delta)| (last, Some(delta)));
        };
        let snapshot = client.snapshot_versioned()?;
        let last = snapshot
            .markets()
            .price(market)
            .map(|p| p.p_last)
            .filter(|p| p.is_finite() && *p > 0.0)?;
        Some((last, snapshot.markets().delta_state(market)))
    }

    /// Return the market-wide context for a chart caption: background deltas and funding.
    ///
    /// The background deltas belong to the catalog provider, while funding follows the market's
    /// quote-group provider, so a cross-currency pane still shares its core's background context.
    /// Funding is per market and is reported only where the venue charges it — a spot market
    /// returns `None` for both halves rather than a confident zero, which would read as "funding
    /// is free here".
    ///
    /// Args:
    ///     core: Consumer core whose provider is asked.
    ///     market: Data-key market name.
    ///
    /// Returns:
    ///     The context, or `None` when the provider, snapshot, or market is unavailable.
    pub fn market_context(&self, core: CoreId, market: &str) -> Option<MarketContextReadout> {
        let (client, catalog_client) = {
            let inner = self.inner.read().expect("market source poisoned");
            let provider = inner.market_provider(core, market)?;
            let client = inner
                .clients
                .get(&provider)
                .and_then(SharedMoonClient::get)?;
            let catalog_client = inner
                .core_provider
                .get(&core)
                .and_then(|provider| inner.clients.get(provider))
                .and_then(SharedMoonClient::get);
            (client, catalog_client)
        };
        let snapshot = client.snapshot_versioned()?;
        let markets = snapshot.markets();
        let globals = catalog_client
            .and_then(|client| client.snapshot_versioned())
            .map(|snapshot| snapshot.markets().global_deltas())?;
        let price = markets.price(market);
        // Both halves of the funding reading go through one shared function; see
        // `super::funding_from_wire` for why each of them is not the obvious conversion.
        let (funding_pct, funding_at_ms) = price
            .map(|p| {
                super::funding_from_wire(
                    p.funding_rate,
                    p.funding_time().unix_millis(),
                    crate::util::time::local_utc_offset_ms(),
                )
            })
            .unwrap_or((None, None));
        Some(MarketContextReadout {
            exchange_1h_pct: globals.exchange_1h_delta,
            exchange_24h_pct: globals.exchange_24h_delta,
            btc_1h_pct: globals.btc_1h_delta,
            btc_24h_pct: globals.btc_24h_delta,
            btc_72h_pct: globals.btc_72h_delta,
            funding_pct: funding_at_ms.and(funding_pct),
            funding_at_ms,
        })
    }

    /// Return the per-market figures a chart caption can print, beyond price and context.
    ///
    /// TWO snapshots, because the value spans two subjects. The market half — quotes, the venue's
    /// caps, its tags — comes from the deduplicated PROVIDER, since `BTCUSDT@Binance` quotes the
    /// same for every core on that exchange. The position half comes from the CONSUMER core, since
    /// what is open is an account fact and differs between two cores watching one market. A caller
    /// that read them separately could pair one core's position with another's price; here it
    /// cannot.
    ///
    /// Everything is `Option` and absence is a real answer: a spot market has no mark price, an
    /// unlevered account no leverage, and a caption prints nothing rather than a confident zero.
    ///
    /// Args:
    ///     core: Consumer core the pane belongs to.
    ///     market: Data-key market name.
    ///
    /// Returns:
    ///     The figures, or `None` when neither half has a snapshot yet.
    pub fn market_figures(
        &self,
        core: CoreId,
        market: &str,
        want_session: bool,
    ) -> Option<MarketFiguresReadout> {
        let mut out = MarketFiguresReadout::default();
        let provider_snapshot = self
            .provider_of_market(core, market)
            .and_then(|provider| self.core_client(provider))
            .and_then(|client| client.snapshot_versioned());
        let mut any = false;
        if let Some(snapshot) = provider_snapshot.as_ref() {
            let markets = snapshot.markets();
            if let Some(handle) = markets.get(market) {
                any = true;
                out.tags = CoinTag::from_bits(markets.tags(market).bits());
                handle.with(|m| {
                    out.bid = positive(m.price.bid);
                    out.ask = positive(m.price.ask);
                    // `mark_price_found` is the venue's own answer to "does this market have one",
                    // and it is the only one that separates a spot market from a futures market
                    // whose first mark has not arrived.
                    out.mark = m
                        .price
                        .mark_price_found
                        .then_some(m.price.mark_price)
                        .and_then(positive);
                    out.price_step = positive(m.price.chart_price_step);
                    out.vol_24h = positive(m.volume);
                    out.max_leverage = (m.max_leverage > 0).then_some(m.max_leverage);
                    out.max_order = max_order_notional(
                        &m.base_currency,
                        m.max_notional(),
                        m.max_qty(),
                        m.price.ask,
                        m.contract_size(),
                    );
                });
            }
        }
        let core_snapshot = self
            .core_client(core)
            .and_then(|client| client.snapshot_versioned());
        if let Some(snapshot) = core_snapshot.as_ref() {
            if let Some(handle) = snapshot.markets().get(market) {
                any = true;
                let pos = handle.balance_position();
                // A flat market reports a zero size, and that is NOT the same as "no position
                // arrived": the liquidation price is only meaningful while something is open, so it
                // is withheld together with it rather than printed as a zero.
                //
                // The entry price this helper also resolves has no reader: the core sets it only
                // behind a flag of its own and left it at zero in every one of 56 060 diagnostic
                // samples across 21 cores, so the caption that stated it was retired. The helper
                // keeps returning it — it is what makes the withholding rule testable in one place.
                let (size, _entry, liq) = position_of(&pos);
                out.pos_size = size;
                out.liq_price = size.and(positive(liq));
                out.leverage_x = (pos.leverage_x > 0).then_some(pos.leverage_x);
                out.isolated = pos
                    .position_type
                    .is_known()
                    .then(|| pos.position_type.is_isolated());
                out.base_currency = snapshot.server_info().base_currency_name.clone();
                // Reported whenever it is a number at all; whether a ZERO is worth printing is the
                // caption's call, not this readout's. It is not the "traded to break even" it looks
                // like: the core leaves this counter at zero on part of its venues.
                out.core_pnl = pos.total_profit().is_finite().then(|| pos.total_profit());
                // The core's Session counter, valued in USDT through the shared rule, and gated on
                // a caption actually asking for it: on a modern core EVERY market carries a value —
                // the snapshot states zero for the ones it omits — so the value's own presence
                // gates nothing, and a chart drawing only a Bid would still pay `base_rate`'s
                // catalogue walk per pane on every revision.
                out.session = want_session
                    .then(|| session_usdt(snapshot, &handle))
                    .flatten();
                out.coin_balance = pos.asset_balance.is_finite().then_some(pos.asset_balance);
                // `channels.markets` prints what the core actually stated for this market, which is
                // the one thing a screenshot cannot show: a caption printing nothing looks the same
                // whether the balance row never arrived, arrived with a zero profit, or arrived
                // fine and the base currency could not be valued. Throttled per core+market on the
                // shared market-trace floor, because this sits on a per-pane revision path.
                //
                // `leverage_x` is the tell for the first case: the core sets it to 1 when it resets
                // a market it did not state, so `lev=1` beside an all-zero row means no balance row
                // for this market rather than a flat one.
                if super::market_diag_enabled()
                    && super::market_diag_due(
                        format!("figures:{core:?}:{market}"),
                        super::market_diag_floor(),
                    )
                {
                    super::market_diag(format!(
                        "figures core={core:?} market={market} tp_b={} tp_l={} tp_s={} total={} \
                         session={:?} base_ccy={:?} rate={} pos_size={} lev={}",
                        pos.total_profit_b,
                        pos.total_profit_l,
                        pos.total_profit_s,
                        pos.total_profit(),
                        handle.session_profit(),
                        snapshot.server_info().base_currency_name,
                        crate::feed::assets::base_rate(
                            snapshot.markets(),
                            snapshot
                                .server_info()
                                .base_currency_name
                                .as_deref()
                                .unwrap_or_default()
                        ),
                        pos.pos_size,
                        pos.leverage_x,
                    ));
                }
            }
        }
        any.then_some(out)
    }

    /// Return every account identity one core stated, for `venue::merge_key` to pick from per brand.
    ///
    /// Args:
    ///     core: Core whose `AuthCheck` response is read. Its OWN, not its market provider's: the
    ///         account is the core's identity, never its data source's.
    ///
    /// Returns:
    ///     The identity, or `None` before `AuthCheck` arrived or when the core stated none.
    pub fn account_identity(&self, core: CoreId) -> Option<AccountIdentity> {
        self.core_client(core)
            .and_then(|c| c.snapshot_versioned())
            .and_then(|snapshot| account_identity_of(&snapshot))
    }

    /// Return the Hyperliquid deployer names one core knows, indexed by deployer index.
    ///
    /// The same list the arbitrage quotes are named from, read WITHOUT a market — the settings
    /// window has a roster but no coin, and a window that numbered the deployers while the chart
    /// beside it named them would be two answers to one question.
    ///
    /// Args:
    ///     core: Core whose `AuthCheck` response is read. Its OWN, not its market provider's: the
    ///         deployer list is part of a core's identity, and a Binance provider knows none.
    ///
    /// Returns:
    ///     Names by index, empty when the core sent no list.
    pub fn arb_dex_names(&self, core: CoreId) -> Vec<String> {
        let own = self
            .core_client(core)
            .and_then(|c| c.snapshot_versioned())
            .map(|snapshot| dex_names_of(&snapshot))
            .unwrap_or_default();
        if !own.is_empty() {
            return own;
        }
        // The list is Hyperliquid's, and a core connected elsewhere sends none — but the arbitrage
        // slots it reports still carry deployer codes, and a terminal watching several cores
        // usually has a Hyperliquid one among them. Any core's list names the same deployers,
        // because the index comes from the same protocol.
        self.any_dex_names()
    }

    /// The first non-empty deployer list any connected core knows, by ASCENDING core id.
    ///
    /// The order is the point: cores live in a `HashMap`, and taking whichever one iteration
    /// happened to reach first would let the settings window and the chart behind it spell the same
    /// deployer differently — and differently again on the next open.
    pub fn any_dex_names(&self) -> Vec<String> {
        let clients: Vec<_> = {
            let inner = self.inner.read().expect("market source poisoned");
            let mut cores: Vec<CoreId> = inner.clients.keys().copied().collect();
            cores.sort_unstable();
            cores
                .into_iter()
                .filter_map(|core| inner.clients.get(&core).and_then(SharedMoonClient::get))
                .collect()
        };
        clients
            .into_iter()
            .filter_map(|client| client.snapshot_versioned())
            .map(|snapshot| dex_names_of(&snapshot))
            .find(|names| !names.is_empty())
            .unwrap_or_default()
    }

    /// Return every arbitrage price known for the coin on this market, newest first by venue order.
    ///
    /// The prices are the COIN's, not the core's: Moonbot's server sends one arbitrage stream and a
    /// core merely files it, so a terminal with arbitrage configured on a single core prints the
    /// column on every chart it has. The spread is restated against the CHARTED market's own price,
    /// the chart's own venue is left out of its own column, and a quote older than the book's
    /// staleness bound is dropped rather than compared against a live price it no longer belongs
    /// with. All of it lives in [`super::arb`], which also explains why coverage is the union of the
    /// donors' market universes.
    ///
    /// Args:
    ///     core: Consumer core whose pane is being captioned.
    ///     market: Data-key market name on that core.
    ///
    /// Returns:
    ///     `None` if the quote conversion rate is unavailable. Empty if no core has
    ///     arbitrage configured, none of them trades it, or every quote for it has gone stale.
    pub fn market_arb(&self, core: CoreId, market: &str) -> Option<Vec<ArbQuote>> {
        self.arb_quotes(core, market)
    }

    /// Return the retained-history MOVEMENT for every window a caption may ask for.
    ///
    /// Separate from [`Self::market_figures`] because it costs more: the derived snapshot walks the
    /// retained trade buckets and the 5-minute candle ring, while the figures above are field reads
    /// off a market object. Splitting them lets a chart that prints only a spread pay for only a
    /// spread.
    ///
    /// The delta is the COMBINED range magnitude — the same figure the Screener's columns show, so
    /// a coin cannot read as moving 3% on the chart and 5% in the table. Traded AMOUNTS are not
    /// here; see [`Self::market_volume_span`] and [`WindowFigures`] for why they all come from one
    /// place instead.
    ///
    /// Args:
    ///     core: Consumer core whose provider owns the history.
    ///     market: Data-key market name.
    ///
    /// Returns:
    ///     The windows, or `None` when the provider, its client, or its snapshot is unavailable.
    pub fn market_windows(&self, core: CoreId, market: &str) -> Option<MarketWindowsReadout> {
        let provider = self.provider_of_market(core, market)?;
        let snapshot = self.core_client(provider)?.snapshot_versioned()?;
        let derived = snapshot.market_history_derived_snapshot_now(market)?;
        let deltas = derived.deltas;
        let trades = derived.trade_volumes;
        let mut out = MarketWindowsReadout::default();
        // Ordered exactly like `LabelWindow::ALL`, which is what the caption indexes by.
        //
        // Three minutes has no delta of its own in the derived snapshot — the core's own windows
        // skip it — so it is the rolling trade buckets' own range, which is the same figure by
        // another route: highest over lowest, as a percentage.
        //
        // Floored at the MINUTE's, because the minute is inside it: a three-minute range cannot be
        // narrower than the one-minute range it contains, and the derived minute is a combination
        // of three sources while this is a single one. Without the floor a coin that moved on a
        // source the trade buckets do not see printed `Δ3м` blank beside a live `Δ1м`.
        let rows: [f64; crate::config::LABEL_WINDOW_COUNT] = [
            deltas.one_minute,
            trades
                .three_minutes
                .price_delta_percent()
                .max(deltas.one_minute),
            deltas.five_minutes,
            deltas.fifteen_minutes,
            deltas.thirty_minutes,
            deltas.one_hour,
            deltas.two_hours,
            deltas.three_hours,
            deltas.twenty_four_hours,
            deltas.seventy_two_hours,
        ];
        for (slot, delta) in out.windows.iter_mut().zip(rows) {
            slot.delta_pct = positive(delta);
        }
        Some(out)
    }

    /// Return one market's exchange-imposed trading limits for a consumer core.
    ///
    /// Shaped after [`MarketDataSource::price_step`]: resolve the consumer core's provider, take
    /// its client, then read a SINGLE market out of the snapshot. This is the cheap counterpart to
    /// `screener_rows`, which builds a row for every market on the exchange and does retained
    /// history work per row — far too heavy for a control that renders every frame.
    ///
    /// `max_order` goes through the shared [`max_order_notional`] rule rather than repeating it,
    /// so the Screener's `Max.Order` column and the trading toolbar cannot disagree about one
    /// coin's per-order cap. The toolbar's `MAX` weighs it against `position_cap` and may show
    /// the lower position cap instead (#1067).
    ///
    /// TWO snapshots, for the same reason as [`Self::market_figures`]: the order cap and the
    /// maximum leverage are venue facts and come from the deduplicated PROVIDER, while the
    /// position cap is an ACCOUNT fact — the core's `bn_max_value`, refreshed from that core's own
    /// balance rows and tied to that account's current leverage. Reading it from the provider
    /// printed one account's cap beside another account's leverage: on 2026-11-08 every Binance
    /// futures core showed the provider's 480 000 000 (at x5) while F1–F6, at x7–x10, were
    /// capped at 230 000 000, and a leverage change on a consumer core never moved the figure.
    ///
    /// Args:
    ///     core: Consumer core whose provider owns the market data and whose account owns the
    ///         position cap.
    ///     market: Canonical market name from `MarketHandle::name()`.
    ///
    /// Returns:
    ///     The market's limits, or `None` when the provider, its client, the snapshot, or the
    ///     market itself has not arrived yet. That is NOT the same as the exchange stating no
    ///     limit, which is carried inside the value — see [`MarketLimits`]. The position cap is
    ///     `None` while the consumer core's own snapshot lacks the market; it is never borrowed
    ///     from the provider.
    pub fn market_limits(&self, core: CoreId, market: &str) -> Option<MarketLimits> {
        let client = {
            let inner = self.inner.read().expect("market source poisoned");
            let provider = inner.order_rule_provider(core)?;
            inner
                .clients
                .get(&provider)
                .and_then(SharedMoonClient::get)?
        };
        let snapshot = client.snapshot_versioned()?;
        let handle = snapshot.markets().get(market)?;
        // The unit and the ask come from the PROVIDER's record, beside the order cap they also
        // convert: they are venue facts, and the consumer's snapshot contributes only its own
        // account's cap below.
        let (mut limits, unit, ask) = handle.with(|m| {
            (
                MarketLimits {
                    max_order: max_order_notional(
                        &m.base_currency,
                        m.max_notional(),
                        m.max_qty(),
                        m.price.ask,
                        m.contract_size(),
                    ),
                    max_leverage: m.max_leverage,
                    position_cap: None,
                },
                market_quantity_unit(&m.base_currency, m.contract_size()),
                m.price.ask,
            )
        });
        if let Some(core_snapshot) = self
            .core_client(core)
            .and_then(|client| client.snapshot_versioned())
        {
            if let Some(handle) = core_snapshot.markets().get(market) {
                // In quote currency on every market, so the toolbar can compare it with
                // `max_order` and the popup prints it under the same unit.
                limits.position_cap = handle.with(|m| position_cap_quote(m.max_value(), unit, ask));
            }
        }
        Some(limits)
    }

    /// The market's contract terms as the core reports them: `(quote currency, contract size,
    /// quantity step)`.
    ///
    /// For stored prints, which a contract route counts in contracts — see
    /// `trade_replay::venue_caps::tick_value`. The first two are what `order_size_rules` reads
    /// below, handed out raw because that rule draws its own line between inverse and linear.
    ///
    /// Args:
    ///     core: Consumer core whose provider owns the market data.
    ///     market: Canonical market name from `MarketHandle::name()`.
    ///
    /// Returns:
    ///     The figures, or `None` while the market has not arrived.
    pub fn market_contract_terms(&self, core: CoreId, market: &str) -> Option<(String, f64, f64)> {
        let client = {
            let inner = self.inner.read().expect("market source poisoned");
            let provider = inner.order_rule_provider(core)?;
            inner
                .clients
                .get(&provider)
                .and_then(SharedMoonClient::get)?
        };
        let snapshot = client.snapshot_versioned()?;
        let handle = snapshot.markets().get(market)?;
        Some(handle.with(|m| (m.base_currency.clone(), m.contract_size(), m.step_size())))
    }

    /// What the market's quantities count, coins or contracts, by the one rule every reader shares
    /// ([`market_quantity_unit`]).
    ///
    /// For a reader outside this crate that turns a converted coin quantity back into money — the
    /// chart's take-profit caption, whose USD figure on a coin-margined contract is the contracts'
    /// fixed value and not the coins times the take.
    ///
    /// Args:
    ///     core: Consumer core whose provider owns the market data.
    ///     market: Canonical market name from `MarketHandle::name()`.
    ///
    /// Returns:
    ///     The unit, or `None` while the market has not arrived or reports neither figure.
    pub fn market_quantity_unit(
        &self,
        core: CoreId,
        market: &str,
    ) -> Option<super::MarketQuantityUnit> {
        let (quote, contract_size, _) = self.market_contract_terms(core, market)?;
        market_quantity_unit(&quote, contract_size)
    }

    /// What a manual order on `market` must satisfy: its quantity unit, and the smallest order the
    /// exchange accepts, in money — see `min_order_floor`, which derives that floor for both units.
    ///
    /// `None` means NOT KNOWN: the provider, its client, the snapshot or the market itself has not
    /// arrived, or the market reports neither a quote nor a contract value. It never means
    /// "linear" — that answer is `MarketQuantityUnit::Coins`. A caller sizing a real order must
    /// REFUSE on `None` rather than assume either unit: assuming coins on a coin-margined market
    /// sends the USD figure as a contract count, which is the 100x order this rule exists to
    /// prevent.
    ///
    /// Args:
    ///     core: Consumer core whose provider owns the market data.
    ///     market: Canonical market name from `MarketHandle::name()`.
    ///
    /// Returns:
    ///     The market's order-size rules, or `None` while its figures have not arrived.
    pub fn order_size_rules(&self, core: CoreId, market: &str) -> Option<OrderSizeRules> {
        let client = {
            let inner = self.inner.read().expect("market source poisoned");
            let provider = inner.order_rule_provider(core)?;
            #[cfg(feature = "test-support")]
            if let Some((_, rules)) = inner.seeded.get(&provider).and_then(|m| m.get(market)) {
                return Some(*rules);
            }
            inner
                .clients
                .get(&provider)
                .and_then(SharedMoonClient::get)?
        };
        let snapshot = client.snapshot_versioned()?;
        let handle = snapshot.markets().get(market)?;
        let (quote, contract_size, min_qty, min_lot_value, settlement) = handle.with(|m| {
            (
                m.base_currency.clone(),
                m.contract_size(),
                m.min_qty(),
                m.price.min_lot_size,
                m.futures_type.name(),
            )
        });
        let unit = super::market_quantity_unit(&quote, contract_size)?;
        // The rate is asked for ONLY on a linear market, because only that market's floor is a
        // converted lot value; a contract's floor is a count times a contract's own quote-currency
        // value. That keeps a second lock off the coin-margined path entirely.
        //
        // `quote_usd_rate` rather than `currency_usd_rate`: the latter answers `None` for an empty
        // currency, which is exactly how an HL/HIP-3 perpetual names its USDC quote, and a `None`
        // there silently switches the floor off for that whole venue. When it is taken, its lock is
        // sequential to the market read above rather than nested — that guard is long dropped — and
        // on every USD-stable quote it short-circuits before taking one at all.
        let quote_rate = matches!(unit, super::MarketQuantityUnit::Coins)
            .then(|| self.quote_usd_rate(core, market))
            .flatten();
        let min_order_usd = super::min_order_floor(unit, min_qty, min_lot_value, quote_rate);
        // Printed because the figures this decision rests on are otherwise invisible from the
        // outside, and getting it wrong sizes a REAL order. The lot value beside the floor
        // distinguishes a missing price tick (zero lot value) from a
        // quote this core cannot price (a lot value with no floor beside it). Called once per
        // order, never per frame.
        log::info!(
            "{} market {market} order size rules: {unit:?} min_qty={min_qty} min_order_usd={min_order_usd:?} (quote={quote:?}, contract_size={contract_size}, min_lot_value={min_lot_value}, futures_type={settlement})",
            crate::feed::core_label(core)
        );
        Some(OrderSizeRules {
            unit,
            min_order_usd,
        })
    }

    /// Capture a card's provider identity and clock without reading history or waiting on disk.
    ///
    /// The returned request must be built on a background executor. Capturing the immutable
    /// client snapshot here prevents a later provider election from changing the card's venue.
    pub fn prepare_detect_snapshot(
        &self,
        core: CoreId,
        market: &str,
        bars: usize,
    ) -> super::DetectSnapshotRequest {
        let now_ms = crate::util::time::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64);
        let address = {
            let inner = self.inner.read().expect("market source poisoned");
            inner.market_provider(core, market).and_then(|provider| {
                inner
                    .clients
                    .get(&provider)
                    .and_then(SharedMoonClient::get)
                    .map(|client| {
                        let exchange_key = inner
                            .provider_exchange
                            .get(&provider)
                            .map(|e| format!("{}:{:08x}", e.code, e.dex));
                        (client, inner.kline_cache.clone(), exchange_key)
                    })
            })
        };
        let (snapshot, kline_cache, exchange_key) = match address {
            Some((client, cache, exchange)) => (client.snapshot_versioned(), cache, exchange),
            None => (None, None, None),
        };
        super::DetectSnapshotRequest {
            snapshot,
            kline_cache,
            exchange_key,
            market: market.to_string(),
            bars,
            now_ms,
        }
    }

    /// Write one core's catalog spellings for the coins the naming channel follows.
    ///
    /// Reads the core's OWN snapshot rather than its provider's: the question is how THIS core
    /// spells a coin, and under deduplication two cores of one exchange share a provider while
    /// their catalogs are what the terminal reads names from.
    ///
    /// Costs one atomic load when the channel is off and a set lookup once the core has been
    /// written, so it can sit on the reconciliation tick without scanning a market universe
    /// several times a second — see [`crate::coin_naming`].
    ///
    /// Args:
    ///     core: Core whose catalog is being read.
    ///     core_name: Server name as the user sees it.
    ///     venue: Exchange caption, for reading the table without resolving core ids.
    pub fn dump_coin_naming(&self, core: CoreId, core_name: &str, venue: &str) {
        let Some(queries) = crate::coin_naming::queries_for(core) else {
            return;
        };
        // No snapshot is not "this core does not have the coin": the catalog arrives after the
        // connection, so the sweep has to come back for it.
        let Some(snapshot) = self
            .core_client(core)
            .and_then(|client| client.snapshot_versioned())
        else {
            return;
        };
        // Nor is an EMPTY catalog: a snapshot is published before its market list arrives, and a
        // search over nothing finds nothing — which the writer below takes for "this core does not
        // list the coin" and marks the core finished for good. With the channel on from the first
        // frame that silently dropped every core whose snapshot beat its catalog.
        if snapshot.markets().market_count() == 0 {
            return;
        }
        // Copied out of the market lock before anything is written: the channel appends to a file,
        // and doing that with a market held would put disk I/O inside a lock the feed threads take.
        let mut rows: Vec<crate::coin_naming::CatalogNaming> = Vec::new();
        for query in &queries {
            for handle in snapshot
                .markets()
                .search(query, crate::coin_naming::MARKETS_PER_CORE)
            {
                let key = handle.name().to_string();
                if rows.iter().any(|row| row.key == key) {
                    continue;
                }
                rows.push(handle.with(|m| crate::coin_naming::CatalogNaming {
                    key: key.clone(),
                    // A DIFFERENT field from the key above, which is `bn_market_name`. On a
                    // multiplier coin these two are exactly where the disagreement can show, so
                    // both are printed.
                    name: m.market_name.clone(),
                    classic: m.market_name_mb_classic.clone(),
                    currency: m.market_currency.clone(),
                    canonic: m.market_currency_canonic.clone(),
                    long: m.market_currency_long.clone(),
                    base: m.base_currency.clone(),
                    leading1000: m.leading1000.clone(),
                    k1000: m.k1000,
                }));
            }
        }
        crate::coin_naming::record_core(core, core_name, venue, &rows, true);
    }

    /// Search one core's markets and label every hit, for a caller that filters by identity.
    ///
    /// The pairing is the shape [`super::pick_market_for_identity`] takes, and it exists as one
    /// function because three callers build it — the arbitrage book, the comparison tab and the
    /// arbitrage row's click — and a caller that zipped the two lists in a different order would
    /// label markets with each other's names.
    ///
    /// Args:
    ///     core: Core whose universe is searched.
    ///     query: Text to search for; the coin's identity, for the callers here.
    ///     limit: Most markets to take from this core.
    ///
    /// Returns:
    ///     `(market name, label)` pairs, parallel and in the search's own ranking.
    pub fn labelled_search(
        &self,
        core: CoreId,
        query: &str,
        limit: usize,
    ) -> Vec<(String, MarketLabel)> {
        let names = self.search_markets(core, query, limit);
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        names
            .iter()
            .cloned()
            .zip(self.market_labels(core, &refs))
            .collect()
    }

    /// Search the provider's market universe for a terminal coin-search box.
    ///
    /// Returns canonical market names (e.g. `"BTCUSDT"`) ranked by MoonProto's
    /// built-in search (exact → prefix → contains). Empty when the core has no
    /// provider/client/snapshot yet or the query is blank, except on a synthetic core
    /// in a fixture run, which answers from `fixture::sample`. The terminal pairs
    /// each name with the core's server name for the `"BTC - Bybit1"` display.
    pub fn search_markets(&self, core: CoreId, query: &str, limit: usize) -> Vec<String> {
        let client = {
            let inner = self.inner.read().expect("market source poisoned");
            let Some(provider) = inner.core_provider.get(&core).copied() else {
                return Vec::new();
            };
            match inner.clients.get(&provider).and_then(SharedMoonClient::get) {
                Some(client) => client,
                None => return crate::fixture::sample::search(query, limit),
            }
        };
        let Some(snapshot) = client.snapshot_versioned() else {
            return Vec::new();
        };
        snapshot
            .markets()
            .search(query, limit)
            .into_iter()
            .map(|handle| handle.name().to_string())
            .collect()
    }

    /// The market names `core`'s OWN catalog lists, whoever its provider is.
    ///
    /// Returns:
    ///     The names; `None` while the core has no client, snapshot or listed market yet — a list
    ///     still arriving must not read as a core that holds nothing.
    pub(crate) fn catalog_names(
        &self,
        core: CoreId,
    ) -> Option<std::collections::HashSet<Box<str>>> {
        let snapshot = self.core_client(core)?.snapshot_versioned()?;
        listed_names(snapshot.markets())
    }

    /// A live provider catalog can be ready even when none of its coins are tradable here.
    pub(crate) fn provider_catalog(&self, core: CoreId) -> Option<moonproto::MoonClientSnapshot> {
        let client = {
            let inner = self.inner.read().expect("market source poisoned");
            let provider = inner.core_provider.get(&core).copied()?;
            inner
                .clients
                .get(&provider)
                .and_then(SharedMoonClient::get)?
        };
        let snapshot = client.snapshot_versioned()?;
        (snapshot.markets().market_count() != 0).then_some(snapshot)
    }

    /// The coins `core` can trade right now: one list token per market of its provider's catalog
    /// that the exchange reports as trading and that is quoted in the core's own currency.
    ///
    /// The token is the market's `market_currency` — what a strategy's `CoinsWhiteList` /
    /// `CoinsBlackList` names (see [`MarketLabel::coin`]) — so a caller compares it with list
    /// entries through [`crate::symbol::coin_match_key`]. The quote filter keeps a USDT core from
    /// counting the USDC twins of its markets as coins of its own; while the core has not stated
    /// its quote yet, every trading market counts.
    ///
    /// Returns:
    ///     The tokens, sorted and deduplicated; `None` while the core has no provider, client or
    ///     market list yet — "unknown", which a caller must not read as "nothing trades".
    pub fn tradable_coins(&self, core: CoreId) -> Option<Vec<String>> {
        let snapshot = self.provider_catalog(core)?;
        let quote = self.traded_quote(core);
        let mut coins: Vec<String> = snapshot
            .markets()
            .iter()
            .filter_map(|handle| {
                handle.with(|m| {
                    let quoted = quote
                        .as_deref()
                        .is_none_or(|q| m.base_currency.eq_ignore_ascii_case(q));
                    (m.status_trading && quoted && !m.market_currency.is_empty())
                        .then(|| m.market_currency.clone())
                })
            })
            .collect();
        coins.sort_unstable();
        coins.dedup();
        Some(coins)
    }

    /// The `depth` best levels of each side of the book stored for `core`'s `market`, best first,
    /// and when it last changed (true-UTC milliseconds).
    ///
    /// The same book the terminal's chart draws — the one its order-book subscription keeps —
    /// read out for a host that shows it elsewhere (the Mini App's chart). `None` while no book is
    /// stored: the market is not served with one, or its first snapshot has not come.
    pub fn orderbook_top(
        &self,
        core: CoreId,
        market: &str,
        depth: usize,
    ) -> Option<(crate::feed::OrderBook, i64)> {
        let (provider, store) = {
            let inner = self.inner.read().expect("market source poisoned");
            (inner.market_provider(core, market), inner.store.clone())
        };
        let store = store.read().expect("market store poisoned");
        let view = store.view(provider?, market)?;
        if view.book.is_empty() {
            return None;
        }
        let mut points = Vec::new();
        view.book
            .collect_visible_depth(f32::MIN, f32::MAX, &mut points);
        let side = |asks: bool| -> Vec<crate::feed::Level> {
            points
                .iter()
                .filter(|point| point.is_ask == asks)
                .take(depth)
                .map(|point| crate::feed::Level {
                    price: point.price,
                    qty: point.qty,
                })
                .collect()
        };
        Some((
            crate::feed::OrderBook {
                bids: side(false),
                asks: side(true),
            },
            view.book_at_ms,
        ))
    }

    /// Read the book stored under the market's current provider without holding the source lock.
    pub fn with_orderbook_view<R>(
        &self,
        core: CoreId,
        market: &str,
        f: impl FnOnce(Option<(&OrderBookModel, u64)>) -> R,
    ) -> R {
        self.with_timed_orderbook_view(core, market, |view| {
            f(view.map(|(book, revision, _)| (book, revision)))
        })
    }

    /// Read the routed book, its revision and the UTC millisecond timestamp of its last update
    /// under one store guard. Zero means no depth snapshot has arrived for this view.
    pub fn with_timed_orderbook_view<R>(
        &self,
        core: CoreId,
        market: &str,
        f: impl FnOnce(Option<(&OrderBookModel, u64, i64)>) -> R,
    ) -> R {
        let (provider, store) = {
            let inner = self.inner.read().expect("market source poisoned");
            (inner.market_provider(core, market), inner.store.clone())
        };
        let store = store.read().expect("market store poisoned");
        f(provider
            .and_then(|p| store.view(p, market))
            .map(|view| (&view.book, view.book_rev, view.book_at_ms)))
    }
}

impl super::DetectSnapshotRequest {
    /// Assemble the frozen chart and price changes; may wait on the cache, so never call on GPUI.
    pub fn build(self) -> DetectSnapshot {
        let t0 = std::time::Instant::now();
        let Self {
            snapshot,
            kline_cache,
            exchange_key,
            market,
            bars,
            now_ms,
        } = self;
        let Some(snapshot) = snapshot else {
            return DetectSnapshot::default();
        };
        let market = market.as_str();
        let mut out = DetectSnapshot::default();
        // Read the venue and the connection type from the identity BaseCheck supplied. The venue
        // comes from the platform CODE, as everywhere else; the reported name rides along only for
        // an ordinal this build cannot name, and the type mask is a separate axis — it states which
        // wallets the connection can trade, which is not the same question as which venue it is.
        let info = snapshot.server_info();
        out.venue = info
            .exchange_code
            .map(|code| {
                crate::venue::CoreVenue::identify(
                    code.stable_id(),
                    info.dex_name.as_deref().unwrap_or_default(),
                    info.exchange_name.as_deref(),
                )
            })
            .filter(crate::venue::CoreVenue::is_nameable);
        out.exchange_kind = exchange_kind_label(info);
        // The two volumes are the Screener's own `Vol.` and `H.vol` figures, read from the same
        // sources it reads: the market list's 24-hour turnover and the retained 5-minute candles'
        // last hour, open candle included. Neither waits on history, so `vol_24h` is present even
        // when the chart below stays empty.
        if let Some(handle) = snapshot.markets().get(market) {
            out.vol_24h = handle.with(|m| m.volume);
        }
        if let Some(derived) = snapshot.market_history_derived_snapshot_now(market) {
            out.vol_1h = derived.candle_volumes.one_hour;
        }

        let tf_ms: i64 = 300_000; // 5 minutes
        // Candle mode takes its latest `bars` buckets, roughly two hours, from a 24-hour window;
        // line mode uses every close in that window. `line_cap` is the maximum number of 5-minute
        // buckets in 24 hours: 288.
        let from_ms = now_ms - 24 * 3_600_000;
        let line_cap = (24 * 3_600_000 / tf_ms) as usize;

        // Build 5-minute candle buckets keyed by `t_open`, floored to the timeframe so sources
        // align. Base 1 is the core's retained 5-minute startup snapshot, which supplies depth;
        // base 2 is the local kline cache with real OHLC and overrides the snapshot; the trade ring
        // is the live tail and overrides recent buckets. Insertion order defines freshness priority:
        // snapshot < cache < ring. The snapshot used to be only an empty-data fallback, so the ring
        // always supplied a few bars and caused the snapshot's depth to be ignored.
        let mut buckets: std::collections::BTreeMap<i64, (f32, f32, f32, f32)> =
            std::collections::BTreeMap::new();
        let bucket_key = |t_ms: i64| (t_ms.max(0) / tf_ms) * tf_ms;
        let mut snap5_n = 0usize;
        let mut cache_n = 0usize;

        if let Some(readers) = snapshot.market_history_readers(market) {
            // Base 1 is the core's 5-minute snapshot. It carries only high and low, represented as
            // open == high and close == low, so the body spans the range. Rows are stamped at the
            // end of the period; shift them back one timeframe to align their open with the cache.
            // As in the chart, normalize_ohlc and orient_range_rows orient these range-only candles
            // by the average-price trend. Otherwise body-only rendering would color the entire
            // history in one direction because close < open.
            if let Some(candles) = readers.candles_5m {
                let mut snap: Vec<ChartCandle> = Vec::new();
                candles.with_last(line_cap, |view| {
                    view.for_each(|c| {
                        let (o, h, l, cl) = crate::market::candles::normalize_ohlc(
                            c.open(),
                            c.high(),
                            c.low(),
                            c.close(),
                        );
                        if h.is_finite() && l.is_finite() && h > 0.0 {
                            snap.push(ChartCandle {
                                t_open_ms: (c.time().unix_millis() - tf_ms) as f64,
                                open: o,
                                high: h,
                                low: l,
                                close: cl,
                                volume: 0.0,
                                quote_volume: 0.0,
                            });
                        }
                    });
                });
                crate::market::candles::orient_range_rows(&mut snap);
                for c in &snap {
                    buckets.insert(
                        bucket_key(c.t_open_ms as i64),
                        (c.open, c.high, c.low, c.close),
                    );
                }
                snap5_n = buckets.len();
            }
            // Base 2 is the kline cache: real OHLC from prior minutes and sessions at kind_min 5.
            if let (Some(cache), Some(ex)) = (kline_cache.as_ref(), exchange_key.as_ref()) {
                for c in cache
                    .read_range(ex, market, 5, from_ms, now_ms)
                    .unwrap_or_default()
                {
                    if c.high.is_finite() && c.low.is_finite() && c.high > 0.0 {
                        buckets.insert(
                            bucket_key(c.t_open_ms as i64),
                            (c.open, c.high, c.low, c.close),
                        );
                    }
                }
            }
            cache_n = buckets.len();
            // Aggregate the provider trade-ring tail into 5-minute candles that override recent
            // buckets.
            if let Some(reader) = readers.futures_trades.or(readers.spot_trades) {
                // Keep the ring's exact time predicate, including late resends, without
                // reserving capacity for prints outside the thumbnail's 24-hour window.
                let cursor =
                    reader.cursor_at_or_after_time(moonproto::MoonTime::from_unix_millis(from_ms));
                let rows = reader.with_from_cursor(cursor, usize::MAX, |view| {
                    let (first, second) = view.as_slices();
                    detect_trade_rows(first.iter().chain(second.iter()), from_ms, now_ms)
                });
                let mut ticks = Vec::new();
                rows_to_ticks(&rows, &mut ticks);
                let mut candles = Vec::new();
                crate::market::candles::aggregate_trades(&ticks, tf_ms, &mut candles);
                for c in &candles {
                    if c.high.is_finite() && c.low.is_finite() && c.high > 0.0 {
                        buckets.insert(
                            bucket_key(c.t_open_ms as i64),
                            (c.open, c.high, c.low, c.close),
                        );
                    }
                }
            }
        }

        // With the detect channel on, report actual bucket structure: candle count, total span, maximum
        // time gap, and price range. Index-based rendering hides time gaps, but they reveal sparse
        // data; a price outlier explains flattening. This avoids guessing about discontinuities.
        if crate::detect_diag::enabled() {
            let keys: Vec<i64> = buckets.keys().copied().collect();
            let max_gap = keys.windows(2).map(|w| w[1] - w[0]).max().unwrap_or(0);
            let (mut pmin, mut pmax) = (f32::INFINITY, f32::NEG_INFINITY);
            for &(_, bh, bl, _) in buckets.values() {
                pmax = pmax.max(bh);
                pmin = pmin.min(bl);
            }
            let span_ms = keys.last().copied().unwrap_or(0) - keys.first().copied().unwrap_or(0);
            log::info!(
                "detect_thumb {market}: n={} (snap5={} cache+={} ex_key={}) span_ms={} \
                 max_gap_ms={} (tf={}) price=[{:.6},{:.6}] data={:.1}мкс",
                keys.len(),
                snap5_n,
                cache_n.saturating_sub(snap5_n),
                exchange_key.as_deref().unwrap_or("<none>"),
                span_ms,
                max_gap,
                tf_ms,
                pmin,
                pmax,
                t0.elapsed().as_nanos() as f64 / 1000.0
            );
        }

        // Line mode uses every close in the 24-hour window, ordered oldest to newest.
        out.line = buckets.values().map(|&(_, _, _, c)| c).collect();
        // Candle mode uses the latest `bars` buckets, roughly two hours, oldest to newest.
        let start = buckets.len().saturating_sub(bars);
        out.bars = buckets.values().skip(start).copied().collect();
        // Derive actual 1-hour and 24-hour price changes from our buckets by comparing now with the
        // earlier price, so the deltas match the line's movement. MoonProto's coin_*_delta measures
        // deviation from the period average instead and remains the header ticker metric.
        if let Some((_, &(_, _, _, last))) = buckets.iter().next_back() {
            let close_at = |ago_ms: i64| -> Option<f32> {
                let target = now_ms - ago_ms;
                buckets
                    .range(..=target)
                    .next_back()
                    .map(|(_, &(_, _, _, c))| c)
                    .or_else(|| buckets.values().next().map(|&(_, _, _, c)| c))
            };
            if let Some(c1) = close_at(3_600_000).filter(|v| *v > 0.0) {
                out.delta_1h = (last - c1) / c1 * 100.0;
            }
            if let Some(c24) = close_at(24 * 3_600_000).filter(|v| *v > 0.0) {
                out.delta_24h = (last - c24) / c24 * 100.0;
            }
        }
        out
    }
}

/// Copy the frozen thumbnail window without reserving the provider ring's whole capacity.
fn detect_trade_rows<'a>(
    rows: impl Iterator<Item = &'a moonproto::state::TradeHistoryRow>,
    from_ms: i64,
    now_ms: i64,
) -> Vec<moonproto::state::TradeHistoryRow> {
    rows.filter(|row| row.unix_millis() >= from_ms && row.unix_millis() < now_ms)
        .copied()
        .collect()
}

/// The market names a client's list holds.
///
/// Returns:
///     The names; `None` while the list holds no market yet — a list still arriving must not read
///     as a core that holds nothing.
pub(crate) fn listed_names(
    markets: &moonproto::state::MarketsState,
) -> Option<std::collections::HashSet<Box<str>>> {
    if markets.market_count() == 0 {
        return None;
    }
    Some(
        markets
            .iter()
            .map(|handle| Box::from(handle.name()))
            .collect(),
    )
}

#[cfg(test)]
mod tests;
