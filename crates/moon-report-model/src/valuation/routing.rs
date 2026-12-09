//! Canonical latest-rate and exact-minute spot routing.

use std::collections::{BTreeMap, BTreeSet};

use super::rates::{RateOrientation, RatePriceBasis, ResolvedRate, identity_rate};
use super::source::{FetchFailure, SpotRateSource, validated_market_rate};

#[cfg(test)]
mod tests;

/// Resolve the newest available closed rate inside one current-rate window.
///
/// Unlike historical valuation, current valuation needs the latest known price rather than one
/// exact minute. Canonical route priority still wins over recency across routes: the newest candle
/// from the first route with data is used, so an inverse or fallback market cannot outrank an
/// available direct market.
///
/// Args:
///     source: Public candle boundary.
///     quote_ordinal: Persisted MoonBot quote ordinal.
///     quote_ticker: Uppercase neutral quote ticker.
///     start_minute_utc: Oldest eligible closed UTC minute start.
///     end_minute_utc: Newest eligible closed UTC minute start.
///
/// Returns:
///     Newest validated rate on the first available route, route/range absence after every route,
///     or a transient failure that stops fallback.
pub fn resolve_latest_rate(
    source: &dyn SpotRateSource,
    quote_ordinal: i64,
    quote_ticker: &str,
    start_minute_utc: i64,
    end_minute_utc: i64,
) -> Result<ResolvedRate, FetchFailure> {
    if quote_ticker == "USDT" {
        return Ok(identity_rate(quote_ordinal, end_minute_utc));
    }
    let mut unavailable = None;
    let mut unavailable_providers = BTreeSet::new();
    for (provider, symbol, orientation) in canonical_routes(quote_ticker) {
        if unavailable_providers.contains(provider) {
            continue;
        }
        match source.candles(provider, &symbol, start_minute_utc, end_minute_utc) {
            Ok(candles) => {
                let Some(candle) = candles.into_iter().max_by_key(|candle| candle.open_ms) else {
                    continue;
                };
                let rate_usdt =
                    validated_market_rate(candle.close, orientation).map_err(|error| {
                        FetchFailure::Transient(route_transient(provider, &symbol, error))
                    })?;
                return Ok(ResolvedRate {
                    quote_ordinal,
                    minute_utc: candle.open_ms.div_euclid(60_000) * 60,
                    resolved_minute_utc: candle.open_ms.div_euclid(60_000) * 60,
                    rate_usdt,
                    provider: provider.to_string(),
                    symbol,
                    orientation,
                    price_basis: RatePriceBasis::ExactClose,
                    candle_open_ms: candle.open_ms,
                    candle_close_ms: candle.close_ms,
                    leg2_provider: None,
                    leg2_symbol: None,
                    leg2_orientation: None,
                    leg1_rate: rate_usdt,
                    leg2_rate: None,
                });
            }
            Err(FetchFailure::Missing) => continue,
            Err(FetchFailure::Unavailable(error)) => {
                unavailable_providers.insert(provider);
                unavailable.get_or_insert_with(|| route_transient(provider, &symbol, error));
            }
            Err(FetchFailure::Transient(error)) => {
                return Err(FetchFailure::Transient(route_transient(
                    provider, &symbol, error,
                )));
            }
        }
    }
    Err(unavailable
        .map(FetchFailure::Unavailable)
        .unwrap_or(FetchFailure::Missing))
}

/// Batch result that preserves successful canonical routes before a later transient failure.
pub struct RateBatch {
    /// Validated rates resolved for requested minutes.
    pub ready: Vec<ResolvedRate>,
    /// Requested minutes proven absent across every route.
    pub missing: Vec<i64>,
    /// Transient failure that stopped fallback for remaining minutes.
    pub transient: Option<String>,
}

