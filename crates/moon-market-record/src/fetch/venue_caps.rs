//! What each venue's PUBLIC, UNAUTHENTICATED REST can serve for an ARBITRARY PAST window.
//!
//! The trade window replays one closed trade against the market around it, and the only source
//! that can answer for an arbitrary past window is the exchange itself: MoonProto keeps a bounded
//! live ring rather than history, and a core answers `request_coin_card` with ~500 recent bars and
//! no time range at all. So this module is the directory of what may be ASKED for, keyed off
//! [`crate::venue::Venue`] — never off an exchange name, for exactly the reason `venue.rs` states
//! in its own header: a name is a caption whose spelling belongs to the core build.
//!
//! Two rules govern every arm below, and both exist because the endpoints are public and
//! rate-limited per IP:
//!
//! - **An UNVERIFIED endpoint is [`None`], not an optimistic guess.** A capability table is
//!   precisely the place where "this probably works" must not be written down: a wrong arm spends
//!   the user's request budget on a 404 loop and can get their address limited. Every route named
//!   here was read off the vendor's own documentation.
//! - **A venue with no route degrades HONESTLY.** The window says which venue it cannot reach and
//!   offers no retry, because retrying cannot help. That is a supported outcome, not a failure —
//!   see the host `TradeReplayEmpty::NoEndpoint`.
//!
//! Coverage is deliberately staged. This module ships the routes for Binance (spot, USD-M,
//! COIN-M), Bybit (spot, futures), Gate (spot, futures), BitGet (spot, futures), OKX (spot, swap)
//! and Hyperliquid (spot and perpetual share one shape).
//!
//! **HTX is the one brand left answering [`None`], and not for want of reading.** Its public spot
//! REST serves candles from `GET /market/history/kline`, which accepts `symbol`, `period` and
//! `size` and nothing else: there is no time range, no cursor and no anchor, so the only window it
//! can answer for is the most recent `size` minutes counted from NOW. Appending `from`/`to`
//! anyway returns HTTP 200 and a byte-identical body, which means a caller cannot even tell that
//! its window was discarded — the exact shape of failure this module's first rule exists to
//! forbid. A wrong answer here would not stay local either: the host replay worker merges fetched rows
//! into the kline cache the LIVE recorder shares, so recent bars filed as last Tuesday's history
//! would be read back by every other consumer of that table. [`None`] is the honest answer.
//!
//! # The directory, in one table
//!
//! Every column below was read off the vendor's own page or, where a vendor has withdrawn it,
//! MEASURED against the live endpoint. The market name is whatever the core reports, and it
//! already arrives in each venue's own spelling (`crate::symbol::Exchange`), so no route rewrites
//! one.
//!
//! | route | endpoint | gate key | 1m token | rows | order | market | error envelope |
//! |---|---|---|---|---|---|---|---|
//! | `BinanceSpot` | `/api/v3/klines` | `data-api.binance.vision` | `1m` | 1000 | asc | `BTCUSDT` | HTTP 4xx, `code -1121` |
//! | `BinanceUsdM` | `/fapi/v1/klines` | `fapi.binance.com` | `1m` | 1500 | asc | `BTCUSDT` | HTTP 4xx, `code -1121` |
//! | `BinanceCoinM` | `/dapi/v1/klines` | `dapi.binance.com` | `1m` | 1500 | asc | `BTCUSD_PERP` | HTTP 4xx, `code -1121` |
//! | `Bybit` | `/v5/market/kline` | `api.bybit.com` | `1` | 1000 | desc | `BTCUSDT` | HTTP 200, `retCode 10001` |
//! | `GateSpot` | `/api/v4/spot/candlesticks` | `api.gateio.ws` | `1m` | 1000 | asc | `BTC_USDT` | HTTP 400, `label INVALID_CURRENCY_PAIR` |
//! | `GateFutures` | `/api/v4/futures/usdt/candlesticks` | `api.gateio.ws` | `1m` | 2000 | asc | `BTC_USDT` | HTTP 400, `label CONTRACT_NOT_FOUND` |
//! | `BitgetSpot` | `/api/v2/spot/market/history-candles` | `api.bitget.com` | `1min` | 200 | asc | `BTCUSDT` | HTTP 400, `code 400172` |
//! | `BitgetFutures` | `/api/v2/mix/market/history-candles` | `api.bitget.com` | `1m` | 200 | asc | `BTCUSDT` | HTTP 400, `code 40034` |
//! | `OkxSpot` | `/api/v5/market/history-candles` | `www.okx.com` | `1m` | 300 | desc | `BTC-USDT` | HTTP 200, `code 51001` |
//! | `OkxSwap` | `/api/v5/market/history-candles` | `www.okx.com` | `1m` | 300 | desc | `BTC-USDT-SWAP` | HTTP 200, `code 51001` |
//! | `Hyperliquid` | POST `/info` `candleSnapshot` | `api.hyperliquid.xyz` | `1m` | 500 | asc | `BTC`, `@206`, `PURR/USDC` | HTTP 500, body `null` |
//!
//! The `order` column is DOCUMENTATION and nothing reads it: [`super::rest::fetch_klines`] sorts
//! every page ascending unconditionally, which also absorbs a vendor quietly changing direction.
//! It is recorded because a reader comparing this table against a vendor page needs it, not
//! because a branch depends on it.
//!
//! Two rows earn a second look. **BitGet spells the one-minute bar differently on its two
//! markets** — `1min` on spot and `1m` on futures — and the wrong one is an HTTP 400, so the token
//! belongs beside each fetch rather than in one shared constant. And **Hyperliquid cannot
//! distinguish an unknown coin from an outage**: both answer HTTP 500 with a body of literally
//! `null`, so its classifier calls every failure transient, which is the direction that caches
//! nothing.
//!
//! # Coarser bars
//!
//! Every route above also serves the chart's coarser kinds — 5, 30, 60, 240 and 1440 minutes — for
//! the chart's history top-up (the kline fill worker). Each vendor module maps a kind to
//! its own token in `bar_token`. All of them were MEASURED against the live endpoints on
//! 2026-11-29 on BTC, 60 days back:
//!
//! | route | 5 | 30 | 60 | 240 | 1440 | depth limit seen |
//! |---|---|---|---|---|---|---|
//! | Binance (all three) | `5m` | `30m` | `1h` | `4h` | `1d` | none |
//! | `Bybit` | `5` | `30` | `60` | `240` | `D` | none |
//! | Gate (both) | `5m` | `30m` | `1h` | `4h` | `1d` | the last 10 000 points of the kind |
//! | `BitgetSpot` | `5min` | `30min` | `1h` | `4h` | `1Dutc` | none |
//! | `BitgetFutures` | `5m` | `30m` | `1H` | `4H` | `1Dutc` | none |
//! | OKX (both) | `5m` | `30m` | `1H` | `4H` | `1Dutc` | none |
//! | `Hyperliquid` | `5m` | `30m` | `1h` | `4h` | `1d` | the last 5 000 bars of the kind |
//!
//! **OKX and BitGet open a plain `1D` / `1day` bar at 16:00 UTC** (Hong Kong midnight); only the
//! `1Dutc` token opens it at UTC midnight, where every other source of this cache opens a day.
//! Their 4-hour bars are UTC-aligned already, since Hong Kong is a whole multiple of four hours
//! ahead.
//!
//! # The trade-route directory, in one table
//!
//! [`TradeRoute`] is the same idea one level down: which venues can answer a public "trades
//! between T1 and T2" question, for the trade-detail window's tick replay. Every row was read off
//! the vendor's own documentation, same discipline as the kline table above. Bybit, Hyperliquid
//! and HTX document no such endpoint reachable from this build, so [`trade_route`] answers
//! [`None`] for all three. Bybit derivatives have daily archives via [`archive_route`].
//!
//! | route | endpoint | gate key | rows/page | max query window | retention | cursor | order | unknown-symbol | doc |
//! |---|---|---|---|---|---|---|---|---|---|
//! | `BinanceSpotAggTrades` | `/api/v3/aggTrades` | `data-api.binance.vision` | 1000 | none documented | none documented | `fromId` | undocumented | HTTP 4xx `-1121` | developers.binance.com/docs/binance-spot-api-docs/rest-api/market-data-endpoints |
//! | `BinanceUsdMAggTrades` | `/fapi/v1/aggTrades` | `fapi.binance.com` | 1000 | **< 1 h** | **48 h** | `fromId` | undocumented | HTTP 4xx `-1121` | developers.binance.com/.../derivatives/usds-margined-futures/market-data/rest-api/Compressed-Aggregate-Trades-List |
//! | `BinanceCoinMAggTrades` | `/dapi/v1/aggTrades` | `dapi.binance.com` | 1000 | **< 1 h** | **48 h** | `fromId` | undocumented | HTTP 4xx `-1121` | developers.binance.com/.../derivatives/coin-margined-futures/market-data/rest-api/Compressed-Aggregate-Trades-List |
//! | `GateSpotTrades` | `/api/v4/spot/trades` | `api.gateio.ws` | 1000 | none (page cap `limit*(page-1) <= 100000`) | ~30 d | `from`/`to` in **SECONDS** + `page` | undocumented | label `INVALID_CURRENCY_PAIR` | gateio/gateapi-python docs/SpotApi.md |
//! | `GateFuturesTrades` | `/api/v4/futures/usdt/trades` | `api.gateio.ws` | 1000 (documented max; default 100) | none | **180 d** | `from`/`to` in **SECONDS**, `to` walked back onto the oldest row's second, rows told apart by `id`; a second denser than a page drained by `offset` with `from`/`to` pinned to it — **`offset` across a window is not a cursor** | newest first (measured) | label `CONTRACT_NOT_FOUND` | gateio/gateapi-python docs/FuturesApi.md |
//! | `BitgetSpotFills` | `/api/v2/spot/market/fills-history` | `api.bitget.com` | 1000 | **7 d** | **90 d** | `idLessThan` | **desc** | envelope `code != "00000"` | bitget.com/api-doc/classic/spot/market/Get-Market-Trades |
//! | `BitgetMixFills` | `/api/v2/mix/market/fills-history` | `api.bitget.com` | 1000 | **7 d** | **90 d** | `idLessThan` (+`productType` required) | **desc** | envelope `code != "00000"` | bitget.com/api-doc/classic/contract/market/Get-Fills-History |
//! | `OkxHistoryTrades` | `/api/v5/market/history-trades` | `www.okx.com` | **100** | none (no `startTime`/`endTime` at all) | **3 months** | `type=2&after=<ms>` for the FIRST page, `type=1&after=<tradeId>` for every later one | **desc** | HTTP 200 + `code 51001` | okx.com/docs-v5/en/#order-book-trading-market-data-get-trades-history |
//!
//! Public-API retention measured 2026-10-11: **Binance futures (both arms) retain only 48 hours of
//! aggTrades** and reject the exact edge with `-4166`, so callers keep [`RETENTION_SAFETY_MS`]
//! inside it. Binance spot answered 400 days back, Gate spot retains 30 days, Gate USDT futures
//! 180 days, Bitget spot and mix 90 days, and OKX answered about 89 days back (documented three
//! months). The admitted windows stay one day inside those measured edges: Gate spot 29 days,
//! Gate futures 179 days, Bitget 89 days, and OKX 88 days. Binance USD-M/COIN-M daily archives answered both yesterday and 400 days back;
//! Bybit derivatives daily archives also answered. These archive hosts have their own gate keys.
//! Two timestamp facts remain essential:
//! **Gate's `from`/`to` are in SECONDS**, while every other timestamp in this module is
//! milliseconds; and **Gate's two trade rows do not share a time cell**: futures sends
//! `create_time`/`create_time_ms` as fractional SECONDS in a JSON number (`1789726954.306`),
//! spot sends `create_time_ms` as a millisecond STRING — a parser shared between the two rejects
//! every futures row and reads as a venue refusal (recorded 2026-09-21, `rest/gateio/tests.rs`).
//!
//! **Three trade routes report a CONTRACT count where `Tick::qty` is documented as base-currency
//! quantity**, and this is deliberate rather than an oversight: `OkxHistoryTrades`
//! (SWAP instruments only — `sz` is base currency for SPOT), `BinanceCoinMAggTrades` (`q` on a
//! dapi row, with no `baseQty` alternative), and `GateFuturesTrades` (`size`, whose base amount
//! depends on the contract's `quanto_multiplier`). The archive files them as answered, under the
//! venue's own source, and [`crate::units::to_coins`] turns them into coins on the way out through
//! the contract terms [`tick_value`] states. A core's tape needs none of it: it is in coins.

