//! The five-minute candles around what is downloaded, asked of the exchange by the charts' own
//! top-up ([`kline_fill`]): its queues, its share of the limit, its memory of what was asked.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use moon_market_record::candles::ChartCandle;
use moon_market_record::kline::cache::{KIND_5M_MS, KlineCache};
use moon_market_record::kline::fill as kline_fill;
use moon_market_record::kline::fill::{FillWindow, Priority, RETRY_AFTER, holes_in};
use moon_market_record::venue::Venue;

/// How often what was asked for is looked at.
const LOOK: Duration = Duration::from_millis(250);

/// Bars of one request: the service pages on by itself, and a stop has less to take back.
const PAGE_MS: i64 = 500 * KIND_5M_MS;

/// How long nothing may come before the exchange is taken for silent: longer than the service rests
/// after three failed tries ([`RETRY_AFTER`]) and than a queue that others have filled takes.
const PATIENCE: Duration = Duration::from_secs(300);

/// Why candles did not come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lack {
    Stopped,
    /// The exchange is not to be asked for a while: it does not answer, or has refused.
    Closed,
    /// It answers, but for these for minutes not.
    Silent,
}

/// An exchange's key, the exchange, and a market of it.
type Of<'a> = (&'a str, Venue, &'a str);

/// Bring what is missing, as far as the exchange has it.
///
/// Args:
///     holes: Half-open, on five-minute boundaries, Unix ms.
pub(super) fn top_up(
    klines: &KlineCache,
    (exchange, venue, market): Of<'_>,
    holes: &[(i64, i64)],
    stop: &AtomicBool,
) -> Result<(), Lack> {
    let service = kline_fill::shared();
    let now = crate::util::time::now_unix_ms_i64();
    // An exchange that has not got the candle just closed ready would be taken for one without it.
    let closed = (now - KIND_5M_MS).div_euclid(KIND_5M_MS) * KIND_5M_MS;
    let pages = holes.iter().flat_map(|&(from, to)| {
        let to = to.min(closed);
        let starts = (from..to).step_by(PAGE_MS as usize);
        starts.map(move |from| FillWindow {
            kind_min: 5,
            from_ms: from,
            to_ms: to.min(from + PAGE_MS),
            min_ms: KIND_5M_MS,
        })
    });
    let mut left: Vec<FillWindow> = pages.collect();
    let mut asked = Vec::new();
    // While one request is out no window counts as settled, but what is stored is counted.
    let key = kline_fill::market_key(exchange, market);
    let (mut moved, mut state) = (Instant::now(), (left.len(), service.landed(key)));
    loop {
        left.retain(|&window| !service.settled(exchange, venue, market, window));
        let now = (left.len(), service.landed(key));
        if now != state {
            (moved, state) = (Instant::now(), now);
        }
        if left.is_empty() {
            return Ok(());
        }
        let is_closed = (service.closed_for(venue))
            .is_some_and(|seconds| u64::from(seconds) >= RETRY_AFTER.as_secs());
        let is_silent = moved.elapsed() >= PATIENCE;
        let halt = match stop.load(Ordering::Relaxed) {
            true => Some(Lack::Stopped),
            false if is_closed => Some(Lack::Closed),
            false => is_silent.then_some(Lack::Silent),
        };
        if let Some(halt) = halt {
            service.withdraw(exchange, venue, market, 5, &asked);
            return Err(halt);
        }
        for &window in &left {
            let priority = Priority::Background;
            asked.extend(service.request_pieces(klines, exchange, venue, market, window, priority));
        }
        std::thread::sleep(LOOK);
    }
}

/// The candles of a stretch, fetched where the cache lacks them. Where the exchange has none either,
/// they stay missing.
pub(super) fn fives(
    klines: &KlineCache,
    of: Of<'_>,
    (from_ms, to_ms): (i64, i64),
    stop: &AtomicBool,
) -> Result<Vec<ChartCandle>, Lack> {
    let read = || {
        let rows = klines.read_range_waiting(of.0, of.2, 5, from_ms, to_ms - 1);
        rows.ok_or(Lack::Silent)
    };
    let rows = read()?;
    let wide: Vec<_> = rows.iter().map(|row| (*row, 0.0)).collect();
    let holes = holes_in(&wide, KIND_5M_MS, from_ms, to_ms);
    if holes.is_empty() {
        return Ok(rows);
    }
    top_up(klines, of, &holes, stop)?;
    read()
}
