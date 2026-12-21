//! What one cell shows, read off the UI thread: its bars, its lines, the price a day ago — and the
//! one request for the history its bars lack.

use std::sync::Arc;

use moon_chart::auto_figures::scan::{MarketLine, ScanResult};
use moon_core::market::kline_fill;
use moon_core::market::mini_bars::{MiniBars, price_at, request_missing};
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
    /// Ask for the history the bars lack. Once per coin and timeframe; the page keeps count.
    pub(super) ask: bool,
    pub(super) now_ms: i64,
}

/// What a cell draws from.
#[derive(Clone, Debug, Default)]
pub(super) struct Loaded {
    pub(super) bars: MiniBars,
    /// Every line the grid's rows keep on this market.
    pub(super) lines: Vec<MarketLine>,
    /// The price a day before the load.
    pub(super) day_ago: Option<f64>,
    pub(super) price: Option<f32>,
    pub(super) tick: Option<f64>,
    /// `kline_fill::market_key` of the market, and its landing count before the rows were read: a
    /// later count means there is more to read.
    pub(super) topup: (u64, u64),
}

/// Read one market. `None` when its rows could not be read now; try again.
pub(super) fn load(job: &Job) -> Option<Loaded> {
    let tf_ms = job.rows.tf.ms();
    let now_ms = job.now_ms;
    let source = CacheSource::new(job.source.clone());
    let live_price = job.source.latest_price(job.core, &job.market).ok();
    // No address yet: nothing is stored for this market, and nothing can be asked.
    let Some((cache, exchange)) = job.source.kline_address(job.core, &job.market) else {
        return Some(Loaded {
            price: live_price,
            ..Loaded::default()
        });
    };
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
    let last = base.last().map(|b| middle(b) as f32);
    let price = live_price.or(last);
    let tick = source.price_tick(job.core, &job.market);
    let mut result = ScanResult::default();
    job.rows
        .scan(&rows, now_ms, price.map(f64::from), tick, &mut result);
    if job.ask {
        let windows = rows.missing(tf_ms, series_from, now_ms);
        let asked = request_missing(&cache, &exchange, &job.market, &windows);
        crate::diag::bump_by(&crate::diag::LEVEL_TOPUP, asked as u64);
    }
    let bars = rows.bars(tf_ms, series_from, now_ms);
    Some(Loaded {
        // A price from the tape moves the forming bar; one read out of the bars is in them.
        bars: match live_price {
            Some(price) => bars.with_price(price, tf_ms, now_ms),
            None => bars,
        },
        lines: result.market_lines(),
        day_ago: price_at(&base, now_ms - DAY_MS),
        price,
        tick,
        topup: (key, landed),
    })
}

/// A bar's close, or the middle of its range where only the ring stands for it.
fn middle(b: &ChartCandle) -> f64 {
    match b.close.is_finite() {
        true => f64::from(b.close),
        false => (f64::from(b.high) + f64::from(b.low)) / 2.0,
    }
}