use crate::venue::{Brand, MarketKind, Venue};

/// Stay inside a venue's retention boundary rather than repeatedly requesting its refused edge.
pub const RETENTION_SAFETY_MS: i64 = 3_600_000;

/// Route serving bars of one kind over a bounded past window.
///
/// A variant is a REQUEST SHAPE, not merely a URL: the host, the query grammar, the row limit and
/// the response envelope differ per family, and the REST layer matches on this to build and parse
/// the call. Two venues that share a shape share a variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KlineRoute {
    /// `GET https://data-api.binance.vision/api/v3/klines`.
    ///
    /// The public spot market-data mirror, already used by the valuation provider, so this build
    /// is a known-good client of it.
    BinanceSpot,
    /// `GET https://fapi.binance.com/fapi/v1/klines` — USD-M perpetual and delivery futures.
    BinanceUsdM,
    /// `GET https://dapi.binance.com/dapi/v1/klines` — COIN-M futures (`QBinance`).
    BinanceCoinM,
    /// `GET https://api.bybit.com/v5/market/kline` — one host for every category.
    ///
    /// `category` is derived from the market's quote rather than stored here, because Bybit splits
    /// futures into `linear` and `inverse` while [`MarketKind`] does not.
    Bybit,
    /// `GET https://api.gateio.ws/api/v4/spot/candlesticks`.
    ///
    /// Its window is in SECONDS, and its row is a positional array whose cells are NOT in OHLC
    /// order — see the parser, which is where that is pinned.
    GateSpot,
    /// `GET https://api.gateio.ws/api/v4/futures/usdt/candlesticks` — USDT-margined perpetuals.
    ///
    /// A separate variant from [`Self::GateSpot`] rather than a parameter, because the two answer
    /// in different SHAPES: spot rows are positional arrays of strings, futures rows are objects
    /// with mixed string and number cells.
    GateFutures,
    /// `GET https://api.bitget.com/api/v2/spot/market/history-candles`.
    ///
    /// `history-candles`, never the plain `candles`: that one answers HTTP 200 with an EMPTY
    /// `data` array once the window is older than roughly a month, and an empty-but-successful
    /// answer is precisely what the host replay worker would then remember as this window's verdict.
    BitgetSpot,
    /// `GET https://api.bitget.com/api/v2/mix/market/history-candles` — USDT-margined perpetuals.
    ///
    /// Split from [`Self::BitgetSpot`] because BitGet spells the one-minute bar differently on the
    /// two markets, and because the futures call must also carry `productType`.
    BitgetFutures,
    /// `GET https://www.okx.com/api/v5/market/history-candles` — spot instruments.
    OkxSpot,
    /// `GET https://www.okx.com/api/v5/market/history-candles` — perpetual swaps.
    ///
    /// The same URL as [`Self::OkxSpot`] and deliberately still its own variant: on a SWAP row the
    /// volume cell OKX calls `vol` counts CONTRACTS, and the base-asset amount lives one cell
    /// further along. Storing that distinction in the route is what stops one parser from being
    /// a hundredfold wrong about half its callers.
    OkxSwap,
    /// `POST https://api.hyperliquid.xyz/info` — `candleSnapshot`, spot and perpetual alike.
    ///
    /// The only route here that is not a GET with a query string. That costs the abstraction
    /// nothing: a variant has always been a REQUEST SHAPE rather than a URL, and the shape is
    /// what the REST layer matches on. Spot and perpetual share one variant because they differ
    /// only in the market name, which the core already reports in Hyperliquid's own spelling.
    Hyperliquid,
}

