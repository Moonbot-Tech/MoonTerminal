//! Spot provider response and routing-boundary regression tests.

use moon_report_model::valuation::routing::resolve_rate_batch;

use super::*;

use moon_report_model::valuation::source::testing::FakeSource;

/// Parsing the wrong Binance array slot would value every trade from volume or high price; the
/// fixture independently places the intended close at index four and close time at index six.
#[test]
fn binance_parser_reads_exact_close_and_times() {
    let minute = 1_700_000_040;
    let value = serde_json::json!([[
        minute * 1_000,
        "10.0",
        "99.0",
        "1.0",
        "42.5",
        "123.0",
        minute * 1_000 + 59_999,
        "999.0"
    ]]);
    let candle = parse_binance(&value, minute, minute)
        .expect("parse Binance candle")
        .into_iter()
        .next()
        .expect("one Binance candle");
    assert_eq!(candle.open_ms, minute * 1_000);
    assert_eq!(candle.close_ms, minute * 1_000 + 59_999);
    assert_eq!(candle.close, 42.5);
}

/// Breakage: returning a response-wide transient or accepting a non-one-minute row in
/// `provider::parse_binance` would either stall historical reconciliation at the same batch or
/// value a trade from the wrong candle; valid siblings must survive while the exact fallback wins.
#[test]
fn binance_duration_outlier_keeps_valid_siblings_and_exact_fallback() {
    let first = 1_700_000_040;
    let second = first + 60;
    let value = serde_json::json!([
        [
            first * 1_000,
            "10.0",
            "11.0",
            "9.0",
            "42.0",
            "123.0",
            first * 1_000 + 59_999
        ],
        [
            second * 1_000,
            "10.0",
            "11.0",
            "9.0",
            "99.0",
            "123.0",
            second * 1_000 + 60_999
        ]
    ]);
    let binance = parse_binance(&value, first, second).expect("retain exact Binance sibling");
    let source = FakeSource::new(vec![
        Ok(binance),
        Err(FetchFailure::Missing),
        Ok(vec![SpotCandle {
            open_ms: second * 1_000,
            close_ms: second * 1_000 + 59_999,
            open: 43.0,
            close: 43.0,
        }]),
    ]);

    let batch = resolve_rate_batch(&source, 0, "BTC", &[first, second]);

    assert!(batch.missing.is_empty());
    assert!(batch.transient.is_none());
    assert_eq!(batch.ready.len(), 2);
    let first_rate = batch
        .ready
        .iter()
        .find(|rate| rate.minute_utc == first)
        .expect("valid Binance minute");
    assert_eq!(first_rate.provider, "binance_spot");
    assert_eq!(first_rate.symbol, "BTCUSDT");
    assert_eq!(first_rate.rate_usdt, 42.0);
    let second_rate = batch
        .ready
        .iter()
        .find(|rate| rate.minute_utc == second)
        .expect("exact fallback minute");
    assert_eq!(second_rate.provider, "bybit_spot");
    assert_eq!(second_rate.symbol, "BTCUSDT");
    assert_eq!(second_rate.rate_usdt, 43.0);
    assert_eq!(
        source.calls.into_inner().expect("take fake calls"),
        vec![
            (
                "binance_spot".to_string(),
                "BTCUSDT".to_string(),
                first,
                second,
            ),
            (
                "binance_spot".to_string(),
                "USDTBTC".to_string(),
                first,
                second,
            ),
            (
                "bybit_spot".to_string(),
                "BTCUSDT".to_string(),
                first,
                second,
            ),
        ]
    );
}

/// Breakage: skipping a Binance row before proving an integer close time would hide structural
/// response corruption as route absence, so reconciliation would stop retrying bad data.
#[test]
fn binance_missing_close_time_remains_transient() {
    let minute = 1_700_000_040;
    let value = serde_json::json!([[minute * 1_000, "10.0", "11.0", "9.0", "42.0", "123.0"]]);

    assert_eq!(
        parse_binance(&value, minute, minute),
        Err(FetchFailure::Transient(
            "binance candle has no integer close time".to_string()
        ))
    );
}

