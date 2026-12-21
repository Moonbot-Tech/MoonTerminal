//! What one cell shows, read off the UI thread: its bars, its lines, the price a day ago — and the
//! request for the history its bars lack.

use std::sync::Arc;

use moon_chart::auto_figures::scan::{MarketLine, ScanResult};
use moon_core::market::kline_cache::KIND_5M_MS;
use moon_core::market::kline_fill;
use moon_core::market::mini_bars::{MiniBars, price_at, price_of, request_missing};
use moon_core::market::{ChartCandle, MarketDataSource};
use moon_core::session::CoreId;

use super::super::auto_figures::{CacheSource, ScanSource, read_span_ms};
use super::scan::TfRows;

/// Bars a cell holds, whichever part of them it shows: the series a zoom out and a pan reach, and
/// the window its history is topped up in.
pub(super) const SERIES_BARS: i64 = 240;

const DAY_MS: i64 = 86_400_000;

/// How far back the 5-minute rows are read at least, ms: a day and the hour before it that a price
/// a day ago may come from.
const DAY_READ_MS: i64 = DAY_MS + 3_600_000;

/// What to load.
pub(super) struct Job {
    pub(super) source: MarketDataSource,
    pub(super) core: CoreId,
    pub(super) market: String,
    pub(super) rows: Arc<TfRows>,
    /// Ask for the history the bars lack: until the service has answered for all of it.
    pub(super) ask: bool,
    pub(super) now_ms: i64,
}

/// What a cell draws from.
#[derive(Clone, Debug, Default)]
pub(super) struct Loaded {
    pub(super) bars: MiniBars,
    /// Every line the grid's rows keep on this market.
    pub(super) lines: Vec<MarketLine>,
    /// The 5-minute bars a price a day ago is read from until the next load: the hour before that
    /// moment and one bar of the cell after it.
    pub(super) day_ago: Vec<ChartCandle>,
    pub(super) price: Option<f32>,
    pub(super) tick: Option<f64>,
    /// `kline_fill::market_key` of the market, and its landing count before the rows were read: a
    /// later count means there is more to read.
    pub(super) topup: (u64, u64),
    /// The history the bars lacked when the coin came into the cell has been answered for; what
    /// comes after that the terminal receives itself, and a quiet hour in it is not asked about.
    pub(super) settled: bool,
}

impl Loaded {
    /// The price a day before `now_ms`.
    pub(super) fn price_a_day_ago(&self, now_ms: i64) -> Option<f64> {
        price_at(&self.day_ago, now_ms - DAY_MS)
    }
}

/// Read one market. `None` when its rows could not be read now — its exchange is not known yet, or
/// the cache was busy; try again.
pub(super) fn load(job: &Job) -> Option<Loaded> {
    let tf_ms = job.rows.tf.ms();
    let now_ms = job.now_ms;
    let source = CacheSource::new(job.source.clone());
    let live_price = job.source.latest_price(job.core, &job.market).ok();
    let (cache, exchange) = job.source.kline_address(job.core, &job.market)?;
    let key = kline_fill::market_key(&exchange, &job.market);
    let landed = kline_fill::shared().landed(key);
    let series_from = (now_ms.div_euclid(tf_ms) + 1 - SERIES_BARS) * tf_ms;
    let from = series_from
        .min(now_ms - DAY_READ_MS)
        .min(now_ms - read_span_ms(&job.rows.rows));
    let mut rows = source.read_rows(
        &exchange,
        &job.market,
        &job.rows.native_kinds(),
        from,
        now_ms,
    )?;
    let recorded_to = rows.real.last().map_or(from, |b| b.t_open_ms as i64 + 1);
    rows.add_live(
        job.source
            .live_rows(job.core, &job.market, recorded_to, now_ms),
    );
    let base = rows.base();
    let price = live_price.or_else(|| Some(price_of(base.last()?)? as f32));
    let tick = source.price_tick(job.core, &job.market);
    let mut result = ScanResult::default();
    job.rows
        .scan(&rows, now_ms, price.map(f64::from), tick, &mut result);
    let settled = !job.ask || {
        let windows = rows.missing(&base, tf_ms, series_from, now_ms);
        let topup = request_missing(&cache, &exchange, &job.market, &windows);
        crate::diag::bump_by(&crate::diag::LEVEL_TOPUP, topup.queued as u64);
        topup.settled
    };
    let bars = rows.bars(&base, tf_ms, series_from, now_ms);
    Some(Loaded {
        // A price from the tape moves the forming bar; one read out of the bars is in them.
        bars: match live_price {
            Some(price) => bars.with_price(price, tf_ms, now_ms),
            None => bars,
        },
        lines: result.market_lines(),
        day_ago: base
            .iter()
            .filter(|b| {
                let since = b.t_open_ms as i64 - (now_ms - DAY_READ_MS);
                (-KIND_5M_MS..=DAY_READ_MS - DAY_MS + tf_ms).contains(&since)
            })
            .copied()
            .collect(),
        price,
        tick,
        topup: (key, landed),
        settled,
    })
}