impl KlineRoute {
    /// Return the fully qualified request URL for this route.
    ///
    /// Returns:
    ///     Absolute HTTPS endpoint, without any query string.
    pub const fn url(self) -> &'static str {
        match self {
            Self::BinanceSpot => "https://data-api.binance.vision/api/v3/klines",
            Self::BinanceUsdM => "https://fapi.binance.com/fapi/v1/klines",
            Self::BinanceCoinM => "https://dapi.binance.com/dapi/v1/klines",
            Self::Bybit => "https://api.bybit.com/v5/market/kline",
            Self::GateSpot => "https://api.gateio.ws/api/v4/spot/candlesticks",
            Self::GateFutures => "https://api.gateio.ws/api/v4/futures/usdt/candlesticks",
            Self::BitgetSpot => "https://api.bitget.com/api/v2/spot/market/history-candles",
            Self::BitgetFutures => "https://api.bitget.com/api/v2/mix/market/history-candles",
            Self::OkxSpot | Self::OkxSwap => "https://www.okx.com/api/v5/market/history-candles",
            Self::Hyperliquid => "https://api.hyperliquid.xyz/info",
        }
    }

    /// Return the host whose IP budget this route spends.
    ///
    /// This is the RATE-LIMIT key, and it is the host rather than the venue because that is what
    /// actually enforces a budget: one Bybit host answers spot and futures alike and must not hand
    /// them a permit each, while Binance genuinely runs three hosts and deserves three.
    ///
    /// Returns:
    ///     Bare host name, without scheme or path.
    pub const fn host(self) -> &'static str {
        match self {
            Self::BinanceSpot => "data-api.binance.vision",
            Self::BinanceUsdM => "fapi.binance.com",
            Self::BinanceCoinM => "dapi.binance.com",
            Self::Bybit => "api.bybit.com",
            // One host answers both Gate markets, so they share one budget, as Bybit's do.
            Self::GateSpot | Self::GateFutures => "api.gateio.ws",
            Self::BitgetSpot | Self::BitgetFutures => "api.bitget.com",
            // Spelt with the `www.` the endpoint actually lives on: a bare `okx.com` here would
            // read as a second host and hand one real IP budget two independent permits.
            Self::OkxSpot | Self::OkxSwap => "www.okx.com",
            Self::Hyperliquid => "api.hyperliquid.xyz",
        }
    }

    /// Return the largest number of rows one request of this route may ask for.
    ///
    /// The pager splits a window into requests of at most this many bars. A value larger than the
    /// vendor's own cap silently truncates the answer, which would read as a hole in the middle of
    /// the trade rather than as an error, so these are the DOCUMENTED caps and not round numbers.
    ///
    /// Where a vendor's own pages no longer state the cap, the number below is one that was
    /// MEASURED against the live endpoint, and the arm says so. That distinction matters most for
    /// OKX, which does not refuse an over-large `limit` — it silently serves fewer rows, so an
    /// optimistic number there is exactly the truncation this doc comment warns about.
    ///
    /// The nominal replay context budget is seven days, or
    /// 10_080 one-minute bars. Against these caps that is 6 requests for Gate futures, 11 for Gate
    /// spot, 21 for Hyperliquid, 34 for OKX and 51 for BitGet. Only the last is close enough to
    /// the host job deadline to reach it on a slow day, and the honest outcome there is
    /// a retryable failure rather than a short chart, so no per-venue span cap is imposed.
    ///
    /// Returns:
    ///     Maximum rows per request.
    pub const fn max_rows(self) -> usize {
        match self {
            // Documented `limit` cap for the spot klines endpoint.
            Self::BinanceSpot => 1_000,
            // Both futures kline endpoints document a higher cap than spot.
            Self::BinanceUsdM | Self::BinanceCoinM => 1_500,
            // `limit` is documented as the range [1, 1000], default 200.
            Self::Bybit => 1_000,
            // Gate documents 1000 points per spot request and 2000 per futures request.
            Self::GateSpot => 1_000,
            Self::GateFutures => 2_000,
            // MEASURED: 200 is accepted and 201 is refused with HTTP 400. BitGet has retired the
            // v2 pages that once documented this, and the 1000 those pages quoted belonged to the
            // plain `candles` endpoint, not to `history-candles`.
            Self::BitgetSpot | Self::BitgetFutures => 200,
            // MEASURED: 300 rows come back for any `limit` at or above 300, with no error. OKX
            // CLAMPS instead of refusing, so 300 is a ceiling that must not be guessed upward.
            Self::OkxSpot | Self::OkxSwap => 300,
            // The pager bounds each candleSnapshot time range to 500 bars.
            Self::Hyperliquid => 500,
        }
    }

    /// Bars of `kind_min` minutes one request of this route may ask for: [`Self::max_rows`], and
    /// fewer where the venue also caps the TIME one request spans.
    ///
    /// Bitget futures is the one that does ([`BITGET_FUTURES_WINDOW_MIN`]), and only the daily bar
    /// reaches its cap inside a page.
    pub const fn page_bars(self, kind_min: u32) -> usize {
        let (rows, bar) = (self.max_rows(), kind_min as usize);
        match self {
            Self::BitgetFutures if bar * rows > BITGET_FUTURES_WINDOW_MIN => {
                BITGET_FUTURES_WINDOW_MIN / bar
            }
            _ => rows,
        }
    }

    /// Least time between two candle pages on this route's host.
    ///
    /// Venues that count requests, read or measured on 2026-12-22; a quarter of the limit is left
    /// free at least, as on Binance's ledger:
    ///
    /// - OKX `history-candles`: 20 requests per 2 seconds per IP;
    /// - Bitget `history-candles`: no figure found in its documentation; its answers carry
    ///   `x-mbx-used-remain-limit`, which read 4 after one request, so a second's quota is taken
    ///   to be 5;
    /// - Gate, 200 per 10 seconds per endpoint, and Bybit, 600 per 5 seconds, are far above the
    ///   gate's own floor.
    ///
    /// Binance and Hyperliquid count weight ([`Self::request_weight`]).
    pub const fn page_interval(self) -> std::time::Duration {
        match self {
            Self::OkxSpot | Self::OkxSwap => std::time::Duration::from_millis(134),
            Self::BitgetSpot | Self::BitgetFutures => std::time::Duration::from_millis(267),
            Self::BinanceSpot
            | Self::BinanceUsdM
            | Self::BinanceCoinM
            | Self::Bybit
            | Self::GateSpot
            | Self::GateFutures
            | Self::Hyperliquid => super::gate::MIN_INTERVAL,
        }
    }

    /// Weight to reserve before sending a page of up to [`Self::max_rows`] candles.
    ///
    /// Binance USD-M and COIN-M klines weigh by `limit`: 1 below 100, 2 below 500, 5 through
    /// 1 000, and 10 above that, so a full page of 1 500 rows weighs 10. Spot
    /// klines weigh 2 flat (`binance-spot-api-docs` rest-api.md, read 2026-09-26).
    ///
    /// Hyperliquid charges 20 for `candleSnapshot` plus one per 60 returned candles.
    /// The count is unknown at admission, so what the page may hold is reserved, and the last group
    /// rounded up.
    /// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/rate-limits-and-user-limits>
    ///
    /// Returns:
    ///     Weight against the host's IP budget, or 0 for venues that count requests directly.
    pub const fn request_weight(self) -> u32 {
        self.weight_of(self.max_rows())
    }

    /// [`Self::request_weight`] of a request for up to `rows` candles.
    pub const fn weight_of(self, rows: usize) -> u32 {
        match self {
            Self::BinanceUsdM | Self::BinanceCoinM => futures_kline_weight(rows),
            Self::BinanceSpot => 2,
            Self::Hyperliquid => 20 + rows.div_ceil(60) as u32,
            _ => 0,
        }
    }

    /// The `limit` to send for a request that `rows` candles at most can answer.
    ///
    /// Binance futures charge by it, whatever they return: a day of 5-minute bars weighs 10 at 1 500
    /// and 2 at 288, with the same answer (MEASURED on 2026-12-22, USD-M and COIN-M). Elsewhere it
    /// costs nothing, and [`Self::max_rows`] goes out.
    pub const fn limit_for(self, rows: usize) -> usize {
        match self {
            Self::BinanceUsdM | Self::BinanceCoinM if rows < self.max_rows() => rows,
            _ => self.max_rows(),
        }
    }

    /// How many of the most recent bars of any one kind the venue serves at all, when it caps that.
    ///
    /// MEASURED on 2026-11-29 (see "Coarser bars" in the module header): Gate refuses a window
    /// reaching past its last 10 000 points of the kind with HTTP 400, which reads as a request
    /// fault, not as retention; Hyperliquid answers an empty array past its last 5 000 bars. A
    /// caller asking for old history clamps its window to this depth instead of sending pages
    /// the venue can only refuse.
    ///
    /// Returns:
    ///     The depth in bars, or `None` where no cap was seen.
    pub const fn depth_bars(self) -> Option<i64> {
        match self {
            Self::GateSpot | Self::GateFutures => Some(10_000),
            Self::Hyperliquid => Some(5_000),
            _ => None,
        }
    }
}

