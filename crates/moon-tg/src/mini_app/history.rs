//! The tape's minute history and the candle chart's older pages.
//!
//! A pair opened a moment ago has a tape of a few seconds. Its past is still known — the 1m
//! tab draws it — so the tick chart asks for that same series on its own route
//! (`POST /api/coin/history`) and draws it to the left of the tape: the page asks once when the
//! chart opens and about once a minute after (once more early when its tape has outrun the last
//! answer), never on the tape's half-second poll.
//!
//! A timeframe and an exclusive boundary request an older day at the selected resolution.
//! Each series uses [`coin_candles_from`] over the cache's one- or five-minute rows, then
//! the prints the host holds (the core's ring with its chart archive, or the
//! station's recorder). Minutes older than everything the host holds, and every hole of an older
//! page, are asked of the venue's public kline REST
//! ([`kline_fill`]: a queue per host, the per-host gate, its memo and its retry cap),
//! in the background, and stored in the candle cache: the terminal's market source keeps one; the
//! station lends its one `klines.sqlite` handle, shared with its AI tool `market_candles`
//! ([`TgHost::candle_cache`]). The core is never asked — its CoinCard request spends the core's own
//! exchange weight and moves the one timeframe it holds. The answer says a fill is out
//! (`pending`), and the page asks again a few seconds later to pick the bars up.

use std::sync::Arc;
use std::sync::mpsc::SyncSender;
use std::time::Instant;

use moon_core::automation::candles;
use moon_core::market::MarketDataSource;
use moon_core::market::candles::ChartCandle;
use moon_core::market::kline_cache::KlineCache;
use moon_core::market::kline_fill::{self, FillWindow};
use moon_core::telegram::web::MiniAppApiError;
use moon_core::telegram::web::dto::{CoinHistoryDto, CoinTfDto};
use moon_core::venue::Venue;

use super::charts::{
    authorize, candle_kind, chart_read, claim_pending, coin_candle_window, coin_candles_from,
    finish_grant, finish_live_read,
};
use super::trade::market_listed;
use super::{mini_access, visible_cores};
use crate::TgHost;

#[cfg(test)]
mod tests;

/// Width of one history candle.
pub(super) const HISTORY_TF_MS: i64 = 60_000;

/// Each older read can cover the widest zoom without making every poll carry a day.
const PAGE_MS: i64 = 86_400_000;

/// Keep the wall clock for retention separate from the historical read's inclusive end.
#[derive(Clone, Copy)]
struct HistoryWindow {
    from: i64,
    end: i64,
    width: i64,
    kind: u32,
    now: i64,
}

/// Without a cursor the tape retains its two-hour window. A page ends before a full bucket.
fn history_window(now: i64, page: Option<(CoinTfDto, i64)>) -> HistoryWindow {
    let (tf, before) = page.unwrap_or((CoinTfDto::M1, now));
    let (recent, width) = coin_candle_window(tf, now);
    let boundary = before.min(now).div_euclid(width) * width;
    let (from, end) = if page.is_some() {
        ((boundary - PAGE_MS).max(0), boundary - 1)
    } else {
        (recent, now)
    };
    HistoryWindow {
        from,
        end,
        width,
        kind: candle_kind(width),
        now,
    }
}

/// With no candle held at all, the venue is asked up to the last quarter-hour rather than the
/// last closed minute: that edge moves every minute, and each new minute would be a request of its
/// own for a pair the venue has nothing for either.
const EMPTY_STEP_MS: i64 = 15 * HISTORY_TF_MS;

/// Disk one stored bar may cost, for the reserve check: the estimate the station's candle tool
/// uses (`automation::candles`, a 28-byte row doubled for the WAL and the day chunk's rewrite).
const STORED_BAR_BYTES: u64 = 56;

