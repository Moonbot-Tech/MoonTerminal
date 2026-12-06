use super::*;
use moonproto::{
    MoonTime, OrderLinePoint, OrderType, ReportChartFigure, ReportChartOrderLines,
    ReportChartPrice, ReportChartPrices,
    state::{MiniCandle, TradeHistoryRow},
};

fn selection(view: &str) -> Selection {
    serde_json::from_value(json!({"core":"9","report_uid":i64::MIN.to_string(),"view":view}))
        .unwrap()
}

fn fixture() -> ReportChart {
    let trade = TradeHistoryRow {
        time: MoonTime::from_unix_millis(111),
        price: 2.5,
        qty: -0.0,
    };
    ReportChart {
        report_uid: i64::MIN,
        trades: Some(vec![trade; 1001]),
        mini_candles: None,
        prices: Some(ReportChartPrices {
            last_price: Vec::new(),
            last_avg_price: Vec::new(),
            mark_price: Vec::new(),
        }),
        order_lines: Some(ReportChartOrderLines {
            segments: Vec::new(),
            figures: vec![ReportChartFigure {
                native_order_id: Some(i64::MAX),
                order_type: OrderType::Sell,
                stop_time: MoonTime::ZERO,
                stop_price: 0.0,
                points: (0..202)
                    .map(|i| OrderLinePoint {
                        time: MoonTime::from_unix_millis(123),
                        price: 0.123456789012345 + f64::from(i),
                    })
                    .collect(),
            }],
        }),
    }
}

#[test]
fn summary_and_pages_bound_nested_geometry_and_preserve_signed_keys_and_empty_sections() {
    let chart = fixture();
    let summary = project(&selection("summary"), &chart).unwrap();
    assert_eq!(summary["sections"][0]["count"], 1001);
    assert_eq!(summary["sections"][0]["first_observed_ms"], 111);
    assert_eq!(summary["sections"][1]["state"], "omitted_or_unsupported");
    assert_eq!(summary["sections"][4]["state"], "empty");
    assert!(summary.to_string().len() < 3500);
    let args: Selection =
        serde_json::from_value(summary["sections"][3]["read"]["arguments"].clone()).unwrap();
    let figures = project(&args, &chart).unwrap();
    let mut points: Selection =
        serde_json::from_value(figures["rows"][0][6]["arguments"].clone()).unwrap();
    assert_eq!(points.report_uid, i64::MIN.to_string());
    points.limit = Some(100);
    let first = project(&points, &chart).unwrap();
    assert_eq!(first["rows"].as_array().unwrap().len(), 100);
    assert_eq!(first["rows"][0], json!([123, 0.123456789012345_f64]));
    let next: Selection = serde_json::from_value(first["next_page"]["arguments"].clone()).unwrap();
    assert_eq!(next.figure_index, Some(0));
    assert_eq!(next.keys().unwrap().2, Sections::ORDER_LINES);
    assert_eq!(
        project(&next, &chart).unwrap()["rows"][0],
        json!([123, 0.123456789012345_f64 + 100.0])
    );
    let mut trades = selection("trades");
    trades.tail = Some(true);
    let tail = project(&trades, &chart).unwrap();
    assert_eq!(tail["offset"], 976);
    assert_eq!(tail["rows"][0], json!([111, 2.5, "sell", 0.0]));
    assert_eq!(tail["has_more"], false);
}

