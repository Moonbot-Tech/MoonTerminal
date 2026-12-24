//! The daily history behind the highs and lows read from daily bars — a month's, a year's, all
//! history's (`ExtremePeriod::reads_days`): asking the venue for the days a market's cache lacks, and
//! knowing where its history begins. The chart's job and the Screener's Levels tab both read it from
//! here, so a coin's month high is the same line in a cell and on its chart.
//!
//! The days come from the venue's public kline REST through the one top-up service every chart uses
//! (`moon_core::market::kline_fill`), stored as the cache's daily kind, which it keeps for ten years.
//! The core is never asked for them. The service asks each stretch of a market once per run of the
//! terminal, whoever wants it.
//!
//! # Where a market's history begins
//!
//! All history starts at the listing, and so does a month or a year that began before it. The cache
//! cannot say where the listing is: its first daily bar may just as well be where a top-up stopped.
//! What can is the venue: once it has been asked for the stretch before that bar and answered it —
//! with nothing, or the bars would now be there — it holds nothing older ([`listed_ms`]). That is
//! known for this run of the terminal only; the next one asks that stretch once again.
//!
//! Only venues whose kline archive reaches back to the listing count ([`archive_reaches_listing`]):
//! one that answers an old stretch with nothing because it no longer serves it would make a recent
//! day pass for the listing, and its low for the all-time low.

use moon_chart::auto_figures::scan::LAG_CAP_MS;
use moon_core::automation::candles::venue_of_key;
use moon_core::market::ChartCandle;
use moon_core::market::kline_cache::KlineCache;
use moon_core::market::kline_fill::{FillWindow, Priority, holes_in};
use moon_core::market::mini_bars::{is_answered, request_missing};
use moon_core::market::trade_replay::venue_caps::{KlineRoute, kline_route};

/// One UTC day, ms.
const DAY_MS: i64 = 86_400_000;

/// The cache's daily kind, in minutes.
pub(crate) const DAY_KIND_MIN: u32 = 1_440;

/// Start of the daily history a row that needs `needed_days` daily bars — today's among them — reads
/// at `now_ms`, Unix ms: the open of the oldest of them, `needed_days - 1` whole UTC days before
/// today. What the top-up asks from and the listing is judged from; the chart's job and the
/// Screener both read at least that far back, so the first day is never a hole only for being unread.
pub(crate) fn history_from_ms(needed_days: u32, now_ms: i64) -> i64 {
    let before = i64::from(needed_days.saturating_sub(1));
    now_ms.div_euclid(DAY_MS) * DAY_MS - before * DAY_MS
}

/// The window of closed days `days` (a market's closed daily bars, ascending, whatever made them —
/// the cache's daily kind or whole days of its 5-minute rows, [`moon_chart::auto_figures::scan::assemble_bars`])
/// lack from `from_ms` to today: the envelope of every missing day, aligned to UTC days, `None` when
/// none is missing. The chart's job and the Screener both find the days to ask for here.
///
/// A single missing day counts: a month, a year or all history read from these bars is nothing
/// across a day without a bar, and the 5-minute rows, which the general top-up leaves a one-day hole
/// to (`kline_fill::windows_of` asks two days at least), make no closed day older than 15 days.
pub(crate) fn missing_window(
    days: &[ChartCandle],
    from_ms: i64,
    now_ms: i64,
) -> Option<FillWindow> {
    let today = now_ms.div_euclid(DAY_MS) * DAY_MS;
    // Right after midnight yesterday may still be waiting for its last 5-minute rows
    // (`scan::LAG_CAP_MS`), and the rows bring it minutes later: not a day to ask every market for.
    let closed_to = match now_ms - today < LAG_CAP_MS {
        true => today - DAY_MS,
        false => today,
    };
    let composed: Vec<(ChartCandle, f32)> = days
        .iter()
        .filter(|b| (b.t_open_ms as i64) < today)
        .map(|b| (*b, DAY_MS as f32))
        .collect();
    let holes = holes_in(&composed, DAY_MS, from_ms, closed_to);
    let (first, last) = (holes.first()?, holes.last()?);
    Some(FillWindow {
        kind_min: DAY_KIND_MIN,
        from_ms: first.0.div_euclid(DAY_MS) * DAY_MS,
        to_ms: (last.1 + DAY_MS - 1).div_euclid(DAY_MS) * DAY_MS,
        min_ms: DAY_MS,
    })
}

/// Ask the venue for [`missing_window`] of `days`. Returns how many requests were queued: none for a
/// stretch already asked in this run.
pub(crate) fn ask_missing(
    cache: &KlineCache,
    exchange: &str,
    market: &str,
    days: &[ChartCandle],
    from_ms: i64,
    now_ms: i64,
) -> usize {
    let windows: Vec<FillWindow> = missing_window(days, from_ms, now_ms).into_iter().collect();
    request_missing(cache, exchange, market, &windows, Priority::Now).queued
}

/// The open of the market's first bar on its venue, Unix ms, when the venue is known to hold nothing
/// older (module doc): `first_ms` — the first daily bar the caller has — when it lies after `from_ms`
/// by more than a day and the venue has answered every part of `[from_ms, first_ms)` in this run.
/// `None` when that is not known, which the detectors read as "not known", never as "no listing".
pub(crate) fn listed_ms(
    exchange: &str,
    market: &str,
    first_ms: Option<f64>,
    from_ms: i64,
) -> Option<f64> {
    let first = first_ms.filter(|f| f.is_finite())?;
    let from = from_ms.div_euclid(DAY_MS) * DAY_MS;
    let first_day = (first as i64).div_euclid(DAY_MS) * DAY_MS;
    if first_day <= from + DAY_MS || moon_core::fixture::active().is_some() {
        return None;
    }
    let route = venue_of_key(exchange).and_then(kline_route)?;
    if !archive_reaches_listing(route) {
        return None;
    }
    let before = FillWindow {
        kind_min: DAY_KIND_MIN,
        from_ms: from,
        to_ms: first_day,
        min_ms: 2 * DAY_MS,
    };
    is_answered(exchange, market, before).then_some(first_day as f64)
}

/// Whether `route`'s archive reaches back to the listing, so an old stretch answered with nothing
/// means there was nothing: Binance's three kline endpoints and Bybit's, in their 5-minute bars as
/// in the daily ones. The others either keep a bounded depth or were not checked to serve a market's
/// whole history.
pub(crate) fn archive_reaches_listing(route: KlineRoute) -> bool {
    matches!(
        route,
        KlineRoute::BinanceSpot
            | KlineRoute::BinanceUsdM
            | KlineRoute::BinanceCoinM
            | KlineRoute::Bybit
    )
}

#[cfg(test)]
mod tests;
