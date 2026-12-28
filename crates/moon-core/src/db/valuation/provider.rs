//! HTTP adapter for public spot-candle providers.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use moon_market_record::fetch::gate::{self, ReplayGate};
use moon_market_record::fetch::rest;
use moon_market_record::fetch::single::{self, AskError, HostState};
use moon_market_record::fetch::venue_caps::KlineRoute;
use serde_json::Value;

use moon_report_model::valuation::source::{FetchFailure, SpotCandle, SpotRateSource};

#[cfg(test)]
mod tests;

/// Maximum lifetime of one Hyperliquid spot-universe snapshot.
const HYPERLIQUID_META_TTL: Duration = Duration::from_secs(5 * 60);

/// Weight Hyperliquid charges for `spotMeta`, as for every info request it names no other for.
/// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/rate-limits-and-user-limits>
const HYPERLIQUID_META_WEIGHT: u32 = 20;

/// Production HTTP implementation of the canonical spot-rate boundary.
pub(crate) struct HttpSpotRateSource {
    agent: ureq::Agent,
    /// The gate every request to an exchange goes through, charts and archives included.
    gate: &'static ReplayGate,
    /// Fetch time and Hyperliquid neutral pair to dynamic `@universe-index` mapping.
    hyperliquid_markets: Mutex<Option<(Instant, BTreeMap<String, String>)>>,
}

impl HttpSpotRateSource {
    /// Build an HTTPS-only client with a bounded global request timeout.
    ///
    /// Returns:
    ///     Public-market-data client suitable for the dedicated valuation worker.
    pub(crate) fn new() -> Self {
        Self::with_gate(gate::shared())
    }

    /// [`Self::new`] behind a gate of the caller's.
    fn with_gate(gate: &'static ReplayGate) -> Self {
        Self {
            agent: rest::agent(),
            gate,
            hyperliquid_markets: Mutex::new(None),
        }
    }

    /// Ask one question when the host's shared limits allow it.
    ///
    /// Args:
    ///     route: Endpoint family, whose host and pace apply.
    ///     weight: Weight the request spends.
    ///     request: Sends it.
    ///     read: Classifies and parses the answer.
    ///
    /// Returns:
    ///     What `read` returned, or an outage the resolver may answer from another provider.
    fn ask<T>(
        &self,
        route: KlineRoute,
        weight: u32,
        request: impl FnOnce() -> Result<ureq::http::Response<ureq::Body>, ureq::Error>,
        read: impl FnOnce(ureq::http::Response<ureq::Body>) -> Result<T, FetchFailure>,
    ) -> Result<T, FetchFailure> {
        single::ask(
            self.gate,
            route.host(),
            (route.page_interval(), weight),
            request,
            read,
            |failure| match failure {
                FetchFailure::Missing => HostState::Answering,
                FetchFailure::Unavailable(_) => HostState::Failing,
                FetchFailure::Transient(_) => HostState::Unknown,
            },
        )
        .map_err(|error| match error {
            // Without the seconds: a text that changes with every retry would redraw the status.
            AskError::Closed(_) => {
                FetchFailure::Unavailable(format!("{} is on hold", route.host()))
            }
            AskError::Transport(error) => classify_http_error(error),
            AskError::Answer(failure) => failure,
        })
    }

    /// Request one Binance Spot minute range and parse its array response.
    ///
    /// Args:
    ///     symbol: Uppercase spot symbol.
    ///     start_minute_utc: First UTC minute start in Unix seconds.
    ///     end_minute_utc: Last UTC minute start in Unix seconds.
    ///
    /// Returns:
    ///     Available candles or classified route failure.
    fn binance(
        &self,
        symbol: &str,
        start_minute_utc: i64,
        end_minute_utc: i64,
    ) -> Result<Vec<SpotCandle>, FetchFailure> {
        let start_ms = start_minute_utc.saturating_mul(1_000);
        let end_ms = end_minute_utc.saturating_mul(1_000).saturating_add(59_999);
        let limit = range_limit(start_minute_utc, end_minute_utc);
        let route = KlineRoute::BinanceSpot;
        let request = || {
            self.agent
                .get(route.url())
                .query("symbol", symbol)
                .query("interval", "1m")
                .query("startTime", start_ms.to_string())
                .query("endTime", end_ms.to_string())
                .query("limit", limit.to_string())
                .call()
        };
        self.ask(route, route.weight_of(limit), request, |response| {
            let status = response.status().as_u16();
            let value = read_response(response, "binance")?;
            classify_binance_status(status, &value)?;
            parse_binance(&value, start_minute_utc, end_minute_utc)
        })
    }

