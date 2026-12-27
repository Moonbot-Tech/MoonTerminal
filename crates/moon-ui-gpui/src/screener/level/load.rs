//! What one cell shows, read off the UI thread: its bars, its lines, the price a day ago — and the
//! two ways the grid asks for the history it lacks: a cell for the bars it draws, at once, and
//! [`PoolTopUp`] for the coins it chooses from, one at a time per host.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use moon_chart::auto_figures::scan::{MarketLine, ScanResult};
use moon_core::config::auto_figures::LEVEL_TAB_LOOKBACK;
use moon_core::market::kline_cache::{KIND_5M_MS, KlineCache};
use moon_core::market::kline_fill::{self, FillWindow, Priority};
use moon_core::market::mini_bars::{
    MiniBars, Need, background_route, is_answered, pause_after, price_at, price_of, request_missing,
};
use moon_core::market::{ChartCandle, MarketDataSource};
use moon_core::session::CoreId;

use super::scan::{TfRows, day_lacks, day_listing, read_span_ms};
use super::source::{CacheSource, ScanSource};

/// Bars a cell holds, whichever part of them it shows: the series a zoom out and a pan reach, and
/// the window its history is topped up in: as many as the shipped rows look for levels in, so the
/// level a coin was picked for is on its chart.
pub(super) const SERIES_BARS: i64 = LEVEL_TAB_LOOKBACK as i64;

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
    /// How soon that history is asked for.
    pub(super) priority: Priority,
    /// The bars the cell shows of the same market and timeframe, empty before its first read.
    pub(super) held: Arc<[ChartCandle]>,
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
    /// The history the bars lacked when the coin came into the cell, or the tab back on screen, has
    /// been answered for; what comes after that the terminal receives itself, and a quiet hour in it
    /// is not asked about.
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
    let native: Vec<(u32, i64)> = job
        .rows
        .native_spans(SERIES_BARS)
        .into_iter()
        .map(|(kind_min, span_ms)| (kind_min, now_ms - span_ms))
        .collect();
    let mut rows = source.read_rows(job.core, &exchange, &job.market, &native, from, now_ms)?;
    if tf_ms < KIND_5M_MS {
        // The live price made the last one or two of them: they were not read whole.
        rows.keep_minutes(&job.held[..job.held.len().saturating_sub(2)]);
    }
    let recorded_to = rows.real.last().map_or(from, |b| b.t_open_ms as i64 + 1);
    rows.add_live(
        job.source
            .live_rows(job.core, &job.market, recorded_to, now_ms),
    );
    let base = rows.base();
    let price = live_price.or_else(|| Some(price_of(base.last()?)? as f32));
    let tick = source.price_tick(job.core, &job.market);
    let mut result = ScanResult::default();
    let listed = day_listing(&rows, &job.rows.rows, &exchange, &job.market, now_ms);
    job.rows.scan(
        &rows,
        now_ms,
        (price.map(f64::from), tick),
        listed,
        &mut result,
    );
    let settled = !job.ask || {
        let mut windows = rows.missing(&base, tf_ms, series_from, now_ms, Need::Candles);
        // The days a month's, a year's or all history's high and low are read from, which no
        // series of the cell holds.
        windows.extend(
            day_lacks(&rows, &job.rows.rows, &exchange, &job.market, now_ms)
                .into_iter()
                .map(|lack| lack.window),
        );
        let topup = request_missing(&cache, &exchange, &job.market, &windows, job.priority);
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

/// How long a request holds up the next one, ms: an attempt lasts a minute at most, and one still out
/// after it as a rule waits outside the queue for another. Where it is the queue that is slow,
/// [`MAX_OUT`] is what the pool puts into it.
const ATTEMPT_MS: i64 = 60_000;

/// Requests per host that may be out at once, all but the newest waiting for another attempt.
const MAX_OUT: usize = 4;

/// The history one market lacks for the levels looked for in it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Lack {
    /// The cache's exchange key.
    pub(super) exchange: String,
    pub(super) market: String,
    pub(super) window: FillWindow,
}

impl Lack {
    /// The market and the kind, as what was given up on is remembered.
    fn key(&self) -> (u64, u32) {
        let market = kline_fill::market_key(&self.exchange, &self.market);
        (market, self.window.kind_min)
    }
}

/// A [`Lack`] the service has taken.
struct Sent {
    lack: Lack,
    at_ms: i64,
    /// The market's landing count before the request.
    landed: u64,
}

