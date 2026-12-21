//! Where the grid reads a market's bars from: the local kline cache, and nothing else.
//!
//! The background recorder keeps every market in it (15 days) in two 5-minute kinds: the real candles
//! folded from the trade stream while the terminal runs, and the core's own 5-minute ring
//! (`kline_cache::RING_5M_KIND`), stored on every connect — the ~41 hours before it for every market
//! the core carries, each row with only its range (`moon_chart::auto_figures::scan`). Beside them the
//! exchange's own hour and 4-hour candles, where a chart or a top-up stored them. A market the
//! recorder has not reached yet is honestly short of history. Never a core: a history request makes
//! the core fetch klines from the exchange, and that is how a user's API key got banned once.
//!
//! The exchange key a market's rows are read under is the one the chart reads its own cache rows
//! under (`MarketDataSource::kline_address`, the same call as `panels::chart::auto_figures`), so the
//! two see the same rows.

use moon_core::market::MarketDataSource;
use moon_core::market::kline_cache::KlineCache;
use moon_core::market::mini_bars::MarketRows;
use moon_core::session::CoreId;

/// Where a scan reads its rows: the kline cache in the terminal, made-up bars in the tests.
pub(super) trait ScanSource {
    /// The exchange key `market`'s cache rows are filed under, as the chart of `core` reads them;
    /// `None` when the terminal has no cache address for it.
    fn exchange(&self, core: CoreId, market: &str) -> Option<String>;

    /// `market`'s cached rows with an open time in `[from_ms, to_ms]`: the real 5-minute candles,
    /// the rows of the core's 5-minute ring, and the exchange's own candles of every kind in
    /// `native_kinds`. All or nothing: `None` when a read did not happen, as opposed to an empty
    /// answer — half a base would scan on less history than the market has.
    fn read_rows(
        &self,
        exchange: &str,
        market: &str,
        native_kinds: &[u32],
        from_ms: i64,
        to_ms: i64,
    ) -> Option<MarketRows>;

    /// The exchange's price tick of `market` as `core` knows it, the floor of every row's
    /// tolerance (`moon_chart::auto_figures::DetectCtx::price_tick`); `None` when it has not
    /// arrived. A source without ticks scans with the rows' own tolerances.
    fn price_tick(&self, _core: CoreId, _market: &str) -> Option<f64> {
        None
    }
}

/// The terminal's own source: the market source for addresses and its one kline cache for rows.
pub(super) struct CacheSource {
    source: MarketDataSource,
    cache: Option<KlineCache>,
}

impl CacheSource {
    pub(super) fn new(source: MarketDataSource) -> Self {
        let cache = source.kline_cache();
        Self { source, cache }
    }
}

impl ScanSource for CacheSource {
    fn exchange(&self, core: CoreId, market: &str) -> Option<String> {
        self.source
            .kline_address(core, market)
            .map(|(_, exchange)| exchange)
    }

    fn read_rows(
        &self,
        exchange: &str,
        market: &str,
        native_kinds: &[u32],
        from_ms: i64,
        to_ms: i64,
    ) -> Option<MarketRows> {
        MarketRows::read(
            self.cache.as_ref()?,
            exchange,
            market,
            native_kinds,
            from_ms,
            to_ms,
        )
    }

    fn price_tick(&self, core: CoreId, market: &str) -> Option<f64> {
        self.source.price_tick(core, market)
    }
}