    /// Request one Bybit Spot minute range and parse its reverse-ordered envelope.
    ///
    /// Args:
    ///     symbol: Uppercase spot symbol.
    ///     start_minute_utc: First UTC minute start in Unix seconds.
    ///     end_minute_utc: Last UTC minute start in Unix seconds.
    ///
    /// Returns:
    ///     Available candles or classified route failure.
    fn bybit(
        &self,
        symbol: &str,
        start_minute_utc: i64,
        end_minute_utc: i64,
    ) -> Result<Vec<SpotCandle>, FetchFailure> {
        let start_ms = start_minute_utc.saturating_mul(1_000);
        let end_ms = end_minute_utc.saturating_mul(1_000).saturating_add(59_999);
        let limit = range_limit(start_minute_utc, end_minute_utc);
        let route = KlineRoute::Bybit;
        let request = || {
            self.agent
                .get(route.url())
                .query("category", "spot")
                .query("symbol", symbol)
                .query("interval", "1")
                .query("start", start_ms.to_string())
                .query("end", end_ms.to_string())
                .query("limit", limit.to_string())
                .call()
        };
        self.ask(route, route.weight_of(limit), request, |response| {
            let status = response.status().as_u16();
            let value = read_response(response, "bybit")?;
            if !(200..300).contains(&status) {
                return Err(FetchFailure::Transient(format!("bybit HTTP {status}")));
            }
            parse_bybit(&value, start_minute_utc, end_minute_utc)
        })
    }

    /// Execute one paced Hyperliquid public-info request.
    ///
    /// Args:
    ///     weight: Weight the request spends.
    ///     payload: JSON request body accepted by the public info endpoint.
    ///
    /// Returns:
    ///     Decoded successful response or a classified provider failure.
    fn hyperliquid_info(&self, weight: u32, payload: Value) -> Result<Value, FetchFailure> {
        let route = KlineRoute::Hyperliquid;
        let request = || self.agent.post(route.url()).send_json(payload);
        self.ask(route, weight, request, |response| {
            let status = response.status().as_u16();
            let value = read_response(response, "hyperliquid")?;
            if !(200..300).contains(&status) {
                return Err(FetchFailure::Transient(format!(
                    "hyperliquid HTTP {status}"
                )));
            }
            Ok(value)
        })
    }

    /// Discover one Hyperliquid spot market without relying on unstable provider indexes.
    ///
    /// Args:
    ///     pair: Neutral uppercase `BASE/QUOTE` pair.
    ///
    /// Returns:
    ///     Provider candle identifier for the requested pair.
    fn hyperliquid_coin(&self, pair: &str) -> Result<String, FetchFailure> {
        let mut cached = self
            .hyperliquid_markets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((fetched_at, markets)) = cached.as_ref() {
            if fetched_at.elapsed() < HYPERLIQUID_META_TTL {
                return markets.get(pair).cloned().ok_or(FetchFailure::Missing);
            }
        }
        let value = self.hyperliquid_info(
            HYPERLIQUID_META_WEIGHT,
            serde_json::json!({"type": "spotMeta"}),
        )?;
        let markets = parse_hyperliquid_markets(&value)?;
        let coin = markets.get(pair).cloned();
        *cached = Some((Instant::now(), markets));
        coin.ok_or(FetchFailure::Missing)
    }

    /// Fetch Hyperliquid candles for one dynamically discovered neutral pair.
    ///
    /// Args:
    ///     pair: Neutral uppercase `BASE/QUOTE` pair.
    ///     start_minute_utc: First eligible UTC minute.
    ///     end_minute_utc: Latest eligible UTC minute.
    ///
    /// Returns:
    ///     Provider-retained candles in the requested range.
    fn hyperliquid(
        &self,
        pair: &str,
        start_minute_utc: i64,
        end_minute_utc: i64,
    ) -> Result<Vec<SpotCandle>, FetchFailure> {
        let coin = self.hyperliquid_coin(pair)?;
        let value = self.hyperliquid_info(
            hyperliquid_candles_weight(start_minute_utc, end_minute_utc),
            serde_json::json!({
                "type": "candleSnapshot",
                "req": {
                    "coin": coin,
                    "interval": "1m",
                    "startTime": start_minute_utc.saturating_mul(1_000),
                    "endTime": end_minute_utc.saturating_mul(1_000).saturating_add(59_999)
                }
            }),
        )?;
        parse_hyperliquid(&value, start_minute_utc, end_minute_utc)
    }

