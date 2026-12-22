//! One paged walk over a venue's public kline endpoint, under the shared host gate.
//!
//! Two callers page klines from the same public endpoints: the trade window
//! (the host replay worker) and the chart's history top-up (the kline fill worker). Both must
//! obey the same page protocol against [`ReplayGate`] — a fresh claim before every later page, the
//! weighted pace before every send, each response's headers absorbed, and the host's refusal
//! history cleared only once the venue has answered — because the gate's budget is the user's ONE
//! IP budget per host, whoever spends it. That protocol lives here once; each caller only maps
//! the [`WalkEnd`] onto its own vocabulary.
//!
//! The OPENING claim is the caller's: the trade window answers a refusal there with the claim's
//! own wait, before it has decided anything else about the request.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::gate::{NoticeEffect, Priority, ReplayGate, absorb_notice};
use super::rest;
use super::venue_caps::KlineRoute;
use crate::candles::ChartCandle;

/// What one walk fetched and how it ended.
///
/// The rows of every page that answered are kept whatever ended the walk: they were paid for, and
/// a caller that can use a partial window (the chart's top-up) stores them, while one that cannot
/// (the trade window) ignores them on every ending but [`WalkEnd::Done`] and
/// [`WalkEnd::Cancelled`].
#[derive(Debug)]
pub struct KlineWalk {
    /// Bars of every answered page, in page order (each page ascending).
    pub rows: Vec<ChartCandle>,
    /// How many leading spans answered; the next one is where a retry would start.
    pub answered: usize,
    /// Whether any request went out: one the gate held back says nothing of the venue.
    pub sent: bool,
    /// Why the walk stopped.
    pub end: WalkEnd,
}

/// Why a walk stopped.
#[derive(Debug, PartialEq, Eq)]
pub enum WalkEnd {
    /// Every span answered.
    Done,
    /// The caller's cancel flag stopped it before the last span.
    Cancelled,
    /// The deadline passed before the next page was sent.
    Overdue,
    /// The gate refused a page or the venue throttled; [`ReplayGate::refused_for`] names
    /// the wait.
    RateLimited,
    /// The venue refused the range as older than it keeps.
    OutOfRetention,
    /// The venue does not list this market.
    UnknownSymbol,
    /// A transport, service or request failure, with its diagnostic.
    Failed(String),
}

/// Walk `spans` in order, one request per span, until done, cancelled, overdue or refused.
///
/// Args:
///     agent: Shared HTTPS client ([`rest::agent`]).
///     gate: The process-wide host gate.
///     priority: Who the candles are for.
///     route: Venue endpoint family.
///     kind_min: Bar length in minutes, as [`rest::fetch_klines`] takes it.
///     market: Exchange-native market name.
///     category: Bybit product category; ignored elsewhere.
///     spans: Inclusive `(from_ms, to_ms)` pages, each within [`KlineRoute::page_bars`].
///     asked_at: When the caller's opening claim was granted; a venue answer clears refusals
///         recorded before it.
///     deadline: No page is sent at or after this instant.
///     cancel: Checked before every page.
///
/// Returns:
///     The rows fetched and the walk's ending, see [`KlineWalk`].
#[allow(clippy::too_many_arguments)] // every argument is one part of the walk; a struct would only rename them
pub fn walk_klines(
    agent: &ureq::Agent,
    gate: &ReplayGate,
    priority: Priority,
    route: KlineRoute,
    kind_min: u32,
    market: &str,
    category: Option<&str>,
    spans: &[(i64, i64)],
    asked_at: Instant,
    deadline: Instant,
    cancel: &AtomicBool,
) -> KlineWalk {
    let rows_of = |from_ms, to_ms| span_rows(route, kind_min, from_ms, to_ms);
    walk_klines_with(
        gate,
        (priority, route.host(), route.page_interval()),
        |from_ms, to_ms| route.weight_of(rows_of(from_ms, to_ms)),
        spans,
        asked_at,
        deadline,
        cancel,
        |from_ms, to_ms| {
            rest::fetch_klines(
                agent,
                route,
                kind_min,
                market,
                category,
                from_ms,
                to_ms,
                route.limit_for(rows_of(from_ms, to_ms)),
            )
        },
    )
}