#[test]
fn unset_geometry_times_keep_their_points_and_page_positions() {
    let mut chart = fixture();
    let figures = &mut chart.order_lines.as_mut().unwrap().figures;
    let price = 0.123456789012345_f64;
    let first_time = MoonTime::from_unix_millis(300);
    figures[0].points = [
        first_time,
        MoonTime::ZERO,
        MoonTime::from_unix_millis(200),
        first_time,
    ]
    .into_iter()
    .enumerate()
    .map(|(index, time)| OrderLinePoint {
        time,
        price: price + index as f64,
    })
    .collect();
    figures.push(ReportChartFigure {
        native_order_id: Some(-7),
        order_type: OrderType::Sell,
        stop_time: MoonTime::from_unix_millis(400),
        stop_price: price,
        points: Vec::new(),
    });

    let page = project(&selection("figures"), &chart).unwrap();
    assert_eq!(page["rows"][0][0], 0);
    assert!(page["rows"][0][3].is_null());
    assert_eq!(page["rows"][0][5], 4);
    assert_eq!(page["rows"][1][0], 1);
    assert_eq!(page["rows"][1][1], "-7");
    assert_eq!(page["rows"][1][3], 400);
    assert_eq!(page["rows"][1][4], json!(price));

    let mut points: Selection =
        serde_json::from_value(page["rows"][0][6]["arguments"].clone()).unwrap();
    points.limit = Some(2);
    let first = project(&points, &chart).unwrap();
    assert_eq!(first["figure_index"], 0);
    assert_eq!(first["offset"], 0);
    assert_eq!(first["count"], 4);
    assert_eq!(first["rows"], json!([[300, price], [null, price + 1.0]]));
    let next: Selection = serde_json::from_value(first["next_page"]["arguments"].clone()).unwrap();
    let second = project(&next, &chart).unwrap();
    assert_eq!(second["figure_index"], 0);
    assert_eq!(second["offset"], 2);
    assert_eq!(
        second["rows"],
        json!([[200, price + 2.0], [300, price + 3.0]])
    );
    assert_eq!(second["has_more"], false);
}

#[test]
fn selection_and_chart_errors_never_turn_unknown_into_empty() {
    let args = selection("trades");
    assert_eq!(args.keys().unwrap(), (9, i64::MIN, Sections::TRADES));
    assert!(selection("move_points").keys().is_err());
    let mut bad = args.clone();
    bad.report_uid = "9223372036854775808".into();
    assert!(bad.keys().is_err());
    assert!(project(&bad, &fixture()).is_err());
    bad = args.clone();
    bad.tail = Some(true);
    bad.offset = Some(0);
    assert!(bad.keys().is_err());
    use moonproto::ReportChartError::*;
    for (error, status) in [
        (FileUnavailable, "file_unavailable"),
        (TimedOut, "timed_out"),
        (Interrupted, "interrupted"),
        (InvalidResponse, "invalid_response"),
        (Core("refused".into()), "core_refused"),
    ] {
        let reply = failure(&args, error);
        assert_eq!(reply["status"], status);
        assert!(reply.get("rows").is_none());
    }
}

#[test]
fn time_window_keeps_trade_file_order_equal_times_and_paged_coverage() {
    let mut chart = fixture();
    chart.trades = Some(
        [
            (130, 1.25, 1.0),
            (111, 1.5, -0.0),
            (120, 1.75, -3.0),
            (111, 2.0, 0.125),
            (75, 4.0, 1.0),
        ]
        .into_iter()
        .map(|(time, price, qty)| TradeHistoryRow {
            time: MoonTime::from_unix_millis(time),
            price,
            qty,
        })
        .collect(),
    );
    let mut args = selection("trades");
    args.from_ms = Some(111);
    args.to_ms = Some(120);
    args.limit = Some(2);
    assert!(args.keys().is_ok());
    let first = project(&args, &chart).unwrap();
    assert_eq!(first["count"], 3);
    assert_eq!(
        first["rows"],
        json!([[111, 1.5, "sell", 0.0], [120, 1.75, "sell", 3.0]])
    );
    assert_eq!(first["coverage"]["stored_count"], 5);
    assert_eq!(
        first["coverage"]["stored_observed_utc_ms"],
        json!([75, 130])
    );
    assert_eq!(
        first["coverage"]["selected_observed_utc_ms"],
        json!([111, 120])
    );
    assert_eq!(first["coverage"]["continuous_market_coverage"], Value::Null);
    let next: Selection = serde_json::from_value(first["next_page"]["arguments"].clone()).unwrap();
    assert_eq!(
        (next.from_ms, next.to_ms, next.offset),
        (Some(111), Some(120), Some(2))
    );
    assert!(next.keys().is_ok());
    let last = project(&next, &chart).unwrap();
    assert_eq!(last["rows"], json!([[111, 2.0, "buy", 0.125]]));
    assert_eq!(
        last["coverage"]["returned_observed_utc_ms"],
        json!([111, 111])
    );
    assert!(last.get("next_page").is_none());
    args.tail = Some(true);
    let tail = project(&args, &chart).unwrap();
    assert_eq!(tail["offset"], 1);
    assert_eq!(
        tail["rows"],
        json!([[120, 1.75, "sell", 3.0], [111, 2.0, "buy", 0.125]])
    );
}