    /// Find Bybit's earliest retained candle without scanning every 1,000-minute window.
    ///
    /// Args:
    ///     symbol: Uppercase spot symbol.
    ///     start_minute_utc: First eligible UTC minute.
    ///     end_minute_utc: Latest eligible UTC minute.
    ///
    /// Returns:
    ///     Earliest retained candle in the interval.
    fn bybit_next(
        &self,
        symbol: &str,
        start_minute_utc: i64,
        end_minute_utc: i64,
    ) -> Result<SpotCandle, FetchFailure> {
        let mut low = start_minute_utc;
        let mut high = end_minute_utc;
        let mut candidate = self
            .bybit(symbol, low, high)?
            .into_iter()
            .min_by_key(|candle| candle.open_ms)
            .ok_or(FetchFailure::Missing)?;
        if candidate.open_ms.div_euclid(1_000) == start_minute_utc {
            return Ok(candidate);
        }
        while low < high {
            let span_minutes = high.saturating_sub(low).div_euclid(60);
            let mid = low.saturating_add(span_minutes.div_euclid(2).saturating_mul(60));
            match self.bybit(symbol, start_minute_utc, mid) {
                Ok(candles) => {
                    if let Some(found) = candles.into_iter().min_by_key(|candle| candle.open_ms) {
                        candidate = found;
                        high = mid;
                    } else {
                        low = mid.saturating_add(60);
                    }
                }
                Err(FetchFailure::Missing) => low = mid.saturating_add(60),
                Err(error) => return Err(error),
            }
        }
        Ok(candidate)
    }
}

impl Default for HttpSpotRateSource {
    /// Build the production public spot-rate source.
    ///
    /// Returns:
    ///     Source configured for the Binance, Bybit, and Hyperliquid public spot endpoints.
    fn default() -> Self {
        Self::new()
    }
}

impl SpotRateSource for HttpSpotRateSource {
    /// Fetch one exact provider range without applying direct/inverse routing.
    ///
    /// Args:
    ///     provider: Canonical provider identifier.
    ///     symbol: Provider-native spot symbol.
    ///     start_minute_utc: First requested UTC minute.
    ///     end_minute_utc: Last requested UTC minute.
    ///
    /// Returns:
    ///     Closed spot candles inside the requested inclusive range.
    ///
    /// Errors:
    ///     Returns route/range absence or a transient provider/transport failure.
    fn candles(
        &self,
        provider: &'static str,
        symbol: &str,
        start_minute_utc: i64,
        end_minute_utc: i64,
    ) -> Result<Vec<SpotCandle>, FetchFailure> {
        match provider {
            "binance_spot" => self.binance(symbol, start_minute_utc, end_minute_utc),
            "bybit_spot" => self.bybit(symbol, start_minute_utc, end_minute_utc),
            "hyperliquid_spot" => self.hyperliquid(symbol, start_minute_utc, end_minute_utc),
            other => Err(FetchFailure::Transient(format!(
                "unsupported provider {other}"
            ))),
        }
    }

    /// Fetch one production route's earliest retained closed candle efficiently.
    fn next_closed_candle(
        &self,
        provider: &'static str,
        symbol: &str,
        start_minute_utc: i64,
        end_minute_utc: i64,
    ) -> Result<SpotCandle, FetchFailure> {
        match provider {
            "binance_spot" => self
                .binance(symbol, start_minute_utc, end_minute_utc)?
                .into_iter()
                .min_by_key(|candle| candle.open_ms)
                .ok_or(FetchFailure::Missing),
            "bybit_spot" => self.bybit_next(symbol, start_minute_utc, end_minute_utc),
            "hyperliquid_spot" => self
                .hyperliquid(symbol, start_minute_utc, end_minute_utc)?
                .into_iter()
                .min_by_key(|candle| candle.open_ms)
                .ok_or(FetchFailure::Missing),
            other => Err(FetchFailure::Transient(format!(
                "unsupported provider {other}"
            ))),
        }
    }
}

/// Maximum candle count accepted by both canonical provider endpoints.
const MAX_RANGE_MINUTES: usize = 1_000;