/// The longest window, in minutes, one Bitget futures candle request may span. MEASURED on
/// 2026-12-22: 90 days are answered and 91 refused with `40017`, whatever the bar. Bitget spot has
/// no such cap: it answers 200 daily bars.
const BITGET_FUTURES_WINDOW_MIN: usize = 90 * 1_440;

/// USD-M and COIN-M `GET /klines` weight for a `limit` of `rows`.
///
/// The vendor's brackets, which make a 1 500-row page weigh 10: `[1, 100)` is 1, `[100, 500)`
/// is 2, `[500, 1000]` is 5, and anything above 1 000 is 10.
///
/// Args:
///     rows: The `limit` query value.
///
/// Returns:
///     Request weight.
pub(crate) const fn futures_kline_weight(rows: usize) -> u32 {
    match rows {
        0..=99 => 1,
        100..=499 => 2,
        500..=1_000 => 5,
        _ => 10,
    }
}

/// Route serving PUBLIC individual trades over a bounded past window.
///
/// A variant is a REQUEST SHAPE, exactly as [`KlineRoute`] is one level up: the host, the query
/// grammar, the pagination cursor and the response envelope differ per family, and [`super::rest`]
/// matches on this to build and parse the call. Coverage is narrower than [`KlineRoute`]'s on
/// purpose — Bybit and Hyperliquid document no public trade-history endpoint this build can use,
/// and HTX inherits [`kline_route`]'s own reason for answering [`None`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TradeRoute {
    /// `GET https://data-api.binance.vision/api/v3/aggTrades`.
    BinanceSpotAggTrades,
    /// `GET https://fapi.binance.com/fapi/v1/aggTrades` — retains only 48h, `< 1h` per request.
    BinanceUsdMAggTrades,
    /// `GET https://dapi.binance.com/dapi/v1/aggTrades` — retains only 48h, `< 1h` per request.
    BinanceCoinMAggTrades,
    /// `GET https://api.gateio.ws/api/v4/spot/trades` — `from`/`to` in SECONDS.
    GateSpotTrades,
    /// `GET https://api.gateio.ws/api/v4/futures/usdt/trades` — `from`/`to` in SECONDS, truncates
    /// silently at its page size with no error.
    GateFuturesTrades,
    /// `GET https://api.bitget.com/api/v2/spot/market/fills-history` — answers descending.
    BitgetSpotFills,
    /// `GET https://api.bitget.com/api/v2/mix/market/fills-history` — answers descending, needs
    /// `productType`.
    BitgetMixFills,
    /// `GET https://www.okx.com/api/v5/market/history-trades` — spot and swap alike, no
    /// `startTime`/`endTime` at all; paginates backward with `after` only.
    OkxHistoryTrades,
}

impl TradeRoute {
    /// Whether an interrupted page proves coverage from the newest edge of its slice.
    pub(crate) const fn walks_backward(self) -> bool {
        matches!(
            self,
            Self::GateFuturesTrades
                | Self::OkxHistoryTrades
                | Self::BitgetSpotFills
                | Self::BitgetMixFills
        )
    }