/// Resolve many minutes for one quote with one range request per canonical route.
///
/// The caller supplies at most one provider-sized window. Sparse provider results continue through
/// inverse and fallback routes only for unresolved minutes, while already resolved rates remain
/// usable if a later route fails transiently.
///
/// Args:
///     source: Public candle boundary.
///     quote_ordinal: Persisted MoonBot quote ordinal.
///     quote_ticker: Uppercase neutral quote ticker.
///     minutes: Sorted or unsorted closed UTC minute starts within one 1,000-minute span.
///
/// Returns:
///     Ready exact rates, unresolved exact minutes, and an optional transient stop reason.
pub fn resolve_rate_batch(
    source: &dyn SpotRateSource,
    quote_ordinal: i64,
    quote_ticker: &str,
    minutes: &[i64],
) -> RateBatch {
    let mut unresolved = minutes.iter().copied().collect::<BTreeSet<_>>();
    if quote_ticker == "USDT" {
        return RateBatch {
            ready: unresolved
                .into_iter()
                .map(|minute_utc| identity_rate(quote_ordinal, minute_utc))
                .collect(),
            missing: Vec::new(),
            transient: None,
        };
    }
    let Some(start_minute) = unresolved.first().copied() else {
        return RateBatch {
            ready: Vec::new(),
            missing: Vec::new(),
            transient: None,
        };
    };
    let end_minute = unresolved.last().copied().unwrap_or(start_minute);
    let mut ready = Vec::new();
    let mut unavailable = None;
    let mut unavailable_providers = BTreeSet::new();
    for (provider, symbol, orientation) in canonical_routes(quote_ticker) {
        if unavailable_providers.contains(provider) {
            continue;
        }
        if unresolved.is_empty() {
            break;
        }
        match source.candles(provider, &symbol, start_minute, end_minute) {
            Ok(candles) => {
                let by_minute = candles
                    .into_iter()
                    .map(|candle| (candle.open_ms.div_euclid(60_000) * 60, candle))
                    .collect::<BTreeMap<_, _>>();
                let matched = unresolved
                    .iter()
                    .filter_map(|minute| by_minute.get(minute).map(|candle| (*minute, *candle)))
                    .collect::<Vec<_>>();
                for (minute_utc, candle) in matched {
                    let rate_usdt = match validated_market_rate(candle.close, orientation) {
                        Ok(rate) => rate,
                        Err(error) => {
                            return RateBatch {
                                ready,
                                missing: Vec::new(),
                                transient: Some(route_transient(provider, &symbol, error)),
                            };
                        }
                    };
                    ready.push(ResolvedRate {
                        quote_ordinal,
                        minute_utc,
                        resolved_minute_utc: minute_utc,
                        rate_usdt,
                        provider: provider.to_string(),
                        symbol: symbol.clone(),
                        orientation,
                        price_basis: RatePriceBasis::ExactClose,
                        candle_open_ms: candle.open_ms,
                        candle_close_ms: candle.close_ms,
                        leg2_provider: None,
                        leg2_symbol: None,
                        leg2_orientation: None,
                        leg1_rate: rate_usdt,
                        leg2_rate: None,
                    });
                    unresolved.remove(&minute_utc);
                }
            }
            Err(FetchFailure::Missing) => continue,
            Err(FetchFailure::Unavailable(error)) => {
                unavailable_providers.insert(provider);
                unavailable.get_or_insert_with(|| route_transient(provider, &symbol, error));
            }
            Err(FetchFailure::Transient(error)) => {
                return RateBatch {
                    ready,
                    missing: Vec::new(),
                    transient: Some(route_transient(provider, &symbol, error)),
                };
            }
        }
    }
    let transient = (!unresolved.is_empty()).then_some(unavailable).flatten();
    RateBatch {
        ready,
        missing: if transient.is_some() {
            Vec::new()
        } else {
            unresolved.into_iter().collect()
        },
        transient,
    }
}

/// Build the canonical direct, inverse, and provider fallback order for one quote.
///
/// Args:
///     quote_ticker: Uppercase neutral quote ticker.
///
/// Returns:
///     Binance direct/inverse followed by Bybit direct/inverse.
fn canonical_routes(quote_ticker: &str) -> [(&'static str, String, RateOrientation); 4] {
    [
        (
            "binance_spot",
            format!("{quote_ticker}USDT"),
            RateOrientation::Direct,
        ),
        (
            "binance_spot",
            format!("USDT{quote_ticker}"),
            RateOrientation::Inverse,
        ),
        (
            "bybit_spot",
            format!("{quote_ticker}USDT"),
            RateOrientation::Direct,
        ),
        (
            "bybit_spot",
            format!("USDT{quote_ticker}"),
            RateOrientation::Inverse,
        ),
    ]
}

/// Attach the canonical route to one transient provider detail.
///
/// Args:
///     provider: Canonical provider identifier.
///     symbol: Provider-native spot symbol.
///     detail: Transport, parser, service, or validation detail.
///
/// Returns:
///     Safe diagnostic text naming the route that stopped fallback.
fn route_transient(provider: &str, symbol: &str, detail: String) -> String {
    format!("{provider} {symbol}: {detail}")
}