/// Bound an inclusive provider request to the supported candle count.
///
/// Args:
///     start_minute_utc: First requested UTC minute.
///     end_minute_utc: Last requested UTC minute.
///
/// Returns:
///     Inclusive count clamped to the shared provider limit.
fn range_limit(start_minute_utc: i64, end_minute_utc: i64) -> usize {
    end_minute_utc
        .saturating_sub(start_minute_utc)
        .div_euclid(60)
        .saturating_add(1)
        .clamp(1, MAX_RANGE_MINUTES as i64) as usize
}

/// Weight of one Hyperliquid candle request. Its range has no row limit, unlike the other two
/// providers', and a search for the next traded minute asks up to the present.
///
/// Args:
///     start_minute_utc: First requested UTC minute.
///     end_minute_utc: Last requested UTC minute.
///
/// Returns:
///     Weight of every minute asked for, up to the depth the venue keeps.
fn hyperliquid_candles_weight(start_minute_utc: i64, end_minute_utc: i64) -> u32 {
    let route = KlineRoute::Hyperliquid;
    let minutes = end_minute_utc.saturating_sub(start_minute_utc).max(0) / 60 + 1;
    let rows = route
        .depth_bars()
        .map_or(minutes, |depth| minutes.min(depth));
    route.weight_of(rows as usize)
}

/// Classify one ureq failure without turning service or rate-limit errors into permanent misses.
///
/// Args:
///     error: HTTP client failure.
///
/// Returns:
///     Missing only for client responses that prove the route is invalid; transient otherwise.
fn classify_http_error(error: ureq::Error) -> FetchFailure {
    match error {
        ureq::Error::Timeout(_)
        | ureq::Error::Io(_)
        | ureq::Error::HostNotFound
        | ureq::Error::ConnectionFailed => FetchFailure::Unavailable(error.to_string()),
        _ => FetchFailure::Transient(error.to_string()),
    }
}

/// Preserve transport failures during body reads; malformed JSON remains a data error.
fn read_response(
    response: ureq::http::Response<ureq::Body>,
    provider: &str,
) -> Result<Value, FetchFailure> {
    let status = response.status().as_u16();
    if matches!(status, 408 | 429 | 500..=599) {
        return Err(FetchFailure::Unavailable(format!(
            "{provider} HTTP {status}"
        )));
    }
    let bytes = response
        .into_body()
        .read_to_vec()
        .map_err(classify_http_error)?;
    serde_json::from_slice(&bytes)
        .map_err(|error| FetchFailure::Transient(format!("{provider} JSON: {error}")))
}

/// Classify a Binance HTTP response using its structured exchange error code.
///
/// Args:
///     status: HTTP response status.
///     value: Parsed response body.
///
/// Returns:
///     Success for 2xx, route absence only for Binance's invalid-symbol code, and transient
///     failure for every other response.
fn classify_binance_status(status: u16, value: &Value) -> Result<(), FetchFailure> {
    if (200..300).contains(&status) {
        return Ok(());
    }
    if value.get("code").and_then(Value::as_i64) == Some(-1121) {
        Err(FetchFailure::Missing)
    } else {
        Err(FetchFailure::Transient(format!("binance HTTP {status}")))
    }
}

/// Whether a candle opens exactly on one of the requested minutes.
///
/// Args:
///     open_ms: Candle open time in Unix milliseconds.
///     start_minute_utc: First requested UTC minute start in Unix seconds.
///     end_minute_utc: Last requested UTC minute start in Unix seconds.
///
/// Returns:
///     True for a minute-aligned open inside the inclusive range.
fn opens_on_requested_minute(open_ms: i64, start_minute_utc: i64, end_minute_utc: i64) -> bool {
    open_ms >= start_minute_utc.saturating_mul(1_000)
        && open_ms <= end_minute_utc.saturating_mul(1_000)
        && open_ms.rem_euclid(60_000) == 0
}

/// Read one candle price, which every provider sends as decimal text.
///
/// Args:
///     price: Price value of the candle, if the row has one.
///     provider: Provider name for the failure text.
///     field: Price field name for the failure text.
///
/// Returns:
///     Parsed price, or a transient failure naming the provider and the field.
fn candle_price(price: Option<&Value>, provider: &str, field: &str) -> Result<f64, FetchFailure> {
    price
        .and_then(Value::as_str)
        .and_then(|price| price.parse::<f64>().ok())
        .ok_or_else(|| FetchFailure::Transient(format!("{provider} candle has no numeric {field}")))
}

