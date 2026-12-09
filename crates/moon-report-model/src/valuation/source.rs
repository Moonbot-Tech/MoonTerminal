//! Spot-candle source boundary and shared market validation.

/// Scripted spot source for model and adapter tests.
#[cfg(any(test, feature = "test-fixtures"))]
pub mod testing;

use super::rates::RateOrientation;

/// Route/range absence or transient failure from one provider request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FetchFailure {
    /// The symbol is invalid or the requested range currently contains no retained candle.
    Missing,
    /// Transport or service outage; another provider may supply the same requested minute.
    Unavailable(String),
    /// Malformed data or other request failure that must not advance to another route.
    Transient(String),
}

/// One provider candle covering a requested UTC minute.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpotCandle {
    /// Candle open time in Unix milliseconds.
    pub open_ms: i64,
    /// Candle close time in Unix milliseconds.
    pub close_ms: i64,
    /// Finite positive open price in the provider symbol's quote asset.
    pub open: f64,
    /// Finite positive close price in the provider symbol's quote asset.
    pub close: f64,
}

/// Boundary used by the worker to retrieve closed one-minute spot candles.
pub trait SpotRateSource: Send + Sync + 'static {
    /// Fetch closed one-minute candles over one inclusive UTC range.
    ///
    /// Args:
    ///     provider: Canonical Binance, Bybit, or Hyperliquid provider identifier.
    ///     symbol: Provider-native direct or inverse spot market.
    ///     start_minute_utc: First UTC candle-open minute in Unix seconds.
    ///     end_minute_utc: Last UTC candle-open minute in Unix seconds.
    ///
    /// Returns:
    ///     Available exact candles, route/range absence, or transient failure.
    fn candles(
        &self,
        provider: &'static str,
        symbol: &str,
        start_minute_utc: i64,
        end_minute_utc: i64,
    ) -> Result<Vec<SpotCandle>, FetchFailure>;

    /// Fetch the earliest closed candle at or after one UTC minute.
    ///
    /// Args:
    ///     provider: Canonical provider identifier.
    ///     symbol: Provider-native market or neutral `BASE/QUOTE` pair.
    ///     start_minute_utc: First eligible UTC candle-open minute.
    ///     end_minute_utc: Latest fully closed UTC candle-open minute.
    ///
    /// Returns:
    ///     Earliest retained candle, route/range absence, or transient failure.
    fn next_closed_candle(
        &self,
        provider: &'static str,
        symbol: &str,
        start_minute_utc: i64,
        end_minute_utc: i64,
    ) -> Result<SpotCandle, FetchFailure> {
        self.candles(provider, symbol, start_minute_utc, end_minute_utc)?
            .into_iter()
            .min_by_key(|candle| candle.open_ms)
            .ok_or(FetchFailure::Missing)
    }
}

/// Hyperliquid spot tokens that genuinely are the asset their ticker names.
///
/// Hyperliquid spot token names are permissionless, so ticker equality is not currency
/// identity: a token named RUB or EUR there is not the fiat currency. `isCanonical` cannot
/// filter this because USDH, the reason Hyperliquid is routed at all, is non-canonical.
pub const HYPERLIQUID_GENUINE_TICKERS: [&str; 3] = ["USDC", "USDE", "USDH"];

/// Validate and orient one provider price into quote units per base unit.
///
/// Args:
///     price: Provider open or close price.
///     orientation: Direct or inverse route direction.
///
/// Returns:
///     Finite positive USDT rate, or a transient-data error description.
pub(super) fn validated_market_rate(
    price: f64,
    orientation: RateOrientation,
) -> Result<f64, String> {
    if !price.is_finite() || price <= 0.0 {
        return Err(format!("invalid market price {price}"));
    }
    let rate = match orientation {
        RateOrientation::Direct => price,
        RateOrientation::Inverse => 1.0 / price,
        RateOrientation::Identity => return Err("identity entered market routing".to_string()),
    };
    if rate.is_finite() && rate > 0.0 {
        Ok(rate)
    } else {
        Err(format!("invalid oriented rate {rate}"))
    }
}
