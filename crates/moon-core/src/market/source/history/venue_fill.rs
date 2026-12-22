//! Asking the venue for the holes an open chart draws ([`crate::market::kline_fill`]).
//!
//! The chart looks at its holes when its composition changed — the series layout or the cache
//! rows — and again every [`RECHECK`], and only once its identity has settled and its cache prefix
//! is in: a hole seen before the core's deep ring and the cache answered is not missing history,
//! only history not read yet. The one exception is a hole older than any ring of the core reaches
//! ([`core_reach_ms`]): nothing but the venue closes it, so it is asked as soon as the cache prefix
//! is in, without the settle wait. The periodic look is what re-asks a window the service turned away
//! (its queue was full) or gave up on (its retry wait ran out); the service's memo makes every
//! other look free of requests. What the venue sends lands in the shared kline cache;
//! [`venue_fill_landed`] then makes the chart re-read its prefix, the same path every other
//! cached row takes.
//!
//! A chart only reads its history when its data signature moves, and a quiet market's may not
//! move for minutes. [`ChartHistoryCursor::venue_fill_wake`] is the term the chart mixes into that
//! signature so a landing, the end of the settle wait and each periodic look get a read.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::ChartHistoryCursor;
use crate::market::kline_cache::KlineCache;
use crate::market::kline_fill::{self, RECENT_GUARD_MS, holes_in, plan_fill};
use crate::venue::Venue;

/// How long a chart's identity must hold before its holes within the core's reach count; those
/// beyond it ([`core_reach_ms`]) count at once.
///
/// The core's deep ring and the cache prefix normally arrive within a second of opening a chart.
const SETTLE: Duration = Duration::from_secs(5);

/// How often a settled chart looks at its holes again without a composition change.
const RECHECK: Duration = Duration::from_secs(60);

/// Slack on [`RECHECK`]: the wake tick is aligned to the wall-clock period while the look is timed
/// from the last one, so a read landing a few milliseconds early must still count as due.
const RECHECK_SLACK: Duration = Duration::from_secs(2);

/// How long the one-second wake lasts at most. A chart that stops reaching the look while it
/// settles (its timeframe moved under a minute, its venue became unknown) must not keep reading
/// every second.
const SETTLE_WAKE: Duration = Duration::from_secs(15);

/// Bars of its own kind the core's deep ring answers a chart with (`request_coin_card`).
const CORE_RING_BARS: i64 = 500;

/// How far back the core's 5-minute ring reaches (~41.6 hours), rounded up.
const CORE_5M_REACH_MS: i64 = 42 * 3_600_000;

/// How far back from now the core's own rings can still fill a chart of this kind.
///
/// [`SETTLE`] waits for those rings so a stretch they are about to fill is not asked of the venue.
/// A hole older than this is out of their reach: no answer of the core will close it, so waiting
/// only leaves the chart torn for the length of the wait after every timeframe switch.
fn core_reach_ms(native_kind_min: u32) -> i64 {
    (CORE_RING_BARS * native_kind_min as i64 * 60_000).max(CORE_5M_REACH_MS)
}

/// One chart's top-up bookkeeping, kept in its [`ChartHistoryCursor`].
#[derive(Default)]
pub(crate) struct VenueFill {
    /// `(exchange key, market, native kind)` the chart showed, and since when.
    identity: Option<(String, String, u32, Instant)>,
    /// [`kline_fill::market_key`] of `identity`.
    market_key: u64,
    /// `coarse_fill_key` the holes were last looked at for, and when.
    checked: Option<((u64, u64), Instant)>,
    /// The service's process-wide landing counter at the last look.
    seen_any: u64,
    /// This market's landing counter at the last look.
    seen_market: u64,
    /// The process-wide landing counter [`ChartHistoryCursor::venue_fill_wake`] last saw, and
    /// this market's counter read then: the keyed lookup runs only on a frame after a landing
    /// anywhere. Atomics because the wake is computed through a shared reference.
    wake_any: AtomicU64,
    /// This market's landing counter as of `wake_any`.
    wake_mine: AtomicU64,
    /// Whether the holes beyond the core's reach were already asked for while the current
    /// identity settles.
    early_asked: bool,
}

/// What one chart is and where its bars go.
pub(super) struct VenueFillTarget<'a> {
    /// The local cache; none means nothing to fill into.
    pub(super) cache: Option<&'a KlineCache>,
    /// The cache's exchange key for the chart's provider.
    pub(super) exchange: Option<&'a str>,
    /// The provider's venue; one this build cannot identify asks nothing.
    pub(super) venue: Option<Venue>,
    /// Exchange-native market name.
    pub(super) market: &'a str,
    /// The kind the chart's cache read uses.
    pub(super) native_kind_min: u32,
    /// The chart's timeframe.
    pub(super) series_tf_ms: i64,
    /// Left edge of the history the chart holds.
    pub(super) floor_ms: i64,
}

