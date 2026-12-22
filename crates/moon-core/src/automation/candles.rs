//! Candle history for the AI tool `market_candles`.
//!
//! # Where the bars come from
//!
//! The same place the terminal's chart tops its history up from: the venue's PUBLIC kline REST,
//! through [`crate::market::kline_fill`] — a queue per host, the process-wide per-host gate
//! ([`crate::market::trade_replay::gate`], which keeps background requests to a fifth of the limit
//! beside a core on the same address, and for Binance stops at 75% of the IP's reported weight), the
//! venue's page size and depth limit, and a memo of every window already asked. The core is
//! never asked: its `GetCoinCardCandles` spends the core's own exchange weight and moves the ONE
//! candle timeframe a core holds, under any chart the terminal has open on it.
//!
//! # Where they are kept
//!
//! In the terminal's own [`KlineCache`] format (`klines.sqlite`, its retention per kind), which the
//! host lends (`moon_ai::mcp::Host::candles`): in the terminal it is the charts' one open copy; on a
//! station it is opened once and lazily (`moon_ai::mcp::candle_cache`) and shared with the Telegram Mini App tick
//! chart's minute history (`moon-tg` `mini_app/history.rs`), which fills its kind-1 rows through
//! the same [`crate::market::kline_fill`]. A call reads that copy first and asks the venue only for the
//! bars it lacks ([`fill_window`]); what the venue sends is stored where the copy has nothing
//! (`fill_missing_confirmed`), so a repeated question costs no request at all, and the memo keeps a
//! window the venue answered with nothing (a quiet market) from being asked again in this process.
//!
//! # What one call may cost
//!
//! [`plan`] bounds it before anything is read: at most [`MAX_MARKETS`] markets, at most
//! [`MAX_ROWS_PER_MARKET`] bars each and [`MAX_ROWS_TOTAL`] for the whole batch, so a call is at most
//! a handful of venue pages per market, and its answer stays far inside the tool's response
//! budget. Only CLOSED bars are planned: the forming bar would be marked asked in the memo while
//! never stored, and stay a hole for the life of the process.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

use crate::market::candles::ChartCandle;
use crate::market::kline_cache::KlineCache;
use crate::market::kline_fill::{self, FillWindow, holes_in};
use crate::market::trade_replay::venue_caps::kline_route;
use crate::session::SessionManager;
use crate::venue::Venue;

#[cfg(test)]
mod tests;

/// The intervals the tool offers and their kind in minutes: exactly the kinds every public route
/// serves and the cache keeps (`rest::*::bar_token`, `kline_cache::retention_days`).
pub const INTERVALS: [(&str, u32); 6] = [
    ("1m", 1),
    ("5m", 5),
    ("30m", 30),
    ("1h", 60),
    ("4h", 240),
    ("1d", 1440),
];

/// Markets one call may name.
pub const MAX_MARKETS: usize = 10;

/// Bars one market may return in one call.
pub const MAX_ROWS_PER_MARKET: usize = 1_000;

/// Bars one call may return across all its markets: about 160 KB of JSON, well inside the tool's
/// response budget, and a size a model can still read.
pub const MAX_ROWS_TOTAL: usize = 2_000;

/// Bars per market when the caller names no limit.
pub const DEFAULT_LIMIT: usize = 200;

/// Between two looks at whether the asked windows settled.
const POLL: Duration = Duration::from_millis(200);

/// Bytes one stored bar may cost on disk: a 28-byte row, doubled for the WAL and the rewrite of
/// its day's chunk. An estimate for the disk-reserve check, not an accounting.
const STORED_BAR_BYTES: u64 = 56;

/// The column order of every row in the answer.
///
/// `volume` is the venue's own volume figure — base coins, but CONTRACTS on Binance COIN-M
/// (`rest/binance.rs`) — and `quote_volume` is turnover in the quote currency, estimated where the
/// venue sends none and `0` where it is unknown (`ChartCandle::quote_volume`). The names say no
/// more than that on purpose; the tool's description says the rest.
pub const COLUMNS: [&str; 7] = [
    "open_time_ms",
    "open",
    "high",
    "low",
    "close",
    "volume",
    "quote_volume",
];

/// The kind in minutes for an interval name from [`INTERVALS`].
pub fn kind_min(interval: &str) -> Result<u32> {
    INTERVALS
        .iter()
        .find(|(name, _)| *name == interval)
        .map(|(_, kind)| *kind)
        .with_context(|| format!("unknown interval {interval}"))
}