/// Report an answer that kept no candle as the absence of the range.
///
/// Args:
///     candles: Candles kept from one provider answer.
///
/// Returns:
///     The same candles, or `Missing` when there are none.
fn present_candles(candles: Vec<SpotCandle>) -> Result<Vec<SpotCandle>, FetchFailure> {
    if candles.is_empty() {
        Err(FetchFailure::Missing)
    } else {
        Ok(candles)
    }
}

/// Parse Binance kline rows and retain exact one-minute candles inside the requested range.
///
/// Args:
///     value: JSON response body.
///     start_minute_utc: First requested UTC minute start in Unix seconds.
///     end_minute_utc: Last requested UTC minute start in Unix seconds.
///
/// Returns:
///     Validated candles, range absence when no exact candle remains, or a classified
///     structural response failure.
fn parse_binance(
    value: &Value,
    start_minute_utc: i64,
    end_minute_utc: i64,
) -> Result<Vec<SpotCandle>, FetchFailure> {
    let rows = value
        .as_array()
        .ok_or_else(|| FetchFailure::Transient("binance response is not an array".to_string()))?;
    if rows.is_empty() {
        return Err(FetchFailure::Missing);
    }
    let mut candles = Vec::new();
    for value in rows {
        let row = value
            .as_array()
            .ok_or_else(|| FetchFailure::Transient("binance candle is not an array".to_string()))?;
        let open_ms = row.first().and_then(Value::as_i64).ok_or_else(|| {
            FetchFailure::Transient("binance candle has no integer open time".to_string())
        })?;
        if !opens_on_requested_minute(open_ms, start_minute_utc, end_minute_utc) {
            continue;
        }
        let open = candle_price(row.get(1), "binance", "open")?;
        let close = candle_price(row.get(4), "binance", "close")?;
        let close_ms = row.get(6).and_then(Value::as_i64).ok_or_else(|| {
            FetchFailure::Transient("binance candle has no integer close time".to_string())
        })?;
        if close_ms != open_ms.saturating_add(59_999) {
            // A duration outlier cannot price this minute, but valid sibling rows and canonical
            // fallback routes must remain usable instead of stalling the whole reconciliation.
            continue;
        }
        candles.push(SpotCandle {
            open_ms,
            close_ms,
            open,
            close,
        });
    }
    present_candles(candles)
}

/// Parse Bybit kline rows and retain exact minutes inside the requested range.
///
/// Args:
///     value: JSON response body.
///     start_minute_utc: First requested UTC minute start in Unix seconds.
///     end_minute_utc: Last requested UTC minute start in Unix seconds.
///
/// Returns:
///     Validated candles or classified response failure.
fn parse_bybit(
    value: &Value,
    start_minute_utc: i64,
    end_minute_utc: i64,
) -> Result<Vec<SpotCandle>, FetchFailure> {
    let code = value
        .get("retCode")
        .and_then(Value::as_i64)
        .ok_or_else(|| {
            FetchFailure::Transient("bybit response has no integer retCode".to_string())
        })?;
    if code != 0 {
        let message = value.get("retMsg").and_then(Value::as_str).map(str::trim);
        return if code == 10029 || (code == 10001 && message == Some("Not supported symbols")) {
            Err(FetchFailure::Missing)
        } else {
            let detail = message.filter(|message| !message.is_empty()).map_or_else(
                || format!("bybit retCode {code}: missing retMsg"),
                |message| format!("bybit retCode {code}: {message}"),
            );
            Err(match code {
                // Server timeout, API rate limit, server error, IP rate limit, as an HTTP 200:
                // <https://bybit-exchange.github.io/docs/v5/error>.
                10000 | 10006 | 10016 | 10018 => FetchFailure::Unavailable(detail),
                _ => FetchFailure::Transient(detail),
            })
        };
    }
    let rows = value
        .pointer("/result/list")
        .and_then(Value::as_array)
        .ok_or_else(|| FetchFailure::Transient("bybit result.list is not an array".to_string()))?;
    if rows.is_empty() {
        return Err(FetchFailure::Missing);
    }
    let mut candles = Vec::new();
    for value in rows {
        let row = value
            .as_array()
            .ok_or_else(|| FetchFailure::Transient("bybit candle is not an array".to_string()))?;
        let open_ms = row
            .first()
            .and_then(Value::as_str)
            .and_then(|value| value.parse::<i64>().ok())
            .ok_or_else(|| {
                FetchFailure::Transient("bybit candle has no integer open time".to_string())
            })?;
        if !opens_on_requested_minute(open_ms, start_minute_utc, end_minute_utc) {
            continue;
        }
        let open = candle_price(row.get(1), "bybit", "open")?;
        let close = candle_price(row.get(4), "bybit", "close")?;
        candles.push(SpotCandle {
            open_ms,
            close_ms: open_ms.saturating_add(59_999),
            open,
            close,
        });
    }
    present_candles(candles)
}