/// Admit one history read: the grant, the core's visibility and the market's place in the core's
/// catalog are checked on the owner thread, the read runs on the executor, and the answer is
/// dropped if the grant changed meanwhile.
///
/// A market the catalog does not list is answered `MarketUnavailable` before an admission slot,
/// the read or any venue request is spent on it.
///
/// Shares the chart readers' admission budget (`mini_live_pending`), so a history read can never
/// add to the host's load beyond what four tape polls may. The host's lent candle cache is opened
/// on the executor too: its first open creates `klines.sqlite`.
pub(super) fn mini_coin_history(
    host: &mut dyn TgHost,
    chat: i64,
    core: u64,
    market: String,
    page: Option<(CoinTfDto, i64)>,
    reply: SyncSender<Result<CoinHistoryDto, MiniAppApiError>>,
) {
    let access = match authorize(host, chat, core) {
        Ok(access) => access,
        Err(error) => {
            let _ = reply.try_send(Err(error));
            return;
        }
    };
    // Before the admission slot, the read and any venue request: the page's market string is
    // otherwise free input, and an unlisted name would cost a request on the host's shared venue
    // gate and a key in `kline_fill`'s memo, which has no bound per market. Checked here on the
    // owner thread, like the trade route's market read: one catalog pass (see `market_listed`),
    // cheaper than the admission slot a garbage request would otherwise take.
    let source = host.session().market_source();
    if !market_listed(&source, core, &market) {
        log::info!(
            "[mini-chart] coin history coin={market} state=MarketUnavailable source=catalog"
        );
        let _ = reply.try_send(Err(MiniAppApiError::MarketUnavailable));
        return;
    }
    if !claim_pending(&mut host.state_mut().mini_live_pending, 4) {
        log::info!("[mini-chart] coin history state=Busy source=admission elapsed_ms=0");
        let _ = reply.try_send(Err(MiniAppApiError::Busy));
        return;
    }
    let lend = host.candle_cache();
    let service = Arc::clone(&host.state().mini_chart_jobs);
    host.spawn(Box::new(move || {
        let started = Instant::now();
        let now = moon_core::util::now_unix_ms_i64();
        let result = chart_read(|| {
            Ok(read_history(
                &source,
                core,
                &market,
                history_window(now, page),
                lend.and_then(|open| open()),
            ))
        });
        log::info!(
            "[mini-chart] coin history coin={market} bars={} pending={} elapsed_ms={}",
            result.as_ref().map_or(0, |dto| dto.candles.len()),
            result.as_ref().is_ok_and(|dto| dto.pending),
            started.elapsed().as_millis()
        );
        Box::new(move |host: &mut dyn TgHost| {
            if let Err(error) = finish_live_read(host.state_mut(), &service) {
                let _ = reply.try_send(Err(error));
                return;
            }
            let current = mini_access(host, chat);
            let visible = current.as_ref().is_some_and(|grant| {
                visible_cores(host, grant)
                    .iter()
                    .any(|(id, _, _)| *id == core)
            });
            let _ = reply.try_send(finish_grant(&access, current, visible).and(result));
        })
    }));
}

/// Where the minutes a series lacks are asked for. One implementation, the venue's REST through
/// [`kline_fill`]; the seam lets the unit tests stand a fake venue in its place.
trait TopUp {
    /// Whether a window of this market and resolution is still queued or being fetched, including one
    /// waiting for its next attempt.
    fn fetching(&self) -> bool;
    /// Whether the data disk can take `bytes` more and still keep its reserve.
    fn room(&self, bytes: u64) -> bool;
    /// Queue `window`. Never blocks on the network.
    fn ask(&self, window: FillWindow);
}

/// The venue's public kline REST through [`kline_fill`], stored into one candle cache.
struct VenueTopUp<'a> {
    kind: u32,
    cache: KlineCache,
    exchange: String,
    venue: Venue,
    market: &'a str,
}

impl TopUp for VenueTopUp<'_> {
    fn fetching(&self) -> bool {
        kline_fill::shared().in_flight(&self.exchange, self.market, self.kind)
    }

    fn room(&self, bytes: u64) -> bool {
        candles::disk_has_room(bytes)
    }

    fn ask(&self, window: FillWindow) {
        kline_fill::shared().request(
            &self.cache,
            &self.exchange,
            self.venue,
            self.market,
            window,
            kline_fill::Priority::Now,
        );
    }
}

/// Compose one window and ask the venue for what the host lacks of it ([`missing_window`]).
///
/// Args:
///     lent: The host's own candle cache when its market source keeps none (the station).
fn read_history(
    source: &MarketDataSource,
    core: u64,
    market: &str,
    window: HistoryWindow,
    lent: Option<KlineCache>,
) -> CoinHistoryDto {
    // One read of the address: the exchange key, its venue and the source's cache from one lock.
    let address = source.replay_address(core).ok();
    // The market source's own cache (the terminal) first, else the one the host lends.
    let cache = address
        .as_ref()
        .and_then(|address| address.cache.clone())
        .or(lent);
    let top_up = address.as_ref().and_then(|address| {
        Some(VenueTopUp {
            kind: window.kind,
            cache: cache.clone()?,
            exchange: address.exchange_key.clone(),
            venue: address.venue?,
            market,
        })
    });
    if window.end < window.from {
        return compose(None, Vec::new, window);
    }
    compose(
        top_up.as_ref().map(|top_up| top_up as &dyn TopUp),
        // No fallback prints: the tape's own window is the page's, and this read takes the
        // host's prints itself.
        || {
            coin_candles_from(
                source,
                cache.as_ref(),
                core,
                market,
                (window.from, window.width),
                window.end,
                &[],
            )
        },
        window,
    )
}

