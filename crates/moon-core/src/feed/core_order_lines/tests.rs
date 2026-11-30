use std::sync::Arc;

use super::*;

/// A point of the core's chart geometry at `ms` and `price`.
fn point(ms: i64, price: f64) -> moonproto::ReportTracePoint {
    moonproto::ReportTracePoint {
        time: moonproto::MoonTime::from_unix_millis(ms),
        price,
    }
}

/// A figure on `market` of `order_type` with the given points.
fn figure(
    market: &str,
    order_type: moonproto::OrderType,
    native: i64,
    points: Vec<moonproto::ReportTracePoint>,
) -> moonproto::OrderLine {
    moonproto::OrderLine {
        line_id: native as u64,
        order_uid: None,
        native_order_id: native,
        market: market.to_string(),
        exchange: moonproto::ExchangeCode::Binance,
        base_currency: moonproto::BaseCurrency::BTC,
        order_type,
        stop_price: 0.0,
        stop_time: moonproto::MoonTime::from_unix_millis(0),
        points: Arc::from(points),
        temporary_point: None,
    }
}

/// A closed, cancelled entry segment on `market`.
fn segment(market: &str, native: i64, close: Option<i64>) -> moonproto::OrderLineSegment {
    moonproto::OrderLineSegment {
        order_uid: Some(7),
        native_order_id: native,
        market: market.to_string(),
        exchange: moonproto::ExchangeCode::Binance,
        base_currency: moonproto::BaseCurrency::BTC,
        order_type: moonproto::OrderType::Buy,
        is_closed: close.is_some(),
        canceled: true,
        is_short: false,
        create_time: moonproto::MoonTime::from_unix_millis(1_000_000),
        close_time: close.map(moonproto::MoonTime::from_unix_millis),
        mean_price: 1.25,
    }
}

/// Only the requested market's lines survive, an undrawable type and a pointless figure are
/// dropped, and an open segment keeps no close time.
#[test]
fn a_snapshot_keeps_the_requested_markets_drawable_lines() {
    let lines = vec![
        figure(
            "ACEUSDT",
            moonproto::OrderType::Buy,
            1,
            vec![point(1_000_000, 1.2), point(1_060_000, 1.3)],
        ),
        figure(
            "BTCUSDT",
            moonproto::OrderType::Buy,
            2,
            vec![point(1_000_000, 1.0)],
        ),
        figure(
            "ACEUSDT",
            moonproto::OrderType::Sell,
            3,
            vec![point(0, 1.0), point(5, -1.0)],
        ),
    ];
    let segments = vec![
        segment("ACEUSDT", 1, Some(2_000_000)),
        segment("ACEUSDT", 4, None),
        segment("BTCUSDT", 2, Some(2_000_000)),
    ];

    let snapshot = core_order_lines_from_proto("ACEUSDT", &lines, Some(&segments));

    assert_eq!(snapshot.figures.len(), 1);
    assert_eq!(snapshot.figures[0].native_order_id, 1);
    assert_eq!(snapshot.figures[0].trace.kind, ArchivedLineKind::Entry);
    assert_eq!(snapshot.point_count(), 2);
    assert_eq!(snapshot.segments.len(), 2);
    assert_eq!(snapshot.segments[0].close_ms, Some(2_000_000.0));
    assert!(snapshot.segments[0].canceled && snapshot.segments[0].closed);
    assert_eq!(snapshot.segments[1].close_ms, None);
    assert!(!snapshot.segments[1].closed);
}