    /// Return the fully qualified request URL for this route.
    ///
    /// Returns:
    ///     Absolute HTTPS endpoint, without any query string.
    pub const fn url(self) -> &'static str {
        match self {
            Self::BinanceSpotAggTrades => "https://data-api.binance.vision/api/v3/aggTrades",
            Self::BinanceUsdMAggTrades => "https://fapi.binance.com/fapi/v1/aggTrades",
            Self::BinanceCoinMAggTrades => "https://dapi.binance.com/dapi/v1/aggTrades",
            Self::GateSpotTrades => "https://api.gateio.ws/api/v4/spot/trades",
            Self::GateFuturesTrades => "https://api.gateio.ws/api/v4/futures/usdt/trades",
            Self::BitgetSpotFills => "https://api.bitget.com/api/v2/spot/market/fills-history",
            Self::BitgetMixFills => "https://api.bitget.com/api/v2/mix/market/fills-history",
            Self::OkxHistoryTrades => "https://www.okx.com/api/v5/market/history-trades",
        }
    }

    /// Rate-limit key, and it is DERIVED, never re-typed: every arm returns the corresponding
    /// [`KlineRoute`]'s own [`KlineRoute::host`].
    ///
    /// [`super::gate::ReplayGate`] keys pacing and refusal history by this literal, so a second
    /// hand-typed copy of the same string is two production authorities that can drift on a later
    /// endpoint change and split ONE real IP budget into two independent permits. Delegation makes
    /// that drift unrepresentable rather than merely tested.
    ///
    /// Returns:
    ///     Bare host name, without scheme or path.
    pub const fn host(self) -> &'static str {
        match self {
            Self::BinanceSpotAggTrades => KlineRoute::BinanceSpot.host(),
            Self::BinanceUsdMAggTrades => KlineRoute::BinanceUsdM.host(),
            Self::BinanceCoinMAggTrades => KlineRoute::BinanceCoinM.host(),
            Self::GateSpotTrades => KlineRoute::GateSpot.host(),
            Self::GateFuturesTrades => KlineRoute::GateFutures.host(),
            Self::BitgetSpotFills => KlineRoute::BitgetSpot.host(),
            Self::BitgetMixFills => KlineRoute::BitgetFutures.host(),
            Self::OkxHistoryTrades => KlineRoute::OkxSpot.host(),
        }
    }

    /// Least time between two pages of this route on its host.
    ///
    /// Binance's futures `aggTrades` weigh 20 against an IP budget of 2 400 per minute (both
    /// arms' `exchangeInfo`, read 2026-09-26). The planned pace stays at or under 75% of that
    /// budget, 1 800 weight per minute, which is one page every 670 ms: 90 pages in a minute
    /// spend exactly 1 800, and 667 ms would not. Kline pages on the same host are not free —
    /// a 1 500-row page weighs 10 — and [`super::gate::ReplayGate::pace_as`] counts both against
    /// that 1 800, of which background work gets less, so the floor alone is not the whole budget. Spot aggTrades weigh 4
    /// (spot rest-api.md, 2026-09-26) and the default floor already sits under 75% of spot's
    /// 6 000. Every other route's documented limit is met by the gate's default floor.
    ///
    /// Returns:
    ///     The floor to pace a page of this route with.
    pub const fn page_interval(self) -> std::time::Duration {
        match self {
            Self::BinanceUsdMAggTrades | Self::BinanceCoinMAggTrades => {
                std::time::Duration::from_millis(670)
            }
            // Not a weight limit: under back-to-back requests the futures trades endpoint
            // answered a repeat of the previous page for a changed `offset` (2026-09-21, see
            // the route table), and never did 300 ms apart; a page is 1 000 rows, so the
            // floor costs a busy minute of tape a third of a second.
            Self::GateFuturesTrades => std::time::Duration::from_millis(350),
            Self::BinanceSpotAggTrades
            | Self::GateSpotTrades
            | Self::BitgetSpotFills
            | Self::BitgetMixFills
            | Self::OkxHistoryTrades => super::gate::MIN_INTERVAL,
        }
    }

    /// Documented request weight of one page of this route.
    ///
    /// Futures `aggTrades` weigh 20. Spot `aggTrades` weigh 4. Other venues are not on the
    /// Binance weight ledger.
    ///
    /// Returns:
    ///     Weight charged against the host's IP budget, or 0 when the host has no such budget.
    pub const fn request_weight(self) -> u32 {
        match self {
            Self::BinanceUsdMAggTrades | Self::BinanceCoinMAggTrades => 20,
            Self::BinanceSpotAggTrades => 4,
            _ => 0,
        }
    }

    /// Largest number of rows one request may ask for.
    ///
    /// Returns:
    ///     Maximum rows per request.
    pub const fn max_rows(self) -> usize {
        match self {
            Self::BinanceSpotAggTrades
            | Self::BinanceUsdMAggTrades
            | Self::BinanceCoinMAggTrades => 1_000,
            Self::GateSpotTrades => 1_000,
            // The documented maximum; a 3-minute window on a pumping contract came back whole
            // in one page of 896 rows (2026-09-21), where the default of 100 took nine pages —
            // and nine chances for the page walk to go wrong (see the route table).
            Self::GateFuturesTrades => 1_000,
            Self::BitgetSpotFills | Self::BitgetMixFills => 1_000,
            Self::OkxHistoryTrades => 100,
        }
    }

    /// Largest span one REQUEST may cover, or [`None`] when the vendor documents no cap.
    ///
    /// NEVER expressed as `i64::MAX`: [`None`] preserves the distinction between no documented
    /// cap and a finite maximum span.
    ///
    /// Returns:
    ///     Widest request window in milliseconds, or `None` when unbounded.
    pub const fn max_query_ms(self) -> Option<i64> {
        const HOUR_MS: i64 = 3_600_000;
        const DAY_MS: i64 = 24 * HOUR_MS;
        match self {
            Self::BinanceUsdMAggTrades | Self::BinanceCoinMAggTrades => Some(HOUR_MS),
            Self::BitgetSpotFills | Self::BitgetMixFills => Some(7 * DAY_MS),
            Self::BinanceSpotAggTrades
            | Self::GateSpotTrades
            | Self::GateFuturesTrades
            | Self::OkxHistoryTrades => None,
        }
    }

    /// How far back the endpoint answers according to documented or measured limits, or
    /// [`None`] when no finite limit is known.
    ///
    /// Evaluated by the host retention check BEFORE any request is spent, so an
    /// out-of-retention window costs zero.
    ///
    /// Returns:
    ///     Retention window in milliseconds, or `None` when unbounded.
    pub const fn retention_ms(self) -> Option<i64> {
        const HOUR_MS: i64 = 3_600_000;
        const DAY_MS: i64 = 24 * HOUR_MS;
        match self {
            Self::BinanceUsdMAggTrades | Self::BinanceCoinMAggTrades => Some(48 * HOUR_MS),
            // Stay one day inside the measured spot edge.
            Self::GateSpotTrades => Some(29 * DAY_MS),
            // Stay one day inside the measured futures edge.
            Self::GateFuturesTrades => Some(179 * DAY_MS),
            // Stay one day inside the measured fills edge.
            Self::BitgetSpotFills | Self::BitgetMixFills => Some(89 * DAY_MS),
            // The measured history edge leaves 88 full days reliably reachable.
            Self::OkxHistoryTrades => Some(88 * DAY_MS),
            Self::BinanceSpotAggTrades => None,
        }
    }
}

/// Return the public-trade route this venue is served by, if this build knows one.
///
/// EVERY arm spelled out; no `_` catch-all, same discipline as [`kline_route`].
///
/// `(Binance, Quarterly)` maps to [`TradeRoute::BinanceCoinMAggTrades`], NOT to `None`:
/// `venue.rs:260-265` defines [`MarketKind::Quarterly`] as Binance COIN-M and `venue.rs:323-326`
/// maps the reachable `QBinance` code to it, so a blanket "Quarterly -> None" rule would make the
/// COIN-M route unreachable here exactly as it would in [`kline_route`].
///
/// [`None`] for Bybit, Hyperliquid, HTX: no REST trade-history endpoint this build can reach;
/// Bybit derivatives instead have archives via [`archive_route`]. Also `None` for the Gate /
/// BitGet / OKX `Quarterly` arms, which name no product
/// those brands actually have, the same reason [`kline_route`] already gives them.
///
/// Args:
///     venue: Venue resolved from the core's reported platform ordinal.
///
/// Returns:
///     The route, or `None` when no verified public trade endpoint exists for it in this build.
pub const fn trade_route(venue: Venue) -> Option<TradeRoute> {
    match (venue.brand, venue.kind) {
        (Brand::Binance, MarketKind::Spot) => Some(TradeRoute::BinanceSpotAggTrades),
        (Brand::Binance, MarketKind::Futures) => Some(TradeRoute::BinanceUsdMAggTrades),
        (Brand::Binance, MarketKind::Quarterly) => Some(TradeRoute::BinanceCoinMAggTrades),
        (Brand::Gate, MarketKind::Spot) => Some(TradeRoute::GateSpotTrades),
        (Brand::Gate, MarketKind::Futures) => Some(TradeRoute::GateFuturesTrades),
        (Brand::BitGet, MarketKind::Spot) => Some(TradeRoute::BitgetSpotFills),
        (Brand::BitGet, MarketKind::Futures) => Some(TradeRoute::BitgetMixFills),
        (Brand::Okx, MarketKind::Spot) | (Brand::Okx, MarketKind::Futures) => {
            Some(TradeRoute::OkxHistoryTrades)
        }
        // Neither venue documents a public trade-history endpoint reachable from this build.
        (Brand::Bybit, _) => None,
        (Brand::Hyperliquid, _) => None,
        // HTX has no trade route either, for the same reason `kline_route` gives it none.
        (Brand::Htx, _) => None,
        // `venue` yields no quarterly market for these three brands today; spelled out rather
        // than folded into a catch-all for the same reason `kline_route` spells them out.
        (Brand::Gate, MarketKind::Quarterly)
        | (Brand::BitGet, MarketKind::Quarterly)
        | (Brand::Okx, MarketKind::Quarterly) => None,
    }
}

/// Available source for a focus beginning at the supplied UTC timestamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fetchable {
    /// The REST route still holds this focus.
    Rest,
    /// A public daily archive can recover this focus.
    Archive,
    /// This venue has no supported trade source.
    NoRoute,
    /// Supported sources no longer cover this focus.
    OutOfRetention,
}

/// Choose REST first, then a daily archive without imposing an artificial archive age limit.
pub fn fetchable(venue: Option<Venue>, market: &str, from_ms: i64, now_ms: i64) -> Fetchable {
    fetchable_with(venue, market, from_ms, now_ms, true)
}

/// Choose a reachable source while respecting the archive switch; unlisted venues have no route.
pub fn fetchable_with(
    venue: Option<Venue>,
    market: &str,
    from_ms: i64,
    now_ms: i64,
    archives: bool,
) -> Fetchable {
    let Some(venue) = venue else {
        return Fetchable::NoRoute;
    };
    let rest = trade_route(venue);
    let archive = archives.then(|| archive_route(venue, market)).flatten();
    if rest.is_some_and(|route| {
        route.retention_ms().is_none_or(|retention| {
            from_ms
                >= now_ms
                    .saturating_sub(retention)
                    .saturating_add(RETENTION_SAFETY_MS)
        })
    }) {
        Fetchable::Rest
    } else if archive.is_some() {
        Fetchable::Archive
    } else if rest.is_some() || archive.is_some() {
        Fetchable::OutOfRetention
    } else {
        Fetchable::NoRoute
    }
}

