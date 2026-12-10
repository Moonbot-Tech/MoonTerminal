//! Canonical spot routing regression tests.

use std::sync::Mutex;

use super::super::source::SpotCandle;
use super::*;

use super::super::source::testing::FakeSource;

/// Route-aware source with a newer fallback candle than its preferred Binance candle.
struct RoutePrioritySource {
    /// Every provider and symbol requested, in canonical order.
    calls: Mutex<Vec<(String, String)>>,
    /// Closed minute available on the preferred Binance direct route.
    preferred_minute: i64,
    /// Newer closed minute available only on the fallback Bybit direct route.
    fallback_minute: i64,
}

impl RoutePrioritySource {
    /// Build a route-aware source for the canonical-priority regression.
    ///
    /// Args:
    ///     preferred_minute: Closed minute returned by Binance direct.
    ///     fallback_minute: Newer closed minute returned by Bybit direct.
    ///
    /// Returns:
    ///     Source with an empty request log and permanent misses on inverse routes.
    fn new(preferred_minute: i64, fallback_minute: i64) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            preferred_minute,
            fallback_minute,
        }
    }
}

impl SpotRateSource for RoutePrioritySource {
    /// Return route-specific candles so provider ordering cannot hide behind response ordering.
    ///
    /// Args:
    ///     provider: Canonical provider identifier.
    ///     symbol: Provider-native spot symbol.
    ///     _start_minute_utc: First requested UTC minute.
    ///     _end_minute_utc: Last requested UTC minute.
    ///
    /// Returns:
    ///     Binance and Bybit direct candles, or route absence for every inverse route.
    fn candles(
        &self,
        provider: &'static str,
        symbol: &str,
        _start_minute_utc: i64,
        _end_minute_utc: i64,
    ) -> Result<Vec<SpotCandle>, FetchFailure> {
        self.calls
            .lock()
            .expect("lock priority calls")
            .push((provider.to_string(), symbol.to_string()));
        let (minute, close) = match (provider, symbol) {
            ("binance_spot", "USDCUSDT") => (self.preferred_minute, 1.01),
            ("bybit_spot", "USDCUSDT") => (self.fallback_minute, 1.02),
            _ => return Err(FetchFailure::Missing),
        };
        Ok(vec![SpotCandle {
            open_ms: minute * 1_000,
            close_ms: minute * 1_000 + 59_999,
            open: close,
            close,
        }])
    }
}

/// Removing inverse routing from `resolve_rate_batch` would leave a quote that trades only as
/// `USDTQUOTE` uncovered; the second Binance route must invert its close.
#[test]
fn inverse_binance_route_is_used_after_direct_absence() {
    let minute = 1_700_000_040;
    let source = FakeSource::new(vec![
        Err(FetchFailure::Missing),
        Ok(vec![SpotCandle {
            open_ms: minute * 1_000,
            close_ms: minute * 1_000 + 59_999,
            open: 0.000_025,
            close: 0.000_025,
        }]),
    ]);
    let rate = resolve_rate_batch(&source, 3, "BNB", &[minute])
        .ready
        .into_iter()
        .next()
        .expect("resolve inverse quote");
    assert_eq!(rate.provider, "binance_spot");
    assert_eq!(rate.symbol, "USDTBNB");
    assert_eq!(rate.orientation, RateOrientation::Inverse);
    assert_eq!(rate.rate_usdt, 40_000.0);
    assert_eq!(
        source.calls.into_inner().expect("take fake calls"),
        vec![
            (
                "binance_spot".to_string(),
                "BNBUSDT".to_string(),
                minute,
                minute,
            ),
            (
                "binance_spot".to_string(),
                "USDTBNB".to_string(),
                minute,
                minute,
            ),
        ]
    );
}

/// Treating a transient Binance outage as symbol absence would silently switch the benchmark and
/// possibly hide the preferred route; transient errors must stop canonical fallback.
#[test]
fn transient_primary_failure_does_not_fall_through() {
    let source = FakeSource::new(vec![Err(FetchFailure::Transient("timeout".to_string()))]);
    let result = resolve_rate_batch(&source, 0, "BTC", &[1_700_000_040]).transient;
    assert_eq!(result, Some("binance_spot BTCUSDT: timeout".to_string()));
    assert_eq!(source.calls.into_inner().expect("take fake calls").len(), 1);
}