/// One answer: the series, any pending fill, and whether an older page can still be filled.
///
/// A window is asked only while none is in flight, so a failing venue costs [`kline_fill`]'s own
/// bounded retries ([`kline_fill::MAX_ATTEMPTS`], [`kline_fill::RETRY_AFTER`] apart at most) and never one
/// more request per page read. `in_flight` is looked at before the read as well: a fill that
/// lands between the read and a later look would otherwise answer `pending: false` with candles
/// missing the bars it just stored. Never below what the cache keeps of the requested rows
/// ([`candles::keep_from`]), and never past the disk's reserve.
fn compose(
    top_up: Option<&dyn TopUp>,
    read: impl FnOnce() -> Vec<[f64; 6]>,
    page: HistoryWindow,
) -> CoinHistoryDto {
    let before = top_up.is_some_and(|top_up| top_up.fetching());
    let candles = read();
    let step = i64::from(page.kind) * HISTORY_TF_MS;
    let floor = candles::keep_from(page.kind, page.now)
        .div_euclid(step)
        .saturating_add(1)
        .saturating_mul(step);
    let after = top_up.is_some_and(|top_up| {
        if !before && let Some(window) = missing_window(&candles, page, floor) {
            let bars = ((window.to_ms - window.from_ms) / step).max(0) as u64;
            if top_up.room(bars.saturating_mul(STORED_BAR_BYTES)) {
                top_up.ask(window);
            }
        }
        top_up.fetching()
    });
    CoinHistoryDto {
        now_ms: page.now,
        tf_ms: page.width,
        candles,
        pending: before || after,
        exhausted: page.from <= floor,
    }
}

/// The one window to ask the venue for, or `None` when the host holds all that is worth asking.
///
/// The recent window asks for its head only ([`missing_head`]). An older page asks for the envelope
/// of all its holes: the cache holds only what the host recorded while it ran, so a page can end or
/// break off in hours nobody recorded, and no tape or later read covers them. A quiet bar there
/// costs no request per read: the page is closed, and [`kline_fill`] remembers an answered window
/// for the session. The bars inside the envelope the host already has are not overwritten.
fn missing_window(candles: &[[f64; 6]], page: HistoryWindow, floor: i64) -> Option<FillWindow> {
    // With nothing held the head is the whole window, whichever it is.
    if page.end >= page.now || candles.is_empty() {
        return missing_head(candles, page, floor);
    }
    let held: Vec<(ChartCandle, f32)> = candles
        .iter()
        .map(|bar| {
            let candle = ChartCandle {
                t_open_ms: bar[0],
                ..ChartCandle::default()
            };
            (candle, 0.0)
        })
        .collect();
    let holes = kline_fill::holes_in(&held, page.width, page.from.max(floor), page.end + 1);
    let (first, last) = (holes.first()?, holes.last()?);
    Some(FillWindow {
        kind_min: page.kind,
        from_ms: first.0,
        to_ms: last.1,
        min_ms: i64::from(page.kind) * HISTORY_TF_MS,
    })
}

/// The closed minutes between the window's start and the series' first candle, or `None` when
/// the series already reaches back to the window's start.
///
/// Only the head: a hole between two candles is a minute nothing traded in, which the venue
/// cannot fill either, and asking for every quiet minute of an illiquid pair would be a request a
/// minute. The forming minute is never asked for — it is not history yet. With no candle at all
/// the window ends at the last quarter-hour ([`EMPTY_STEP_MS`]), so a pair nobody trades costs a
/// request every fifteen minutes at most, not every minute.
///
/// Paged windows already end at a closed bucket, so even an empty page can fill up to its edge.
fn missing_head(candles: &[[f64; 6]], page: HistoryWindow, floor: i64) -> Option<FillWindow> {
    let step = i64::from(page.kind) * HISTORY_TF_MS;
    let from = page.from.max(floor);
    let closed_end = page.now.div_euclid(step) * step;
    let empty_end = if page.end < page.now {
        page.end + 1
    } else {
        closed_end.div_euclid(EMPTY_STEP_MS) * EMPTY_STEP_MS
    };
    let first = candles
        .first()
        .map_or(empty_end, |bar| bar[0] as i64)
        .min(closed_end);
    (first.saturating_sub(from) >= step).then_some(FillWindow {
        kind_min: page.kind,
        from_ms: from,
        to_ms: first,
        min_ms: step,
    })
}