/// Bybit returns string fields under `result.list`; flattening it as a Binance array would mark a
/// valid fallback candle missing and prevent mixed-quote coverage from completing.
#[test]
fn bybit_parser_reads_enveloped_string_fields() {
    let minute = 1_700_000_040;
    let value = serde_json::json!({
        "retCode": 0,
        "result": {
            "list": [[
                (minute * 1_000).to_string(), "10.0", "12.0", "9.0", "11.25", "123"
            ]]
        }
    });
    let candle = parse_bybit(&value, minute, minute)
        .expect("parse Bybit candle")
        .into_iter()
        .next()
        .expect("one Bybit candle");
    assert_eq!(candle.open_ms, minute * 1_000);
    assert_eq!(candle.close_ms, minute * 1_000 + 59_999);
    assert_eq!(candle.close, 11.25);
}

/// Hard-coding Hyperliquid's token or universe index would silently route a different asset after
/// metadata changes. The neutral pair must be derived from token references and the market index.
#[test]
fn hyperliquid_spot_metadata_discovers_dynamic_pair_indexes() {
    let value = serde_json::json!({
        "tokens": [
            {"name": "USDC", "index": 0},
            {"name": "USDH", "index": 360},
            {"name": "OTHER", "index": 9}
        ],
        "universe": [
            {"tokens": [360, 0], "index": 230},
            {"tokens": [9, 0], "index": 17}
        ]
    });

    let markets = parse_hyperliquid_markets(&value).expect("parse spot metadata");

    assert_eq!(markets.get("USDH/USDC").map(String::as_str), Some("@230"));
    assert_eq!(markets.get("OTHER/USDC").map(String::as_str), Some("@17"));
}

/// A successor must use Hyperliquid's open field while an exact minute keeps using its close;
/// conflating them makes the historical result depend on movement after the first available tick.
#[test]
fn hyperliquid_parser_retains_distinct_open_and_close_prices() {
    let minute = 1_700_000_040;
    let value = serde_json::json!([{
        "t": minute * 1_000,
        "T": minute * 1_000 + 59_999,
        "o": "0.998",
        "c": "1.004"
    }]);

    let candle = parse_hyperliquid(&value, minute, minute)
        .expect("parse Hyperliquid candle")
        .into_iter()
        .next()
        .expect("one candle");

    assert_eq!(candle.open, 0.998);
    assert_eq!(candle.close, 1.004);
}

/// Breakage: synthesizing a missing Hyperliquid close timestamp lets an incomplete provider row
/// masquerade as a fully closed minute and enter the user's historical valuation.
#[test]
fn hyperliquid_parser_rejects_a_missing_close_timestamp() {
    let minute = 1_700_000_040;
    let value = serde_json::json!([{
        "t": minute * 1_000,
        "o": "0.998",
        "c": "1.004"
    }]);

    assert!(matches!(
        parse_hyperliquid(&value, minute, minute),
        Err(FetchFailure::Transient(error)) if error.contains("close time")
    ));
}

/// Replacing Binance's structured `-1121` check with a blanket 4xx rule would permanently cache
/// endpoint or parameter failures as missing markets; only the exchange's invalid-symbol response
/// may advance canonical fallback.
#[test]
fn only_structured_binance_invalid_symbol_is_permanent() {
    let invalid_symbol = serde_json::json!({"code": -1121, "msg": "Invalid symbol."});
    assert_eq!(
        classify_binance_status(400, &invalid_symbol),
        Err(FetchFailure::Missing)
    );
    assert!(matches!(
        classify_binance_status(404, &serde_json::json!({"code": -1})),
        Err(FetchFailure::Transient(_))
    ));
}

/// Breakage: removing the message-qualified `10001` arm would reproduce the observed endless
/// `current_rates/provider` retry, while matching every `10001` would hide real client/API bugs as
/// absent symbols. Missing `retMsg` must remain retryable for the same reason.
#[test]
fn only_bybit_invalid_or_observed_unsupported_symbols_are_permanent() {
    let invalid_symbol = serde_json::json!({"retCode": 10029, "retMsg": "symbol invalid"});
    assert_eq!(
        parse_bybit(&invalid_symbol, 1_700_000_040, 1_700_000_040),
        Err(FetchFailure::Missing)
    );
    let unsupported = serde_json::json!({
        "retCode": 10001,
        "retMsg": "  Not supported symbols \r\n"
    });
    assert_eq!(
        parse_bybit(&unsupported, 1_700_000_040, 1_700_000_040),
        Err(FetchFailure::Missing)
    );
    assert_eq!(
        parse_bybit(
            &serde_json::json!({"retCode": 10001, "retMsg": "request parameter error"}),
            1_700_000_040,
            1_700_000_040,
        ),
        Err(FetchFailure::Transient(
            "bybit retCode 10001: request parameter error".to_string()
        ))
    );
    assert_eq!(
        parse_bybit(
            &serde_json::json!({"retCode": 10001}),
            1_700_000_040,
            1_700_000_040,
        ),
        Err(FetchFailure::Transient(
            "bybit retCode 10001: missing retMsg".to_string()
        ))
    );
}