/// Daily public trade archive, independent of the venue's shorter REST retention.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArchiveRoute {
    /// Binance USD-M aggregate trades.
    BinanceUmDaily,
    /// Binance COIN-M aggregate trades; quantities remain contracts.
    BinanceCmDaily,
    /// Binance spot aggregate trades.
    BinanceSpotDaily,
    /// Bybit derivatives trading prints.
    BybitTradingDaily,
}

/// Compression envelope around a daily archive's CSV stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveFormat {
    /// One CSV member in a ZIP archive.
    ZipCsv,
    /// A gzip CSV stream, possibly with multiple gzip members.
    GzCsv,
}

impl ArchiveRoute {
    /// Return the archive host's independent process-wide gate key.
    pub const fn host(self) -> &'static str {
        match self {
            Self::BinanceUmDaily | Self::BinanceCmDaily | Self::BinanceSpotDaily => {
                "data.binance.vision"
            }
            Self::BybitTradingDaily => "public.bybit.com",
        }
    }

    /// Build the daily HTTPS URL for an exchange-native market name and UTC day.
    pub fn day_url(self, market: &str, day: jiff::civil::Date) -> String {
        let host = self.host();
        match self {
            Self::BinanceUmDaily => format!(
                "https://{host}/data/futures/um/daily/aggTrades/{market}/{market}-aggTrades-{day}.zip"
            ),
            Self::BinanceCmDaily => format!(
                "https://{host}/data/futures/cm/daily/aggTrades/{market}/{market}-aggTrades-{day}.zip"
            ),
            Self::BinanceSpotDaily => format!(
                "https://{host}/data/spot/daily/aggTrades/{market}/{market}-aggTrades-{day}.zip"
            ),
            Self::BybitTradingDaily => {
                format!("https://{host}/trading/{market}/{market}{day}.csv.gz")
            }
        }
    }

    /// Return the compression format the reader must decode.
    pub const fn format(self) -> ArchiveFormat {
        match self {
            Self::BinanceUmDaily | Self::BinanceCmDaily | Self::BinanceSpotDaily => {
                ArchiveFormat::ZipCsv
            }
            Self::BybitTradingDaily => ArchiveFormat::GzCsv,
        }
    }

    /// Pace downloads at one request per second across all callers of this host.
    pub const fn page_interval(self) -> std::time::Duration {
        std::time::Duration::from_secs(1)
    }

    /// Allow a completed UTC day time to be published before requesting it.
    pub const fn publish_lag_ms(self) -> i64 {
        36 * 3_600_000
    }
}

/// Return a verified archive route; Bybit inverse quantities remain unverified, so only linear
/// USDT and USDC symbols may use its trading archive.
pub fn archive_route(venue: Venue, market: &str) -> Option<ArchiveRoute> {
    let route = archive_kind(venue)?;
    if route == ArchiveRoute::BybitTradingDaily
        && !(market.ends_with("USDT") || market.ends_with("USDC"))
    {
        return None;
    }
    Some(route)
}

/// Describe archive availability without requiring a particular market symbol.
pub const fn archive_kind(venue: Venue) -> Option<ArchiveRoute> {
    match (venue.brand, venue.kind) {
        (Brand::Binance, MarketKind::Spot) => Some(ArchiveRoute::BinanceSpotDaily),
        (Brand::Binance, MarketKind::Futures) => Some(ArchiveRoute::BinanceUmDaily),
        (Brand::Binance, MarketKind::Quarterly) => Some(ArchiveRoute::BinanceCmDaily),
        (Brand::Bybit, MarketKind::Futures) => Some(ArchiveRoute::BybitTradingDaily),
        (Brand::Bybit, MarketKind::Spot | MarketKind::Quarterly)
        | (Brand::Gate, MarketKind::Spot | MarketKind::Futures | MarketKind::Quarterly)
        | (Brand::BitGet, MarketKind::Spot | MarketKind::Futures | MarketKind::Quarterly)
        | (Brand::Okx, MarketKind::Spot | MarketKind::Futures | MarketKind::Quarterly)
        | (Brand::Hyperliquid, MarketKind::Spot | MarketKind::Futures | MarketKind::Quarterly)
        | (Brand::Htx, MarketKind::Spot | MarketKind::Futures | MarketKind::Quarterly) => None,
    }
}

/// A venue's public trade archive read whole, month files included, by [`super::bulk`].
///
/// Wider than [`ArchiveRoute`], which stays what the small-gap filler was built on: a route here
/// may have month files only, count its days from another midnight, or run backwards in time.
/// Checked against the live hosts on 2026-12-25; the quantities of every one against the candles of
/// the same exchange, see the table.
///
/// | route | month file | day file | first day | quantity | numbered |
/// |---|---|---|---|---|---|
/// | `BinanceUm` | `data/futures/um/monthly/aggTrades/{m}/{m}-aggTrades-2026-11.zip` | `…/daily/…-2026-11-05.zip` | 2019-12-31 | coins | through files |
/// | `BinanceCm` | `data/futures/cm/…` | the same | 2020-08-11 | contracts | through files |
/// | `BinanceSpot` | `data/spot/…`, stamps in microseconds since 2025 | the same | 2017-08-17 | coins | through files |
/// | `BybitTrading` | none | `trading/{m}/{m}2026-11-05.csv.gz`, newest first up to 2021 | 2020-03-25 | coins (`homeNotional`) | no |
/// | `BybitSpot` | `spot/{m}/{m}-2026-11.csv.gz` | `spot/{m}/{m}_2026-11-05.csv.gz` | 2022-11-10 | coins | inside a file |
/// | `GateFutures` | `futures_usdt/trades/202611/{m}-202611.csv.gz`, newest first up to 2022-11 | none | 2019-11-01 | contracts, the sign is the side | through files |
/// | `GateSpot` | `spot/deals/202611/{m}-202611.csv.gz`, newest first up to 2022-11 | none | 2018-01-01 | coins | no |
/// | `OkxSwap`, `OkxSpot` | `trades/monthly/202611/{m}-trades-2026-11.zip` | `trades/daily/20261105/{m}-trades-2026-11-05.zip` | 2021-10-01, 2021-09-01 | contracts, coins | through files |
///
/// OKX counts its days and months by Hong Kong, UTC+8. Its `market-data-history` endpoint answers
/// with these same addresses and a size rounded to 10 KB, five instruments and ten days at a time,
/// on the host the cores trade through; the file host itself says the exact size.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BulkRoute {
    /// Binance USD-M aggregate trades.
    BinanceUm,
    /// Binance COIN-M aggregate trades.
    BinanceCm,
    /// Binance spot aggregate trades.
    BinanceSpot,
    /// Bybit derivatives.
    BybitTrading,
    /// Bybit spot.
    BybitSpot,
    /// Gate USDT-margined futures.
    GateFutures,
    /// Gate spot.
    GateSpot,
    /// OKX perpetual swaps.
    OkxSwap,
    /// OKX spot.
    OkxSpot,
}

impl BulkRoute {
    /// The day route of the small-gap filler where it reads the same files: one spelling of a day's
    /// address and one gate key.
    const fn daily(self) -> Option<ArchiveRoute> {
        match self {
            Self::BinanceUm => Some(ArchiveRoute::BinanceUmDaily),
            Self::BinanceCm => Some(ArchiveRoute::BinanceCmDaily),
            Self::BinanceSpot => Some(ArchiveRoute::BinanceSpotDaily),
            Self::BybitTrading => Some(ArchiveRoute::BybitTradingDaily),
            Self::BybitSpot
            | Self::GateFutures
            | Self::GateSpot
            | Self::OkxSwap
            | Self::OkxSpot => None,
        }
    }