/// The bars one call covers: the same window for every market of the batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Bar length in minutes.
    pub kind_min: u32,
    /// Open time of the first bar, aligned to the kind.
    pub from_ms: i64,
    /// End of the last bar (exclusive), aligned to the kind and never past the last closed bar.
    pub to_ms: i64,
    /// Bars per market after the batch cap.
    pub limit: usize,
    /// Where the next page starts when the caller's range held more than `limit` bars.
    pub next_from_ms: Option<i64>,
}

impl Plan {
    /// Bar length in milliseconds.
    pub fn kind_ms(&self) -> i64 {
        self.kind_min as i64 * 60_000
    }

    /// How many bars the window spans.
    pub fn bars(&self) -> usize {
        ((self.to_ms - self.from_ms) / self.kind_ms()).max(0) as usize
    }
}

/// `ms` rounded up to a multiple of `step`, saturating rather than wrapping at the type's edge.
fn align_up(ms: i64, step: i64) -> i64 {
    let down = ms.div_euclid(step).saturating_mul(step);
    if ms.rem_euclid(step) == 0 {
        down
    } else {
        down.saturating_add(step)
    }
}

/// The oldest bar open the station still fetches for a kind: one day inside the cache's retention
/// (`kline_cache::retention_days`), so a bar fetched now is not one the next start deletes and the
/// start after that fetches again — the margin `kline_fill::RECENT_5M_DAYS` keeps for the chart.
pub fn keep_from(kind_min: u32, now_ms: i64) -> i64 {
    const DAY_MS: i64 = 86_400_000;
    let days = crate::market::kline_cache::retention_days(kind_min) - 1;
    now_ms.saturating_sub(days.saturating_mul(DAY_MS))
}

/// Plans one call's window: closed bars only, capped per market and per batch.
///
/// Bars are selected by open time: `from_ms <= open < to_ms`. Without `from_ms` the call returns
/// the newest `limit` closed bars up to `to_ms`; with it, the oldest `limit` from `from_ms`, and
/// `next_from_ms` says where the rest starts.
///
/// Args:
///     kind_min: Bar length in minutes, from [`kind_min`].
///     from_ms: First open time wanted, Unix milliseconds.
///     to_ms: Open times wanted are below this; absent means now.
///     limit: Bars per market the caller asked for.
///     markets: How many markets the call names.
///     now_ms: Current Unix time.
///
/// Returns:
///     The plan, or an error naming what to change.
pub fn plan(
    kind_min: u32,
    from_ms: Option<i64>,
    to_ms: Option<i64>,
    limit: usize,
    markets: usize,
    now_ms: i64,
) -> Result<Plan> {
    ensure!(
        (1..=MAX_MARKETS).contains(&markets),
        "name 1 to {MAX_MARKETS} markets per call"
    );
    let kind_ms = kind_min as i64 * 60_000;
    ensure!(kind_ms > 0, "unknown interval");
    // The forming bar ends after now; everything before its open is closed.
    let closed_end = now_ms.div_euclid(kind_ms) * kind_ms;
    let end = to_ms.map_or(closed_end, |to| align_up(to, kind_ms).min(closed_end));
    let limit = limit
        .clamp(1, MAX_ROWS_PER_MARKET)
        .min(MAX_ROWS_TOTAL / markets);
    let span = limit as i64 * kind_ms;
    let (from, to, next) = match from_ms {
        Some(from) => {
            let from = align_up(from, kind_ms);
            let to = from.saturating_add(span).min(end);
            (from, to, (to < end).then_some(to))
        }
        // Never before the epoch: a `to_ms` of a few bars must not plan bars that cannot exist.
        None => (end.saturating_sub(span).max(0), end, None),
    };
    if from >= to {
        bail!("no closed bar in the requested range; from_ms must be before to_ms and before now");
    }
    Ok(Plan {
        kind_min,
        from_ms: from,
        to_ms: to,
        limit,
        next_from_ms: next,
    })
}