#[test]
fn time_window_preserves_candle_and_independent_price_stamps_without_filling_gaps() {
    let mut chart = fixture();
    chart.mini_candles = Some(vec![MiniCandle {
        time: MoonTime::from_unix_millis(115),
        cnt: 9,
        min_price: 1.25,
        max_price: 2.5,
        buy_vol: 3.0,
        sell_vol: 4.0,
    }]);
    let stamp = |time, price| ReportChartPrice {
        time: MoonTime::from_unix_millis(time),
        price,
    };
    let prices = chart.prices.as_mut().unwrap();
    prices.last_price = vec![stamp(119, 1.25), stamp(124, 2.0)];
    prices.last_avg_price = vec![stamp(124, 1.125)];
    prices.mark_price = vec![stamp(117, 1.0), stamp(120, 1.5)];
    for (view, expected) in [
        ("mini_candles", json!([[115, 9, 1.25, 2.5, 3.0, 4.0]])),
        ("last_price", json!([[119, 1.25]])),
        ("last_avg_price", json!([])),
        ("mark_price", json!([[117, 1.0], [120, 1.5]])),
    ] {
        let mut args = selection(view);
        args.from_ms = Some(115);
        args.to_ms = Some(120);
        assert!(args.keys().is_ok());
        let result = project(&args, &chart).unwrap();
        assert_eq!(result["rows"], expected);
        if view == "last_avg_price" {
            assert_eq!(result["state"], "empty");
            assert_eq!(
                result["coverage"]["stored_observed_utc_ms"],
                json!([124, 124])
            );
            assert_eq!(result["coverage"]["selected_observed_utc_ms"], Value::Null);
        }
    }
}

#[test]
fn time_window_requires_paired_bounds_and_excludes_only_untimed_points_when_selected() {
    let mut args = selection("summary");
    args.from_ms = Some(100);
    assert!(args.keys().is_err());
    args.to_ms = Some(125);
    assert!(args.keys().is_err());
    args.view = View::Figures;
    assert!(args.keys().is_err());
    args.view = View::Segments;
    assert!(args.keys().is_err());
    args.view = View::MovePoints;
    assert!(args.keys().is_err());
    args.figure_index = Some(0);
    args.to_ms = Some(99);
    assert!(args.keys().is_err());
    args.to_ms = Some(MAX_EXACT_JSON_MS + 1);
    assert!(args.keys().is_err());
    args.to_ms = Some(123);
    args.limit = Some(2);
    assert!(args.keys().is_ok());
    let mut chart = fixture();
    let points = &mut chart.order_lines.as_mut().unwrap().figures[0].points;
    points[0].time = MoonTime::ZERO;
    points[1].time = MoonTime::from_unix_millis(124);
    let result = project(&args, &chart).unwrap();
    assert_eq!(result["count"], 200);
    assert_eq!(result["coverage"]["stored_count"], 202);
    assert_eq!(
        result["coverage"]["selected_observed_utc_ms"],
        json!([123, 123])
    );
    let next: Selection = serde_json::from_value(result["next_page"]["arguments"].clone()).unwrap();
    assert_eq!(
        (next.figure_index, next.from_ms, next.to_ms),
        (Some(0), Some(100), Some(123))
    );
    let failed = failure(&next, moonproto::ReportChartError::FileUnavailable);
    assert_eq!(failed["requested_utc_ms"], json!([100, 123]));
    assert!(failed.get("rows").is_none());
}