/// Brings the history the ranked coins lack, one request at a time.
///
/// A host has one queue for every chart of the terminal, and neither a chart nor
/// a cell may wait behind a list of coins nobody looks at. So a request goes out only when the one
/// before it is done or waits for another attempt, and only after the pause its host's budget asks for
/// ([`pause_after`]): whatever a chart asks meanwhile has one request of these before it, and never
/// more than [`MAX_OUT`]. Driven by the page's pulse: with the tab hidden nothing is sent.
///
/// What was answered the service knows. What it gave up on, or was answered with nothing, is
/// remembered here for as long as the page lives: a chart keeps trying for the coin it shows, a list
/// of a hundred would never end.
#[derive(Default)]
pub(super) struct PoolTopUp {
    hosts: HashMap<&'static str, HostQueue>,
    landed: bool,
}

#[derive(Default)]
struct HostQueue {
    /// Best coins first.
    wanted: VecDeque<Lack>,
    out: Vec<Sent>,
    next_ms: i64,
    given_up: HashSet<(u64, u32)>,
}

impl PoolTopUp {
    /// Replace waiting requests without resetting each host's pace or in-flight work.
    pub(super) fn want(&mut self, lacks: Vec<Lack>) {
        for queue in self.hosts.values_mut() {
            queue.wanted.clear();
        }
        for lack in lacks {
            let Some(route) = background_route(&lack.exchange) else {
                continue;
            };
            let queue = self.hosts.entry(route.host()).or_default();
            let key = lack.key();
            if !queue.given_up.contains(&key)
                && !queue.out.iter().any(|sent| sent.lack.key() == key)
            {
                queue.wanted.push_back(lack);
            }
        }
    }

    /// Whether any market got bars since the last call.
    pub(super) fn take_landed(&mut self) -> bool {
        std::mem::take(&mut self.landed)
    }

    /// One second passed: see what has come, and send the next request when its time is.
    pub(super) fn pulse(&mut self, service: &dyn Service, now_ms: i64) {
        for queue in self.hosts.values_mut() {
            queue.pulse(service, now_ms, &mut self.landed);
        }
    }
}

impl HostQueue {
    fn pulse(&mut self, service: &dyn Service, now_ms: i64, any_landed: &mut bool) {
        for at in (0..self.out.len()).rev() {
            if service.in_flight(&self.out[at].lack) {
                continue;
            }
            let Sent { lack, landed, .. } = self.out.swap_remove(at);
            let brought = service.landed(&lack) != landed;
            *any_landed |= brought;
            if !brought || !service.answered(&lack) {
                self.given_up.insert(lack.key());
            }
        }
        let busy = self.out.iter().any(|sent| now_ms < sent.at_ms + ATTEMPT_MS);
        if busy || self.out.len() >= MAX_OUT || now_ms < self.next_ms {
            return;
        }
        while let Some(lack) = self.wanted.pop_front() {
            let landed = service.landed(&lack);
            if !service.ask(&lack) {
                // The cell of the same coin had it answered. Or the service has no place for it now,
                // or waits before it tries again: then the others have their turn first.
                if service.answered(&lack) {
                    continue;
                }
                self.wanted.push_back(lack);
                return;
            }
            self.next_ms = now_ms + pause_after(&lack.exchange, lack.window);
            self.out.push(Sent {
                lack,
                at_ms: now_ms,
                landed,
            });
            return;
        }
    }
}

/// What [`PoolTopUp`] needs of the top-up service; the tests put one of their own in its place.
pub(super) trait Service {
    /// Whether a request for this market and kind is queued, being worked on or waiting for another
    /// attempt.
    fn in_flight(&self, lack: &Lack) -> bool;
    /// Whether there is nothing more to wait for.
    fn answered(&self, lack: &Lack) -> bool;
    /// How many times bars have come for the market.
    fn landed(&self, lack: &Lack) -> u64;
    /// Ask for it; whether a request was queued.
    fn ask(&self, lack: &Lack) -> bool;
}

/// The charts' own service, storing into the terminal's cache.
impl Service for KlineCache {
    fn in_flight(&self, lack: &Lack) -> bool {
        kline_fill::shared().in_flight(&lack.exchange, &lack.market, lack.window.kind_min)
    }

    fn answered(&self, lack: &Lack) -> bool {
        is_answered(&lack.exchange, &lack.market, lack.window)
    }

    fn landed(&self, lack: &Lack) -> u64 {
        kline_fill::shared().landed(lack.key().0)
    }

    fn ask(&self, lack: &Lack) -> bool {
        let window = [lack.window];
        let topup = request_missing(
            self,
            &lack.exchange,
            &lack.market,
            &window,
            Priority::Background,
        );
        let queued = topup.queued;
        crate::diag::bump_by(&crate::diag::LEVEL_POOL_TOPUP, queued as u64);
        queued > 0
    }
}

#[cfg(test)]
mod tests;