/// The most candles of `kind_min` minutes that can open inside the inclusive span, and never more
/// than one page of `route` holds.
pub fn span_rows(route: KlineRoute, kind_min: u32, from_ms: i64, to_ms: i64) -> usize {
    let bars = (to_ms - from_ms).max(0) / (i64::from(kind_min.max(1)) * 60_000) + 1;
    usize::try_from(bars).map_or(route.max_rows(), |bars| bars.min(route.max_rows()))
}

/// Walk candle pages through a supplied transport while keeping admission and pacing in one place.
/// `weight` is what the page over a span spends.
#[allow(clippy::too_many_arguments)] // as in `walk_klines`
pub(super) fn walk_klines_with(
    gate: &ReplayGate,
    (priority, host, floor): (Priority, &'static str, Duration),
    weight: impl Fn(i64, i64) -> u32,
    spans: &[(i64, i64)],
    asked_at: Instant,
    deadline: Instant,
    cancel: &AtomicBool,
    mut fetch: impl FnMut(i64, i64) -> Result<Vec<ChartCandle>, rest::FetchError>,
) -> KlineWalk {
    let mut rows: Vec<ChartCandle> = Vec::new();
    let mut answered = 0usize;
    let mut sent = false;
    let end = 'walk: {
        for (index, (from_ms, to_ms)) in spans.iter().copied().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                // Whatever was fetched is still worth merging into the shared cache, so stop here
                // rather than discarding a page already paid for.
                break 'walk WalkEnd::Cancelled;
            }
            if Instant::now() >= deadline {
                return KlineWalk {
                    rows,
                    answered,
                    sent,
                    end: WalkEnd::Overdue,
                };
            }
            // The opening claim is the caller's. A later page looks again: the previous response,
            // or another lane of this host, may have stopped it since. And every page once it had
            // its turn, which can be a while.
            let closed = || gate.claim(host, Instant::now()).is_err();
            let stopped = (index > 0 && closed()) || {
                gate.pace_as(priority, host, floor, weight(from_ms, to_ms));
                closed()
            };
            if stopped {
                return KlineWalk {
                    rows,
                    answered,
                    sent,
                    end: WalkEnd::RateLimited,
                };
            }
            sent = true;
            let failed = match fetch(from_ms, to_ms) {
                Ok(page) => {
                    rows.extend(page);
                    answered = index + 1;
                    // Record the header. The next iteration's claim is what refuses another page,
                    // including when a stop was already in force and this call did not install a
                    // new one. The last page is kept: it was already paid for.
                    let _ = absorb_notice(gate, host);
                    continue;
                }
                Err(rest::FetchError::OutOfRetention) => WalkEnd::OutOfRetention,
                Err(rest::FetchError::UnknownSymbol) => {
                    // The venue ANSWERED; it simply does not list this symbol, and a refusal on
                    // record for the host is stale. A weight header on that answer can still stop
                    // the host for every other market that shares it.
                    gate.clear(host, asked_at);
                    let _ = absorb_notice(gate, host);
                    WalkEnd::UnknownSymbol
                }
                Err(rest::FetchError::Throttled { diagnostic, .. }) => {
                    let _ = absorb_notice(gate, host);
                    log::warn!(target: "moon_core::market::trade_replay::kline_walk", "[x] klines {diagnostic} on {host}");
                    WalkEnd::RateLimited
                }
                Err(rest::FetchError::Transient(diagnostic)) => {
                    // A 5xx that already reports the IP over 75% waits out the minute. Anything
                    // else is the curve: the venue's own failure is what starts the backoff.
                    match absorb_notice(gate, host) {
                        NoticeEffect::WeightStop | NoticeEffect::Throttled => WalkEnd::RateLimited,
                        NoticeEffect::None => {
                            gate.refuse(host, Instant::now());
                            WalkEnd::Failed(diagnostic)
                        }
                    }
                }
                Err(rest::FetchError::RequestFault(diagnostic)) => {
                    match absorb_notice(gate, host) {
                        NoticeEffect::WeightStop | NoticeEffect::Throttled => WalkEnd::RateLimited,
                        NoticeEffect::None => WalkEnd::Failed(diagnostic),
                    }
                }
            };
            return KlineWalk {
                rows,
                answered,
                sent,
                end: failed,
            };
        }
        WalkEnd::Done
    };
    // The venue answered, so its refusal history is stale whatever the rows say.
    gate.clear(host, asked_at);
    KlineWalk {
        rows,
        answered,
        sent,
        end,
    }
}