/// Breakage: returning a parser's raw transient from `resolve_rate_batch` would again reduce the
/// user-facing stall reason to `retCode 10001`, hiding which provider and symbol must be checked;
/// falling through after it would also hide the failed preferred route.
#[test]
fn transient_bybit_fault_names_the_route_code_and_message() {
    let minute = 1_700_000_040;
    let failure = parse_bybit(
        &serde_json::json!({"retCode": 10001, "retMsg": "request parameter error"}),
        minute,
        minute,
    )
    .expect_err("generic parameter failure stays transient");
    let source = FakeSource::new(vec![
        Err(FetchFailure::Missing),
        Err(FetchFailure::Missing),
        Err(failure),
    ]);

    assert_eq!(
        resolve_rate_batch(&source, 8, "USDC", &[minute]).transient,
        Some("bybit_spot USDCUSDT: bybit retCode 10001: request parameter error".to_string())
    );
    assert_eq!(
        source.calls.into_inner().expect("take fake calls").len(),
        3,
        "a transient direct Bybit route must stop before inverse fallback"
    );
}

/// Empty fallback routes must not turn a primary outage into a proven absence.
#[test]
fn outage_with_no_fallback_retains_retryable_failure() {
    let source = FakeSource::new(vec![
        Err(FetchFailure::Unavailable("timeout".into())),
        Err(FetchFailure::Missing),
        Err(FetchFailure::Missing),
    ]);
    let batch = resolve_rate_batch(&source, 8, "USDC", &[1_700_000_040]);
    assert!(batch.ready.is_empty());
    assert!(batch.missing.is_empty());
    assert!(batch.transient.expect("retryable").contains("timeout"));
    assert!(matches!(
        classify_http_error(ureq::Error::Timeout(ureq::Timeout::Global)),
        FetchFailure::Unavailable(_)
    ));
}

/// A timeout in the response body is an outage, not malformed JSON or a missing symbol.
#[test]
fn body_timeout_keeps_transport_classification() {
    struct TimedOut;
    impl std::io::Read for TimedOut {
        /// Simulate a socket timeout after response headers have arrived.
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "fixture timeout",
            ))
        }
    }
    let response = ureq::http::Response::builder()
        .body(ureq::Body::builder().reader(TimedOut))
        .expect("response");
    assert!(matches!(
        read_response(response, "binance"),
        Err(FetchFailure::Unavailable(_))
    ));
    let response = ureq::http::Response::builder()
        .body(ureq::Body::builder().data("broken"))
        .expect("response");
    assert!(matches!(
        read_response(response, "binance"),
        Err(FetchFailure::Transient(_))
    ));
}

/// A host any other part of the terminal was told to leave alone is not asked for a rate either, and
/// the resolver hears of an outage: it may take the rate from another provider and must not record
/// the minute as having none.
#[test]
fn a_host_closed_for_the_terminal_is_not_asked_for_rates() {
    let gate: &'static ReplayGate = Box::leak(Box::default());
    let source = HttpSpotRateSource::with_gate(gate);
    for (provider, route) in [
        ("binance_spot", KlineRoute::BinanceSpot),
        ("bybit_spot", KlineRoute::Bybit),
        ("hyperliquid_spot", KlineRoute::Hyperliquid),
    ] {
        gate.honour_retry_after(route.host(), Instant::now(), 600);
        let minute = 1_700_000_040;
        assert_eq!(
            source.candles(provider, "BTCUSDT", minute, minute),
            Err(FetchFailure::Unavailable(format!(
                "{} is on hold",
                route.host()
            )))
        );
    }
}