/// Breakage: replacing `resolve_latest_rate`'s `max_by_key(open_ms)` with response-order selection
/// would choose an older Bybit-style reverse-ordered candle, keeping Analytics on a stale rate even
/// though a newer closed price was returned by the preferred direct route.
#[test]
fn current_resolution_uses_the_newest_candle_on_the_first_available_route() {
    let newest = 1_700_000_040;
    let older = newest - 120;
    let source = FakeSource::new(vec![Ok(vec![
        SpotCandle {
            open_ms: newest * 1_000,
            close_ms: newest * 1_000 + 59_999,
            open: 1.01,
            close: 1.01,
        },
        SpotCandle {
            open_ms: older * 1_000,
            close_ms: older * 1_000 + 59_999,
            open: 0.99,
            close: 0.99,
        },
    ])]);

    let rate = resolve_latest_rate(&source, 8, "USDC", older, newest)
        .expect("resolve latest current rate");

    assert_eq!(rate.minute_utc, newest);
    assert_eq!(rate.rate_usdt, 1.01);
    assert_eq!(rate.provider, "binance_spot");
    assert_eq!(rate.symbol, "USDCUSDT");
    assert_eq!(source.calls.into_inner().expect("take fake calls").len(), 1);
}

/// Breakage: moving Bybit ahead of Binance in `canonical_routes` would let its newer fallback
/// candle override an available preferred route, changing the current PnL source and value.
#[test]
fn current_resolution_keeps_canonical_priority_over_cross_route_recency() {
    let preferred_minute = 1_700_000_040;
    let fallback_minute = preferred_minute + 60;
    let source = RoutePrioritySource::new(preferred_minute, fallback_minute);

    let rate = resolve_latest_rate(&source, 8, "USDC", preferred_minute - 60, fallback_minute)
        .expect("resolve preferred current route");

    assert_eq!(rate.minute_utc, preferred_minute);
    assert_eq!(rate.rate_usdt, 1.01);
    assert_eq!(rate.provider, "binance_spot");
    assert_eq!(rate.symbol, "USDCUSDT");
    assert_eq!(
        source.calls.into_inner().expect("take priority calls"),
        vec![("binance_spot".to_string(), "USDCUSDT".to_string())]
    );
}

/// Breakage: letting exact batch resolution accept a neighboring candle would change the USDT
/// value before the successor resolver deliberately searches later minutes.
#[test]
fn historical_resolution_still_requires_the_exact_minute() {
    let requested = 1_700_000_040;
    let neighbor = requested - 60;
    let source = FakeSource::new(vec![
        Ok(vec![SpotCandle {
            open_ms: neighbor * 1_000,
            close_ms: neighbor * 1_000 + 59_999,
            open: 1.01,
            close: 1.01,
        }]),
        Err(FetchFailure::Missing),
        Err(FetchFailure::Missing),
        Err(FetchFailure::Missing),
    ]);

    let batch = resolve_rate_batch(&source, 8, "USDC", &[requested]);
    assert!(batch.ready.is_empty());
    assert_eq!(batch.missing, vec![requested]);
}

/// Replacing `resolve_rate_batch` with a per-trade loop would issue one request per historical
/// order; two requested minutes in one provider window must share one canonical route call.
#[test]
fn batch_resolution_fetches_a_minute_window_once() {
    let first = 1_700_000_040;
    let second = first + 60;
    let source = FakeSource::new(vec![Ok(vec![
        SpotCandle {
            open_ms: first * 1_000,
            close_ms: first * 1_000 + 59_999,
            open: 42_000.0,
            close: 42_000.0,
        },
        SpotCandle {
            open_ms: second * 1_000,
            close_ms: second * 1_000 + 59_999,
            open: 42_100.0,
            close: 42_100.0,
        },
    ])]);

    let batch = resolve_rate_batch(&source, 0, "BTC", &[first, second]);

    assert_eq!(batch.ready.len(), 2);
    assert!(batch.missing.is_empty());
    assert!(batch.transient.is_none());
    assert_eq!(
        source.calls.into_inner().expect("take fake calls"),
        vec![(
            "binance_spot".to_string(),
            "BTCUSDT".to_string(),
            first,
            second,
        )]
    );
}

/// An outage may use Bybit while retaining the exact minute and actual provenance.
#[test]
fn outage_uses_fallback_without_changing_the_requested_minute() {
    let minute = 1_700_000_040;
    let candle = SpotCandle {
        open_ms: minute * 1000,
        close_ms: minute * 1000 + 59_999,
        open: 1.002,
        close: 1.001,
    };
    for current in [false, true] {
        let source = FakeSource::new(vec![
            Err(FetchFailure::Unavailable("timeout".into())),
            Ok(vec![candle]),
        ]);
        let rate = if current {
            resolve_latest_rate(&source, 8, "USDC", minute, minute).expect("current fallback")
        } else {
            let batch = resolve_rate_batch(&source, 8, "USDC", &[minute]);
            assert_eq!(batch.transient, None);
            assert!(batch.missing.is_empty());
            batch.ready.into_iter().next().expect("historical fallback")
        };
        assert_eq!(rate.provider, "bybit_spot");
        assert_eq!(rate.symbol, "USDCUSDT");
        assert_eq!(rate.minute_utc, minute);
        assert_eq!(rate.rate_usdt, 1.001);
        assert_eq!(source.calls.lock().expect("calls").len(), 2);
    }
}