/// The one window to ask the venue for, given what the station already holds, or `None` when it
/// holds every bar of the plan.
///
/// The envelope of the holes rather than each hole: a quiet market leaves many one-bar holes, and
/// one window is one job and a page or two, where a job per hole would be one request each. The
/// bars inside the envelope the station already has are not overwritten (`fill_missing`).
pub fn fill_window(rows: &[ChartCandle], plan: &Plan) -> Option<FillWindow> {
    let kind_ms = plan.kind_ms();
    let composed: Vec<(ChartCandle, f32)> = rows.iter().map(|row| (*row, 0.0)).collect();
    let holes = holes_in(&composed, kind_ms, plan.from_ms, plan.to_ms);
    let (first, last) = (holes.first()?, holes.last()?);
    Some(FillWindow {
        kind_min: plan.kind_min,
        from_ms: first.0.div_euclid(kind_ms) * kind_ms,
        to_ms: align_up(last.1, kind_ms),
        min_ms: kind_ms,
    })
}

/// The venue an exchange key names.
///
/// The key is `"{code}:{dex:08x}"`, spelt by `MarketDataSource::replay_address`, whose venue is
/// `venue(code)` as well — a HIP-3 DEX is its brand's venue, only its cache rows are apart.
pub fn venue_of_key(exchange_key: &str) -> Option<Venue> {
    let (code, _) = exchange_key.split_once(':')?;
    crate::venue::venue(code.parse().ok()?)
}

/// Whether the data disk can take `bytes` more and still keep its reserve — the rule the station
/// keeps its tape and archive downloads by ([`crate::disk_reserve`]). An unmeasurable disk has no
/// room: candles are a convenience, never a reason to fill a server.
pub fn disk_has_room(bytes: u64) -> bool {
    crate::disk_reserve::disk_space(&crate::config::paths::db_dir())
        .and_then(|(free, total)| crate::disk_reserve::spendable(free, total))
        .is_some_and(|room| room >= bytes)
}

/// An `f32` as the shortest decimal that reads back to it, widened to `f64` for JSON.
///
/// Widening the bits instead prints `61296.7` as `61296.69921875`: digits the cache never held.
pub fn decimal(value: f32) -> f64 {
    if !value.is_finite() {
        return 0.0;
    }
    value.to_string().parse().unwrap_or(f64::from(value))
}

/// One bar as an answer row, in [`COLUMNS`] order.
fn row(bar: &ChartCandle) -> Value {
    json!([
        bar.t_open_ms as i64,
        decimal(bar.open),
        decimal(bar.high),
        decimal(bar.low),
        decimal(bar.close),
        decimal(bar.volume),
        decimal(bar.quote_volume),
    ])
}

/// The station's bars of one market inside the plan, ascending; `None` when the cache did not
/// answer twice in a row.
fn cached(
    cache: &KlineCache,
    exchange: &str,
    market: &str,
    plan: &Plan,
) -> Option<Vec<ChartCandle>> {
    let read = || {
        cache.read_range(
            exchange,
            market,
            plan.kind_min,
            plan.from_ms,
            plan.to_ms - 1,
        )
    };
    let mut rows = read().or_else(read)?;
    rows.retain(|bar| {
        let open = bar.t_open_ms as i64;
        open >= plan.from_ms && open < plan.to_ms
    });
    rows.sort_by(|a, b| a.t_open_ms.total_cmp(&b.t_open_ms));
    Some(rows)
}

/// One market of a call, as the station's owner resolved it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Market {
    /// The core's market name.
    pub name: String,
    /// Whether the core lists it.
    pub known: bool,
    /// Whether the core runs Compact, so an unknown market is reported as not loaded rather than
    /// misspelled ([`super::missing_market`]).
    pub compact: bool,
}

impl SessionManager {
    /// Resolve where one core's candles are filed and which of `markets` the core lists.
    ///
    /// Runs on the station's owner, which holds the session; the read itself does not
    /// ([`read`]), since it may wait on the venue.
    ///
    /// Returns:
    ///     `{"exchange_key", "compact", "markets": [{"market", "known"}]}`, `compact` being whether
    ///     the core runs Compact.
    pub fn automation_candle_scope(&self, core: u64, markets: &[String]) -> Result<Value> {
        let client = self.automation_client(core)?;
        let snapshot = client.snapshot().context("snapshot unavailable")?;
        let address = self
            .market_source()
            .replay_address(core)
            .map_err(|_| anyhow::anyhow!("core has no market data yet; retry shortly"))?;
        let markets: Vec<Value> = markets
            .iter()
            .map(|name| json!({"market":name,"known":snapshot.markets().get(name).is_some()}))
            .collect();
        let compact = self.automation_compact(core) == Some(true);
        Ok(json!({"exchange_key":address.exchange_key,"compact":compact,"markets":markets}))
    }
}