/// A search for the next traded minute may span weeks; booked as one page it would let the rates
/// spend the budget the charts of the same address count on. Weights from the venue's documentation:
/// 20, and one more per 60 candles, of which it keeps 5000.
#[test]
fn a_long_hyperliquid_search_books_what_it_can_cost() {
    let minute = 1_700_000_040;
    for (minutes, weight) in [(1, 21), (1_440, 44), (100_000, 104)] {
        let end = minute + (minutes - 1) * 60;
        assert_eq!(hyperliquid_candles_weight(minute, end), weight, "{minutes}");
    }
}

/// Bybit reports its limits and outages inside an HTTP 200. Read as bad data they would neither
/// stop the other callers of the host nor let another provider answer.
#[test]
fn bybit_limits_inside_an_answer_are_outages() {
    for code in [10000, 10006, 10016, 10018] {
        let value = serde_json::json!({"retCode": code, "retMsg": "busy"});
        assert_eq!(
            parse_bybit(&value, 1_700_000_040, 1_700_000_040),
            Err(FetchFailure::Unavailable(format!(
                "bybit retCode {code}: busy"
            )))
        );
    }
}

/// One candle in each provider's own shape, answered by that provider's parser.
///
/// Args:
///     open_ms: Candle open time in Unix milliseconds.
///     open: Open price as the provider sent it.
///     close: Close price as the provider sent it.
///     first: First requested UTC minute in Unix seconds.
///     last: Last requested UTC minute in Unix seconds.
///
/// Returns:
///     Provider name, its names of the open and the close field, and its parser's answer.
fn parse_with_every_provider(
    open_ms: i64,
    open: &Value,
    close: &Value,
    first: i64,
    last: i64,
) -> [(
    &'static str,
    [&'static str; 2],
    Result<Vec<SpotCandle>, FetchFailure>,
); 3] {
    let close_ms = open_ms + 59_999;
    let binance = serde_json::json!([[open_ms, open, "12", "9", close, "123", close_ms]]);
    let bybit = serde_json::json!({
        "retCode": 0,
        "result": {"list": [[open_ms.to_string(), open, "12", "9", close, "123"]]}
    });
    let hyperliquid = serde_json::json!([{"t": open_ms, "T": close_ms, "o": open, "c": close}]);
    [
        (
            "binance",
            ["open", "close"],
            parse_binance(&binance, first, last),
        ),
        ("bybit", ["open", "close"], parse_bybit(&bybit, first, last)),
        (
            "hyperliquid",
            ["o", "c"],
            parse_hyperliquid(&hyperliquid, first, last),
        ),
    ]
}

/// A price the provider did not send as numeric text is a broken answer that names the provider and
/// the field; the open is read first. Skipping the row instead would record the minute as having no
/// rate at all.
#[test]
fn a_price_that_is_not_numeric_text_names_its_provider_and_field() {
    let minute = 1_700_000_040;
    let good = Value::from("10.5");
    for bad in [Value::from("n/a"), Value::from(10.5), Value::Null] {
        for (open, close, field) in [(&bad, &good, 0), (&good, &bad, 1), (&bad, &bad, 0)] {
            for (provider, fields, answer) in
                parse_with_every_provider(minute * 1_000, open, close, minute, minute)
            {
                assert_eq!(
                    answer,
                    Err(FetchFailure::Transient(format!(
                        "{provider} candle has no numeric {}",
                        fields[field]
                    )))
                );
            }
        }
    }
}

/// Only the candle that opens exactly on a requested minute prices it: a neighbour or an unaligned
/// one is left out before its prices are read, and an answer left empty means the minute has none.
#[test]
fn only_a_candle_on_a_requested_minute_is_kept() {
    let minute = 1_700_000_040;
    let on_time = minute * 1_000;
    let (open, close) = (Value::from("10.5"), Value::from("11.25"));
    for (provider, _, answer) in parse_with_every_provider(on_time, &open, &close, minute, minute) {
        assert_eq!(
            answer,
            Ok(vec![SpotCandle {
                open_ms: on_time,
                close_ms: on_time + 59_999,
                open: 10.5,
                close: 11.25,
            }]),
            "{provider}"
        );
    }
    let broken = Value::from("n/a");
    let last = minute + 120;
    for open_ms in [on_time - 60_000, on_time + 180_000, on_time + 60_001] {
        for (provider, _, answer) in
            parse_with_every_provider(open_ms, &broken, &broken, minute, last)
        {
            assert_eq!(answer, Err(FetchFailure::Missing), "{provider} {open_ms}");
        }
    }
}
