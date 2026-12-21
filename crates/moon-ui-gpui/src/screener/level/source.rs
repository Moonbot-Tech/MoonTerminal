//! Where the grid reads a market's bars from: the local kline cache and, for one-minute bars, the
//! trades the terminal holds in memory (`moon_core::market::mini_bars`), and nothing else.
//!
//! The background recorder keeps every market in it (15 days) in two 5-minute kinds: the real candles
//! folded from the trade stream while the terminal runs, and the core's own 5-minute ring
//! (`kline_cache::RING_5M_KIND`), stored on every connect — the ~41 hours before it for every market
//! the core carries, each row with only its range (`moon_chart::auto_figures::scan`). Beside them the
//! exchange's own minutes, hours and 4-hour candles, where a chart or a top-up stored them. A market
//! the recorder has not reached yet is honestly short of history. Never a core: a history request makes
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

    /// `market`'s rows with an open time up to `to_ms`: the real 5-minute candles and the rows of the
    /// core's 5-minute ring from `from_ms` on, and the exchange's own candles of every kind in
    /// `native` from the time it names — the minutes with what memory holds of them. All or nothing:
    /// `None` when a read did not happen, as opposed to an empty answer — half a base would scan on
    /// less history than the market has.
    fn read_rows(
        &self,
        core: CoreId,
        exchange: &str,
        market: &str,
        native: &[(u32, i64)],
        from_ms: i64,
        to_ms: i64,
    ) -> Option<MarketRows>;

    /// The exchange's price tick of `market` as `core` knows it, the floor of every row's
    /// tolerance (`moon_chart::auto_figures::DetectCtx::price_tick`); `None` when it has not
    /// arrived. A source without ticks scans with the rows' own tolerances.
    fn price_tick(&self, _core: CoreId, _market: &str) -> Option<f64> {
        None
    }

    /// What `market` last traded at; `None` when the source does not know.
    fn last_price(&self, _core: CoreId, _market: &str) -> Option<f64> {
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
        core: CoreId,
        exchange: &str,
        market: &str,
        native: &[(u32, i64)],
        from_ms: i64,
        to_ms: i64,
    ) -> Option<MarketRows> {
        let cache = self.cache.as_ref()?;
        let mut rows = MarketRows::read(cache, exchange, market, native, from_ms, to_ms)?;
        if let Some(&(_, from_ms)) = native.iter().find(|(kind_min, _)| *kind_min == 1) {
            let timer = crate::diag::timer();
            let live = self.source.live_minutes(core, market, from_ms, to_ms);
            rows.add_minutes(live, to_ms);
            crate::diag::record_us(&crate::diag::LEVEL_MINUTES_US, timer);
        }
        Some(rows)
    }

    fn price_tick(&self, core: CoreId, market: &str) -> Option<f64> {
        self.source.price_tick(core, market)
    }

    fn last_price(&self, core: CoreId, market: &str) -> Option<f64> {
        let price = self.source.latest_price(core, market).ok()?;
        Some(f64::from(price))
    }
}