impl ChartHistoryCursor {
    /// A value that changes whenever this chart should read its history for the venue top-up.
    ///
    /// It moves when a top-up for THIS chart's market lands, every second while the chart waits
    /// out [`SETTLE`] (for at most [`SETTLE_WAKE`]), and every [`RECHECK`] after that. Mixed into
    /// the chart's history signature, so the read happens on a quiet market too — and a landing
    /// for another market costs this chart nothing.
    ///
    /// Args:
    ///     now_ms: The frame's clock, in milliseconds.
    pub fn venue_fill_wake(&self, now_ms: f64) -> u64 {
        let fill = &self.venue_fill;
        let settling = fill.checked.is_none()
            && fill
                .identity
                .as_ref()
                .is_some_and(|(.., since)| since.elapsed() < SETTLE_WAKE);
        let period_ms = match settling {
            true => 1_000.0,
            false => RECHECK.as_millis() as f64,
        };
        let tick = (now_ms / period_ms) as u64;
        let service = kline_fill::shared();
        let any = service.landed_any();
        if fill.wake_any.load(Ordering::Relaxed) != any {
            fill.wake_any.store(any, Ordering::Relaxed);
            fill.wake_mine
                .store(service.landed(fill.market_key), Ordering::Relaxed);
        }
        fill.wake_mine
            .load(Ordering::Relaxed)
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            ^ tick
    }
}

/// Whether a top-up stored bars for this market since this chart last looked.
///
/// One atomic load on a frame where nothing landed anywhere; the keyed lookup only after one did.
pub(super) fn venue_fill_landed(
    cursor: &mut ChartHistoryCursor,
    exchange: &str,
    market: &str,
) -> bool {
    let fill = kline_fill::shared();
    let any = fill.landed_any();
    if any == cursor.venue_fill.seen_any {
        return false;
    }
    cursor.venue_fill.seen_any = any;
    let mine = fill.landed(kline_fill::market_key(exchange, market));
    if mine == cursor.venue_fill.seen_market {
        return false;
    }
    cursor.venue_fill.seen_market = mine;
    true
}

/// Asks the venue for the holes this chart draws: on a new composition or every [`RECHECK`],
/// after it settled — and, once per identity, the holes beyond [`core_reach_ms`] before that.
pub(super) fn request_venue_fill(cursor: &mut ChartHistoryCursor, target: &VenueFillTarget<'_>) {
    let (Some(cache), Some(exchange), Some(venue)) = (target.cache, target.exchange, target.venue)
    else {
        return;
    };
    let now = Instant::now();
    let since = match &cursor.venue_fill.identity {
        Some((e, m, k, since))
            if e == exchange && m == target.market && *k == target.native_kind_min =>
        {
            *since
        }
        _ => {
            cursor.venue_fill.identity = Some((
                exchange.to_string(),
                target.market.to_string(),
                target.native_kind_min,
                now,
            ));
            cursor.venue_fill.market_key = kline_fill::market_key(exchange, target.market);
            // The wake re-reads this market's counter on its next frame.
            cursor
                .venue_fill
                .wake_any
                .store(u64::MAX, Ordering::Relaxed);
            cursor.venue_fill.checked = None;
            cursor.venue_fill.early_asked = false;
            return;
        }
    };
    if cursor.cache_pending.is_some() || cursor.cache_kind != Some(target.native_kind_min) {
        return;
    }
    let Some(key) = cursor.coarse_fill_key else {
        return;
    };
    // While the identity settles, the holes no ring of the core can reach are asked at once, and
    // once; the stretch the core may still fill waits out SETTLE as before. The service's memo
    // keeps the later full look from asking those windows again.
    if now.duration_since(since) < SETTLE {
        if !cursor.venue_fill.early_asked {
            cursor.venue_fill.early_asked = true;
            let now_ms = crate::util::time::now_unix_ms_i64();
            let hi_ms = now_ms - core_reach_ms(target.native_kind_min);
            ask_holes(cursor, target, cache, exchange, venue, hi_ms, now_ms);
        }
        return;
    }
    let due = cursor
        .venue_fill
        .checked
        .is_none_or(|(seen, at)| seen != key || now.duration_since(at) + RECHECK_SLACK >= RECHECK);
    if !due {
        return;
    }
    cursor.venue_fill.checked = Some((key, now));
    let now_ms = crate::util::time::now_unix_ms_i64();
    ask_holes(
        cursor,
        target,
        cache,
        exchange,
        venue,
        now_ms - RECENT_GUARD_MS,
        now_ms,
    );
}

/// Asks the venue for the chart's holes between its floor and `hi_ms`.
fn ask_holes(
    cursor: &ChartHistoryCursor,
    target: &VenueFillTarget<'_>,
    cache: &KlineCache,
    exchange: &str,
    venue: Venue,
    hi_ms: i64,
    now_ms: i64,
) {
    if now_ms <= 0 || target.floor_ms >= hi_ms {
        return;
    }
    let holes = holes_in(
        &cursor.coarse_fill,
        target.series_tf_ms,
        target.floor_ms,
        hi_ms,
    );
    let fill = kline_fill::shared();
    for window in plan_fill(&holes, target.native_kind_min, target.series_tf_ms, now_ms) {
        fill.request(
            cache,
            exchange,
            venue,
            target.market,
            window,
            kline_fill::Priority::Now,
        );
    }
}