/// Parse Hyperliquid spot metadata into neutral pair identifiers.
///
/// Args:
///     value: `spotMeta` response body.
///
/// Returns:
///     Neutral `BASE/QUOTE` pairs mapped to dynamic `@universe-index` identifiers.
fn parse_hyperliquid_markets(value: &Value) -> Result<BTreeMap<String, String>, FetchFailure> {
    let tokens = value
        .get("tokens")
        .and_then(Value::as_array)
        .ok_or_else(|| FetchFailure::Transient("hyperliquid spotMeta has no tokens".to_string()))?;
    let mut names = BTreeMap::new();
    for token in tokens {
        let index = token.get("index").and_then(Value::as_u64).ok_or_else(|| {
            FetchFailure::Transient("hyperliquid spotMeta token has no index".to_string())
        })?;
        let name = token.get("name").and_then(Value::as_str).ok_or_else(|| {
            FetchFailure::Transient("hyperliquid spotMeta token has no name".to_string())
        })?;
        if names.insert(index, name.to_string()).is_some() {
            return Err(FetchFailure::Transient(format!(
                "hyperliquid spotMeta repeats token index {index}"
            )));
        }
    }
    let universe = value
        .get("universe")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            FetchFailure::Transient("hyperliquid spotMeta has no universe".to_string())
        })?;
    let mut markets = BTreeMap::new();
    for market in universe {
        let pair = market
            .get("tokens")
            .and_then(Value::as_array)
            .filter(|pair| pair.len() == 2)
            .ok_or_else(|| {
                FetchFailure::Transient("hyperliquid spotMeta market has no token pair".to_string())
            })?;
        let base = pair[0].as_u64().and_then(|index| names.get(&index));
        let quote = pair[1].as_u64().and_then(|index| names.get(&index));
        let index = market.get("index").and_then(Value::as_u64);
        let (Some(base), Some(quote), Some(index)) = (base, quote, index) else {
            return Err(FetchFailure::Transient(
                "hyperliquid spotMeta market references an invalid token".to_string(),
            ));
        };
        let pair = format!("{base}/{quote}");
        if markets.insert(pair.clone(), format!("@{index}")).is_some() {
            return Err(FetchFailure::Transient(format!(
                "hyperliquid spotMeta repeats pair {pair}"
            )));
        }
    }
    Ok(markets)
}

/// Parse Hyperliquid candle objects retained inside one requested range.
///
/// Args:
///     value: `candleSnapshot` response body.
///     start_minute_utc: First eligible UTC minute.
///     end_minute_utc: Last eligible UTC minute.
///
/// Returns:
///     Valid one-minute candles, or range absence when none remain.
fn parse_hyperliquid(
    value: &Value,
    start_minute_utc: i64,
    end_minute_utc: i64,
) -> Result<Vec<SpotCandle>, FetchFailure> {
    let rows = value.as_array().ok_or_else(|| {
        FetchFailure::Transient("hyperliquid candle response is not an array".to_string())
    })?;
    let mut candles = Vec::new();
    for row in rows {
        let open_ms = row.get("t").and_then(Value::as_i64).ok_or_else(|| {
            FetchFailure::Transient("hyperliquid candle has no integer open time".to_string())
        })?;
        if !opens_on_requested_minute(open_ms, start_minute_utc, end_minute_utc) {
            continue;
        }
        let close_ms = row.get("T").and_then(Value::as_i64).ok_or_else(|| {
            FetchFailure::Transient("hyperliquid candle has no integer close time".to_string())
        })?;
        if close_ms != open_ms.saturating_add(59_999) {
            continue;
        }
        candles.push(SpotCandle {
            open_ms,
            close_ms,
            open: candle_price(row.get("o"), "hyperliquid", "o")?,
            close: candle_price(row.get("c"), "hyperliquid", "c")?,
        });
    }
    present_candles(candles)
}