    /// The archive host, which is its gate key as well.
    pub const fn host(self) -> &'static str {
        match self {
            Self::BinanceUm | Self::BinanceCm | Self::BinanceSpot => {
                ArchiveRoute::BinanceUmDaily.host()
            }
            Self::BybitTrading | Self::BybitSpot => ArchiveRoute::BybitTradingDaily.host(),
            Self::GateFutures | Self::GateSpot => "download.gatedata.org",
            Self::OkxSwap | Self::OkxSpot => "static.okx.com",
        }
    }

    /// The compression around a file's CSV.
    pub const fn format(self) -> ArchiveFormat {
        match self {
            Self::BinanceUm
            | Self::BinanceCm
            | Self::BinanceSpot
            | Self::OkxSwap
            | Self::OkxSpot => ArchiveFormat::ZipCsv,
            Self::BybitTrading | Self::BybitSpot | Self::GateFutures | Self::GateSpot => {
                ArchiveFormat::GzCsv
            }
        }
    }

    /// The address of a whole month's file, `None` where the archive has none.
    ///
    /// Args:
    ///     market: The exchange's own name, already fit for an address.
    ///     month: Any day of the month.
    pub fn month_url(self, market: &str, month: jiff::civil::Date) -> Option<String> {
        let host = self.host();
        let dashed = month.strftime("%Y-%m");
        let packed = month.strftime("%Y%m");
        let binance = |product: &str| {
            format!(
                "https://{host}/data/{product}/monthly/aggTrades/{market}/{market}-aggTrades-{dashed}.zip"
            )
        };
        Some(match self {
            Self::BinanceUm => binance("futures/um"),
            Self::BinanceCm => binance("futures/cm"),
            Self::BinanceSpot => binance("spot"),
            Self::BybitTrading => return None,
            Self::BybitSpot => format!("https://{host}/spot/{market}/{market}-{dashed}.csv.gz"),
            Self::GateFutures => {
                format!("https://{host}/futures_usdt/trades/{packed}/{market}-{packed}.csv.gz")
            }
            Self::GateSpot => {
                format!("https://{host}/spot/deals/{packed}/{market}-{packed}.csv.gz")
            }
            Self::OkxSwap | Self::OkxSpot => format!(
                "https://{host}/cdn/okex/traderecords/trades/monthly/{packed}/{market}-trades-{dashed}.zip"
            ),
        })
    }

    /// The address of one day's file, `None` where the archive has months only.
    pub fn day_url(self, market: &str, day: jiff::civil::Date) -> Option<String> {
        if let Some(daily) = self.daily() {
            return Some(daily.day_url(market, day));
        }
        let host = self.host();
        match self {
            Self::BybitSpot => Some(format!(
                "https://{host}/spot/{market}/{market}_{day}.csv.gz"
            )),
            Self::OkxSwap | Self::OkxSpot => Some(format!(
                "https://{host}/cdn/okex/traderecords/trades/daily/{}/{market}-trades-{day}.zip",
                day.strftime("%Y%m%d")
            )),
            _ => None,
        }
    }

    /// The first day the archive has at all, by its own calendar; a coin listed later begins later.
    pub const fn first_day(self) -> jiff::civil::Date {
        use jiff::civil::date;
        match self {
            Self::BinanceUm => date(2019, 12, 31),
            Self::BinanceCm => date(2020, 8, 11),
            Self::BinanceSpot => date(2017, 8, 17),
            Self::BybitTrading => date(2020, 3, 25),
            Self::BybitSpot => date(2022, 11, 10),
            Self::GateFutures => date(2019, 11, 1),
            Self::GateSpot => date(2018, 1, 1),
            Self::OkxSwap => date(2021, 10, 1),
            Self::OkxSpot => date(2021, 9, 1),
        }
    }

    /// How far ahead of UTC the archive's midnight is, ms.
    pub const fn east_ms(self) -> i64 {
        match self {
            Self::OkxSwap | Self::OkxSpot => 8 * 3_600_000,
            _ => 0,
        }
    }

    /// How long after its last moment a file may still come out; one absent for longer is absent for
    /// good. The day files came 1 to 10 hours after midnight; Gate's futures for November were
    /// still not there on 25 December, while its spot came on the first of the month.
    pub const fn publish_lag_ms(self) -> i64 {
        match self.daily() {
            Some(daily) => daily.publish_lag_ms(),
            None => match self {
                Self::GateFutures => 179 * 24 * 3_600_000,
                Self::GateSpot => 40 * 24 * 3_600_000,
                _ => 36 * 3_600_000,
            },
        }
    }
}

/// The archive a market can be read from in bulk. Quantities were checked for the products named
/// here; Bybit's inverse contracts and OKX's dated ones are not among them.
pub fn bulk_route(venue: Venue, market: &str) -> Option<BulkRoute> {
    let route = bulk_kind(venue)?;
    let checked = match route {
        BulkRoute::BybitTrading => archive_route(venue, market).is_some(),
        BulkRoute::OkxSwap => market.ends_with("-USDT-SWAP"),
        _ => true,
    };
    checked.then_some(route)
}

/// The bulk archive of a venue, whatever the market.
pub const fn bulk_kind(venue: Venue) -> Option<BulkRoute> {
    match (venue.brand, venue.kind) {
        (Brand::Binance, MarketKind::Spot) => Some(BulkRoute::BinanceSpot),
        (Brand::Binance, MarketKind::Futures) => Some(BulkRoute::BinanceUm),
        (Brand::Binance, MarketKind::Quarterly) => Some(BulkRoute::BinanceCm),
        (Brand::Bybit, MarketKind::Spot) => Some(BulkRoute::BybitSpot),
        (Brand::Bybit, MarketKind::Futures) => Some(BulkRoute::BybitTrading),
        (Brand::Gate, MarketKind::Spot) => Some(BulkRoute::GateSpot),
        (Brand::Gate, MarketKind::Futures) => Some(BulkRoute::GateFutures),
        (Brand::Okx, MarketKind::Spot) => Some(BulkRoute::OkxSpot),
        (Brand::Okx, MarketKind::Futures) => Some(BulkRoute::OkxSwap),
        (Brand::Bybit | Brand::Gate | Brand::Okx, MarketKind::Quarterly)
        // Bitget's file host has files up to the spring of 2024 and refuses every later one.
        | (Brand::BitGet, _)
        | (Brand::Hyperliquid, _)
        | (Brand::Htx, _) => None,
    }
}

/// Market-independent facts for one product supported by the core's venue directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VenueReach {
    /// Exchange brand and product kind.
    pub venue: Venue,
    /// Verified public REST trade route, when available.
    pub rest: Option<TradeRoute>,
    /// REST retention; `None` means unbounded when `rest` is present.
    pub rest_retention_ms: Option<i64>,
    /// Verified daily archive route, when available.
    pub archive: Option<ArchiveRoute>,
    /// Archive quantities are verified only for linear USDT/USDC symbols.
    pub archive_linear_only: bool,
}

/// Return reachability facts in brand order, excluding products absent from the venue directory.
pub fn reach_table() -> Vec<VenueReach> {
    let mut rows = Vec::new();
    for brand in Brand::ALL {
        for kind in [MarketKind::Spot, MarketKind::Futures, MarketKind::Quarterly] {
            let venue = Venue { brand, kind };
            if !(0..=u8::MAX).any(|code| crate::venue::venue(code) == Some(venue)) {
                continue;
            }
            let rest = trade_route(venue);
            let archive = archive_kind(venue);
            rows.push(VenueReach {
                venue,
                rest,
                rest_retention_ms: rest.and_then(TradeRoute::retention_ms),
                archive,
                archive_linear_only: archive == Some(ArchiveRoute::BybitTradingDaily),
            });
        }
    }
    rows
}