/// Answer one call: the station's copy first, the venue for the bars it lacks, then the copy again.
///
/// Blocks up to `wait` for the venue; never on the station's owner thread.
///
/// Args:
///     cache: The station's candle copy.
///     exchange_key: From [`SessionManager::automation_candle_scope`].
///     markets: Likewise.
///     plan: From [`plan`].
///     room: Whether the disk can take this many more bytes; `false` reads the copy only.
///     wait: How long to wait for the venue's answer before replying with what is in.
///
/// Returns:
///     `{"markets": [...]}`, one entry per market in the caller's order.
pub fn read(
    cache: &KlineCache,
    exchange_key: &str,
    markets: &[Market],
    plan: &Plan,
    room: impl Fn(u64) -> bool,
    wait: Duration,
) -> Value {
    let venue = venue_of_key(exchange_key);
    let routed = venue.filter(|venue| kline_route(*venue).is_some());
    let fill = kline_fill::shared();
    let floor = keep_from(plan.kind_min, crate::util::time::now_unix_ms_i64());
    // Why a market's missing bars were not asked for, said in its answer.
    let mut notes: HashMap<&str, &'static str> = HashMap::new();
    // Markets this call queued windows for: the only ones it waits on. A window an earlier call
    // left waiting out its retry is reported as pending, not waited for.
    let mut asked: Vec<&Market> = Vec::new();
    for market in markets.iter().filter(|m| m.known) {
        let Some(venue) = routed else {
            notes.insert(&market.name, NO_ROUTE);
            continue;
        };
        let Some(rows) = cached(cache, exchange_key, &market.name, plan) else {
            notes.insert(&market.name, STORE_BUSY);
            continue;
        };
        let Some(mut window) = fill_window(&rows, plan) else {
            continue;
        };
        if window.from_ms < floor {
            // The bars below the floor are never asked for: whatever else stays missing, that is
            // the reason the answer gives.
            notes.insert(&market.name, TOO_OLD);
            window.from_ms = align_up(floor, plan.kind_ms());
            if window.from_ms >= window.to_ms {
                continue;
            }
        }
        let bars = ((window.to_ms - window.from_ms) / plan.kind_ms()).max(0) as u64;
        if !room(bars.saturating_mul(STORED_BAR_BYTES)) {
            notes.insert(&market.name, NO_ROOM);
            continue;
        }
        let background = kline_fill::Priority::Background;
        if fill.request(cache, exchange_key, venue, &market.name, window, background) > 0 {
            asked.push(market);
        }
    }
    let busy = |market: &Market| fill.in_flight(exchange_key, &market.name, plan.kind_min);
    let deadline = Instant::now() + wait;
    while Instant::now() < deadline && asked.iter().any(|market| busy(market)) {
        std::thread::sleep(POLL);
    }
    let answers: Vec<Value> = markets
        .iter()
        .map(|market| {
            if !market.known {
                return json!({"market":market.name,
                    "error":super::missing_market(market.compact,
                        "the core does not list this market; use its exact core name")});
            }
            let Some(rows) = cached(cache, exchange_key, &market.name, plan) else {
                return json!({"market":market.name,"error":STORE_BUSY});
            };
            let missing = plan.bars().saturating_sub(rows.len());
            let pending = busy(market);
            let mut answer = json!({"market":market.name,
                "rows":rows.iter().map(row).collect::<Vec<_>>(),
                "missing_bars":missing,"pending":pending});
            if missing > 0 && !pending {
                let note = notes.get(market.name.as_str()).copied().unwrap_or(NOT_SENT);
                answer["note"] = json!(note);
            }
            answer
        })
        .collect();
    json!({"markets":answers})
}

/// The venue has no public candle route in this build.
const NO_ROUTE: &str = "MoonStation has no public candle source for this exchange";
/// The station's candle store did not answer in time.
const STORE_BUSY: &str = "the station's candle store is busy; retry shortly";
/// The missing bars are older than the station keeps at this interval.
const TOO_OLD: &str = "older than the station keeps at this interval (1m about 29 days, 5m about 14 days); use 30m or coarser";
/// Fetching would eat into the disk reserve.
const NO_ROOM: &str = "the station's disk is at its reserve; nothing new is fetched";
/// The venue was asked (now or earlier in this process) and sent nothing for these bars.
const NOT_SENT: &str = "the exchange did not supply the missing bars: nothing traded, the market is not listed there, the range is older than the exchange serves, or it refused the station's requests for now (then a later call asks again)";