/// Return the kline route this venue is served by, if this build knows one.
///
/// Args:
///     venue: Venue resolved from the core's reported platform ordinal.
///
/// Returns:
///     The route, or `None` when no verified public endpoint exists for it in this build.
pub const fn kline_route(venue: Venue) -> Option<KlineRoute> {
    match (venue.brand, venue.kind) {
        (Brand::Binance, MarketKind::Spot) => Some(KlineRoute::BinanceSpot),
        (Brand::Binance, MarketKind::Futures) => Some(KlineRoute::BinanceUsdM),
        (Brand::Binance, MarketKind::Quarterly) => Some(KlineRoute::BinanceCoinM),
        (Brand::Bybit, _) => Some(KlineRoute::Bybit),
        (Brand::Gate, MarketKind::Spot) => Some(KlineRoute::GateSpot),
        (Brand::Gate, MarketKind::Futures) => Some(KlineRoute::GateFutures),
        (Brand::BitGet, MarketKind::Spot) => Some(KlineRoute::BitgetSpot),
        (Brand::BitGet, MarketKind::Futures) => Some(KlineRoute::BitgetFutures),
        (Brand::Okx, MarketKind::Spot) => Some(KlineRoute::OkxSpot),
        (Brand::Okx, MarketKind::Futures) => Some(KlineRoute::OkxSwap),
        // Spot and perpetual are one SHAPE here, so one route answers both — but they are still
        // spelled out rather than matched with `_`, because `Venue` is publicly constructible and
        // a `_` would hand a quarterly Hyperliquid market a route for a product that does not
        // exist.
        (Brand::Hyperliquid, MarketKind::Spot) | (Brand::Hyperliquid, MarketKind::Futures) => {
            Some(KlineRoute::Hyperliquid)
        }
        // HTX's public spot REST cannot express an arbitrary past window at all — the module
        // header carries the evidence. `None` is a verified answer here, not an unread one.
        (Brand::Htx, _) => None,
        // `venue` yields no quarterly market for these four brands today. The arm is spelled out
        // rather than folded into a catch-all so that a future ordinal which DID yield one would
        // degrade honestly instead of being routed to a spot endpoint that cannot serve it.
        (Brand::Gate, MarketKind::Quarterly)
        | (Brand::BitGet, MarketKind::Quarterly)
        | (Brand::Okx, MarketKind::Quarterly)
        | (Brand::Hyperliquid, MarketKind::Quarterly) => None,
    }
}

/// Return the Bybit product category a market belongs to.
///
/// Bybit routes every category through one kline host but demands the right `category`, and it
/// splits futures into USDT/USDC-margined (`linear`) and coin-margined (`inverse`) where
/// [`MarketKind`] carries only one `Futures`. The quote asset is what actually decides it, and
/// `symbol::resolve_quote_on` already knows how to read a Bybit market name, so the split is
/// DERIVED here rather than guessed or configured.
///
/// **The test is the LITERAL settlement currency, deliberately not `symbol::is_usd_stable`.**
/// That helper asks a different question — "is this token worth about a dollar" — and its list
/// therefore contains bare `USD`, which is exactly how Bybit spells its COIN-MARGINED contracts
/// (`BTCUSD`). Routing on it sent every inverse market to `linear`, where Bybit answers
/// `retCode 10001` and the window told the user the market does not exist. Two questions that
/// happen to share a word are still two questions.
///
/// Args:
///     venue: Venue the market belongs to.
///     market: Exchange-native market name, as the core reports it.
///
/// Returns:
///     `spot`, `linear`, or `inverse`, or `None` when the venue is not Bybit.
pub fn bybit_category(venue: Venue, market: &str) -> Option<&'static str> {
    if venue.brand != Brand::Bybit {
        return None;
    }
    if venue.kind == MarketKind::Spot {
        return Some("spot");
    }
    // Bybit's USDC perpetuals are spelled `<BASE>PERP` with no quote suffix, so the parsed quote
    // is empty; they are USDC-settled and live on `linear` (issue #732).
    if market.trim().to_ascii_uppercase().ends_with("PERP") {
        return Some("linear");
    }
    let parts = crate::symbol::parse::split_market(market, crate::symbol::Exchange::Bybit);
    // Bybit's USDC dated futures are spelled `<BASE>-<DDMONYY>` (`ETH-27DEC24`), again with no
    // quote, and are USDC-settled on `linear`; its coin-margined dated futures carry no dash
    // (`BTCUSDH26`), so the parser finds no contract tail on them.
    if parts.quote.is_empty() && parts.is_dated() {
        return Some("linear");
    }
    // Settled in the quote asset -> linear. Everything else, bare `USD` included, is settled in
    // the base and is a coin-margined contract.
    match parts.quote.to_ascii_uppercase().as_str() {
        "USDT" | "USDC" => Some("linear"),
        _ => Some("inverse"),
    }
}

/// Public market-data host shared with Binance spot klines and recent trades.
pub(crate) const BINANCE_SPOT_BOOK_TICKER_URL: &str =
    "https://data-api.binance.vision/api/v3/ticker/bookTicker";

/// Weight of a book ticker with one `symbol`.
/// https://developers.binance.com/en/docs/catalog/core-trading-spot-trading/api/rest-api/market#symbol-order-book-ticker
pub(crate) const BINANCE_SPOT_BOOK_TICKER_WEIGHT: u32 = 2;

#[cfg(test)]
mod tests;

/// What one contract of a market's public trade route is worth, decided per market by the
/// requester and applied by [`crate::units::to_coins`].
///
/// Three trade routes report a CONTRACT count in `qty` (see the module doc). Its worth is the
/// core's own `contract_size` for the market, read the way `feed/live/convert/orders.rs` and
/// `market_quantity_unit` read it: an EMPTY quote beside a contract size other than one is a
/// coin-margined contract worth that many dollars, anything else is a linear contract of that
/// many coins (Gate's quanto contracts, OKX swaps).
///
/// The rule is not part of the replay worker's outcome key: a tick series remembered while the
/// terms were unknown keeps its bars-only band, and contracts for sizes, on a reopen until the entry is evicted. A window is
/// opened from the Report on a connected core whose markets have arrived, so that is a corner the
/// key is not widened for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TickValue {
    /// The route counts base currency, or the market has no such route.
    Base,
    /// A contract is worth a fixed quote amount: `coins = qty × usd / price`.
    InverseContracts { usd_per_contract: f64 },
    /// A contract is a fixed number of coins. `step` is the market's quantity step in coins, zero
    /// when the core states none.
    LinearContracts { coins_per_contract: f64, step: f64 },
    /// The core has not described the contract: what the route printed cannot be turned into
    /// coins.
    Unknown,
}

/// Whether the venue's trade route reports contracts rather than base currency in `Tick::qty`.
///
/// The three routes the module doc names; the OKX route serves spot and swap alike, so the kind
/// decides there.
pub const fn tick_qty_is_contracts(venue: Venue) -> bool {
    matches!(
        (venue.brand, venue.kind),
        (Brand::Binance, MarketKind::Quarterly)
            | (Brand::Gate, MarketKind::Futures)
            | (Brand::Okx, MarketKind::Futures)
    )
}

/// The worth of one market's contracts.
///
/// Args:
///     venue: The market's venue, which names the trade route.
///     terms: The market's `(quote currency, contract size, quantity step)` as the core reports
///         them, or `None` while the core has not described the market.
///
/// Returns:
///     See [`TickValue`]. An unlisted venue has no route to count contracts, only a core's coins.
pub fn tick_value(venue: Option<Venue>, terms: Option<(&str, f64, f64)>) -> TickValue {
    if !venue.is_some_and(tick_qty_is_contracts) {
        return TickValue::Base;
    }
    let Some((quote, contract_size, step)) = terms else {
        return TickValue::Unknown;
    };
    if !contract_size.is_finite() || contract_size <= 0.0 {
        return TickValue::Unknown;
    }
    if contract_size == 1.0 {
        return TickValue::Base;
    }
    // The same pair `market_quantity_unit` reads: an empty quote alone is how a linear
    // Hyperliquid market presents itself, and its size of one is already answered above.
    match quote.trim().is_empty() {
        true => TickValue::InverseContracts {
            usd_per_contract: contract_size,
        },
        false => TickValue::LinearContracts {
            coins_per_contract: contract_size,
            step,
        },
    }
}
