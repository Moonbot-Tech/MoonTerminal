use super::*;
use moon_core::feed::{ArchivedOrderTrace, Tick};
use moon_core::market::price_recorder::PriceSample;
use moon_core::market::trade_replay::TileSource;

fn window(from_ms: i64, to_ms: i64) -> Window {
    Window {
        core: 2,
        market: "BTCUSDT".into(),
        expected_exchange: None,
        from_ms,
        to_ms,
        view: WindowView::Spans,
        offset: 0,
        limit: None,
    }
}

#[test]
fn covered_quiet_gap_and_later_unread_page_remain_separate() {
    let w = window(10, PAGE_MS + 10);
    let spans = vec![
        StoredSpan {
            from_ms: 0,
            to_ms: 12,
            ticks: vec![],
            source: TileSource::Core,
        },
        StoredSpan {
            from_ms: 20,
            to_ms: 22,
            ticks: vec![Tick {
                time_ms: 22.0,
                price: 2.5,
                qty: 1.0,
                side: Side::Sell,
            }],
            source: TileSource::Station,
        },
    ];
    let v = w.tape("4:00000000", spans).unwrap();
    assert_eq!(v["spans"][0]["quiet"], true);
    assert_eq!(v["spans"][1]["sell_prints"], 1);
    assert_eq!(v["spans"][1]["price_range"], json!([2.5, 2.5]));
    assert_eq!(v["page_utc_ms"], json!([10, PAGE_MS + 9]));
    assert_eq!(v["gaps_utc_ms"], json!([[13, 19], [23, PAGE_MS + 9]]));
    let next = &v["next_page"]["arguments"];
    assert_eq!(next["from_ms"], PAGE_MS + 10);
    assert_eq!(next["to_ms"], PAGE_MS + 10);
    assert_eq!(next["expected_exchange"], "4:00000000");
    assert!(Selection::parse(next).is_ok());
    let last = window(PAGE_MS + 10, PAGE_MS + 10)
        .tape("4:00000000", vec![])
        .unwrap();
    assert_eq!(last["gaps_utc_ms"], json!([[PAGE_MS + 10, PAGE_MS + 10]]));
    assert!(last.get("next_page").is_none());
}

#[test]
fn price_carry_is_confined_to_one_span_and_clipped() {
    let sample = |t_ms, bid| PriceSample {
        t_ms,
        bid,
        ask: bid + 1.0,
        mark: bid + 0.125,
        funding: None,
    };
    let spans = vec![
        PriceSpan {
            from_ms: 1,
            to_ms: 25,
            samples: vec![sample(1, 2.0), sample(16, 3.0)],
        },
        PriceSpan {
            from_ms: 30,
            to_ms: 45,
            samples: vec![sample(30, 4.0), sample(43, 99.0)],
        },
    ];
    let v = window(10, 40).prices("venue", spans);
    assert!(v["spans"][0].get("carried_in").is_none());
    assert_eq!(v["spans"][0]["effective_state_rows"], 2);
    assert_eq!(v["spans"][0]["mark_range"], json!([2.125, 3.125]));
    assert_eq!(v["gaps_utc_ms"], json!([[26, 29]]));
    assert_eq!(v["spans"][1]["raw_update_count"], Value::Null);
    assert_eq!(v["spans"][1]["bid_range"], json!([4.0, 4.0]));
}

#[test]
fn exact_signed_key_and_source_specific_selectors() {
    let ok = json!({"core":"2","source":"traces","report_uid":"-9223372036854775808"});
    assert!(Selection::parse(&ok).is_ok());
    for key in ["0", "-0", "01", "9223372036854775808"] {
        let mut args = ok.clone();
        args["report_uid"] = json!(key);
        assert!(Selection::parse(&args).is_err());
    }
    for args in [
        json!({"core":"2","source":"traces","report_uid":"-1","market":"BTCUSDT"}),
        json!({"core":"2","source":"traces","report_uid":"-1","expected_exchange":"4:00000000"}),
        json!({"core":"2","source":"traces","report_uid":"-1","from_ms":1}),
        json!({"core":"2","source":"prices","market":"BTCUSDT","from_ms":3,"to_ms":2}),
        json!({"core":"2","source":"tape","market":"BTCUSDT","exchange":"arbitrary","from_ms":1,"to_ms":2}),
        json!({"core":"2","source":"tape","market":"BTCUSDT","from_ms":1,"to_ms":2,"view":"states"}),
        json!({"core":"2","source":"prices","market":"BTCUSDT","from_ms":1,"to_ms":2,"view":"prints"}),
        json!({"core":"2","source":"tape","market":"BTCUSDT","from_ms":1,"to_ms":2,"limit":100}),
        json!({"core":"2","source":"tape","market":"BTCUSDT","from_ms":1,"to_ms":2,"view":"prints","limit":101}),
    ] {
        assert!(Selection::parse(&args).is_err());
    }
    let valid = json!({"core":"2","source":"prices","market":"BTCUSDT","from_ms":0,"to_ms":0});
    let host = crate::mcp::Host::station();
    assert!(Selection::parse(&valid).unwrap().read(None, &host).is_err());
}

#[test]
fn tape_and_price_continuations_refuse_a_different_scoped_venue() {
    let original_venue = "17:12ab34ef";
    let other_venue = "17:ab12ef34";
    let w = window(10, PAGE_MS + 10);
    for (source, first_page) in [
        ("tape", w.tape(original_venue, vec![]).unwrap()),
        ("prices", w.prices(original_venue, vec![])),
    ] {
        let next = &first_page["next_page"]["arguments"];
        assert_eq!(next["source"], source);
        assert_eq!(next["market"], "BTCUSDT");
        assert_eq!(next["expected_exchange"], original_venue);
        let continuation = Selection::parse(next).unwrap();
        let host = crate::mcp::Host::station();
        let error = continuation.read(Some(other_venue), &host).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("archive venue differs from expected_exchange")
        );
        let (Selection::Tape(w) | Selection::Prices(w)) = continuation else {
            panic!("expected tape or price continuation");
        };
        assert_eq!(
            w.scoped_exchange(Some(original_venue)).unwrap(),
            original_venue
        );

        let mut direct = next.to_owned();
        direct.as_object_mut().unwrap().remove("expected_exchange");
        let (Selection::Tape(w) | Selection::Prices(w)) = Selection::parse(&direct).unwrap() else {
            panic!("expected tape or price window");
        };
        assert_eq!(w.scoped_exchange(Some(other_venue)).unwrap(), other_venue);
    }
}

#[test]
fn trace_status_ties_order_and_continuation_use_filed_geometry() {
    let mut trace = Trace {
        core: 2,
        report_uid: "-4".into(),
        offset: 0,
        from_ms: None,
        to_ms: None,
    };
    assert_eq!(trace.project(None)["status"], "not_filed");
    let empty = trace.project(Some(&TraceEntry::Empty { checked_at_ms: 42 }));
    assert_eq!(empty["status"], "filed_empty");
    assert_eq!(empty["checked_at_ms"], 42);
    assert_eq!(
        trace.project(Some(&TraceEntry::Lines(vec![].into())))["status"],
        "no_decodable_points"
    );
    let p = 2.000000000001_f64;
    let entry = TraceEntry::Lines(
        vec![ArchivedOrderTrace {
            own: false,
            kind: ArchivedLineKind::Exit,
            stop_time_ms: None,
            stop_price: None,
            points: (0..65).map(|_| (1000.0, p)).collect(),
        }]
        .into(),
    );
    let first = trace.project(Some(&entry));
    assert_eq!(first["rows"].as_array().unwrap().len(), 64);
    assert_eq!(
        first["rows"][63],
        json!([0, 63, false, "exit", 1000.0, p, null, null])
    );
    let next = &first["next_page"]["arguments"];
    assert_eq!(next["report_uid"], "-4");
    assert_eq!(next["offset"], 64);
    assert!(next.get("expected_exchange").is_none());
    assert!(Selection::parse(next).is_ok());
    trace.offset = 64;
    let last = trace.project(Some(&entry));
    assert_eq!(last["rows"][0][1], 64);
    assert!(last.get("next_page").is_none());
}

#[test]
fn trace_window_filters_point_coordinates_without_changing_geometry_order_or_indexes() {
    let args = json!({"core":"2","source":"traces","report_uid":"-4","from_ms":20,"to_ms":40});
    let Selection::Traces(trace) = Selection::parse(&args).unwrap() else {
        panic!()
    };
    let points = [(40.0, 3.0), (19.9, 2.0), (20.5, 1.0), (40.1, 4.0)]
        .into_iter()
        .chain((0..63).map(|_| (30.0, 5.0)))
        .collect();
    let entry = TraceEntry::Lines(
        vec![ArchivedOrderTrace {
            own: false,
            kind: ArchivedLineKind::Entry,
            stop_time_ms: None,
            stop_price: None,
            points,
        }]
        .into(),
    );
    let first = trace.project(Some(&entry));
    assert_eq!(first["requested_utc_ms"], json!([20, 40]));
    assert_eq!(first["decodable_points"], 67);
    assert_eq!(first["selected_points"], 65);
    assert_eq!(first["stored_observed_utc_ms"], json!([19.9, 40.1]));
    assert_eq!(first["selected_observed_utc_ms"], json!([20.5, 40.0]));
    assert_eq!(
        first["rows"][0],
        json!([0, 0, false, "entry", 40.0, 3.0, null, null])
    );
    assert_eq!(
        first["rows"][1],
        json!([0, 2, false, "entry", 20.5, 1.0, null, null])
    );
    let next = &first["next_page"]["arguments"];
    assert_eq!(next["from_ms"], 20);
    assert_eq!(next["to_ms"], 40);
    let Selection::Traces(trace) = Selection::parse(next).unwrap() else {
        panic!()
    };
    let last = trace.project(Some(&entry));
    assert_eq!(last["row_offset"], 64);
    assert_eq!(last["rows"][0][1], 66);
    assert!(last.get("next_page").is_none());
}

#[test]
fn tape_prints_keep_equal_stamps_file_order_side_signed_quantity_and_coverage() {
    use moon_core::market::trade_replay::trade_cache::{decode_prints, encode_prints};
    let span = |from_ms, to_ms, ticks: Vec<Tick>, source| StoredSpan {
        from_ms,
        to_ms,
        ticks: decode_prints(&encode_prints(&ticks)).unwrap(),
        source,
    };
    let tick = |time_ms, price, qty, side| Tick {
        time_ms,
        price,
        qty,
        side,
    };
    let spans = vec![
        span(
            0,
            10,
            vec![
                tick(8.0, 99.0, 6.0, Side::Sell),
                tick(10.0, 1.25, -2.0, Side::Buy),
                tick(10.0, 2.5, 0.125, Side::Sell),
            ],
            TileSource::Venue,
        ),
        span(14, 16, vec![], TileSource::Core),
        span(
            20,
            20,
            vec![tick(20.0, 3.5, 4.0, Side::Sell)],
            TileSource::Core,
        ),
        span(
            21,
            21,
            vec![tick(21.0, 5.0, 6.0, Side::Buy)],
            TileSource::Unknown(14),
        ),
    ];
    let args = json!({"core":"2","source":"tape","market":"BTCUSD_PERP",
        "from_ms":9,"to_ms":PAGE_MS + 10,"view":"prints","limit":1});
    let Selection::Tape(w) = Selection::parse(&args).unwrap() else {
        panic!()
    };
    let first = w.tape("6:00000000", spans.clone()).unwrap();
    assert_eq!(
        first["market_key"],
        json!({"exchange":"6:00000000","market":"BTCUSD_PERP"})
    );
    assert_eq!(
        first["rows"],
        json!([[10, 1.25, -2.0, "buy", "Venue", "contracts"]])
    );
    assert_eq!(first["selected_rows_in_time_page"], 4);
    assert_eq!(
        first["covered_utc_ms"],
        json!([[9, 10], [14, 16], [20, 21]])
    );
    assert_eq!(
        first["gaps_utc_ms"],
        json!([[11, 13], [17, 19], [22, PAGE_MS + 8]])
    );
    let next = &first["next_page"]["arguments"];
    assert_eq!(next["from_ms"], 9);
    assert_eq!(next["offset"], 1);
    assert_eq!(next["limit"], 1);
    assert_eq!(next["expected_exchange"], "6:00000000");
    let Selection::Tape(w) = Selection::parse(next).unwrap() else {
        panic!()
    };
    let second = w.tape("6:00000000", spans.clone()).unwrap();
    assert_eq!(
        second["rows"],
        json!([[10, 2.5, 0.125, "sell", "Venue", "contracts"]])
    );
    let Selection::Tape(w) = Selection::parse(&second["next_page"]["arguments"]).unwrap() else {
        panic!()
    };
    let third = w.tape("6:00000000", spans.clone()).unwrap();
    assert_eq!(
        third["rows"],
        json!([[20, 3.5, 4.0, "sell", "Core", "base_asset"]])
    );
    let Selection::Tape(w) = Selection::parse(&third["next_page"]["arguments"]).unwrap() else {
        panic!()
    };
    let fourth = w.tape("6:00000000", spans).unwrap();
    assert_eq!(
        fourth["rows"],
        json!([[21, 5.0, 6.0, "buy", "Unknown(14)", null]])
    );
    let next = &fourth["next_page"]["arguments"];
    assert_eq!(next["from_ms"], PAGE_MS + 9);
    assert_eq!(next["offset"], 0);
    assert_eq!(next["expected_exchange"], "6:00000000");
    let Selection::Tape(w) = Selection::parse(next).unwrap() else {
        panic!()
    };
    let last = w.tape("6:00000000", vec![]).unwrap();
    assert_eq!(last["covered_utc_ms"], json!([]));
    assert_eq!(last["rows"], json!([]));
    assert!(last.get("next_page").is_none());
}

#[test]
fn tape_prints_fail_closed_on_overlap_and_invalid_decoded_order() {
    let mut w = window(10, 20);
    w.view = WindowView::Prints;
    let span = |from_ms, to_ms, ticks| StoredSpan {
        from_ms,
        to_ms,
        ticks,
        source: TileSource::Core,
    };
    assert!(
        w.tape("venue", vec![span(10, 15, vec![]), span(15, 20, vec![])])
            .is_err()
    );
    let tick = |time_ms| Tick {
        time_ms,
        price: 2.0,
        qty: 3.0,
        side: Side::Buy,
    };
    assert!(
        w.tape("venue", vec![span(10, 20, vec![tick(15.0), tick(14.0)])])
            .is_err()
    );
    assert!(
        w.tape("venue", vec![span(10, 20, vec![tick(21.0)])])
            .is_err()
    );
}

#[test]
fn venue_quantity_uses_supported_routes_and_leaves_archive_only_or_unknown_units_open() {
    assert_eq!(venue_quantity_unit("4:00000000"), Some("base_asset"));
    assert_eq!(venue_quantity_unit("6:00000000"), Some("contracts"));
    assert_eq!(venue_quantity_unit("2:00000000"), None);
    assert_eq!(venue_quantity_unit("255:00000000"), None);
    assert_eq!(venue_quantity_unit("venue"), None);
}

#[test]
fn price_states_keep_effective_time_and_never_carry_over_a_gap() {
    let mut w = window(10, 40);
    w.view = WindowView::States;
    w.limit = Some(2);
    let sample = |t_ms, bid| PriceSample {
        t_ms,
        bid,
        ask: bid + 1.0,
        mark: bid + 0.125,
        funding: None,
    };
    let spans = vec![
        PriceSpan {
            from_ms: 1,
            to_ms: 25,
            samples: vec![sample(10, 2.0), sample(15, 99.0), sample(15, 3.0)],
        },
        PriceSpan {
            from_ms: 30,
            to_ms: 45,
            samples: vec![sample(32, 5.0), sample(43, 99.0)],
        },
    ];
    let exchange = "4:00000000";
    let summary = window(10, 40).prices(exchange, spans.clone());
    assert_eq!(summary["spans"][0]["effective_state_rows"], 3);
    assert_eq!(summary["spans"][0]["bid_range"], json!([2.0, 99.0]));
    let first = w.prices(exchange, spans.clone());
    assert_eq!(
        first["rows"],
        json!([[10, 14, 2.0, 3.0, 2.125], [15, 25, 3.0, 4.0, 3.125]])
    );
    assert_eq!(summary["covered_utc_ms"], first["covered_utc_ms"]);
    assert_eq!(first["selected_rows_in_time_page"], 3);
    assert_eq!(first["covered_utc_ms"], json!([[10, 25], [32, 40]]));
    assert_eq!(first["gaps_utc_ms"], json!([[26, 31]]));
    assert_eq!(first["raw_update_count"], Value::Null);
    let next = &first["next_page"]["arguments"];
    assert_eq!(next["from_ms"], 10);
    assert_eq!(next["to_ms"], 40);
    assert_eq!(next["offset"], 2);
    assert_eq!(next["expected_exchange"], exchange);
    let Selection::Prices(w) = Selection::parse(next).unwrap() else {
        panic!()
    };
    let last = w.prices(exchange, spans);
    assert_eq!(last["rows"], json!([[32, 40, 5.0, 6.0, 5.125]]));
    assert!(last.get("next_page").is_none());
}

#[test]
fn legacy_overlap_tail_is_effective_state_with_unknown_raw_updates() {
    // The local reader trims legacy [100,150] behind a preferred [100,120].
    // Its legacy sample at 100 becomes replay state effective at 121.
    let sample = |t_ms, bid| PriceSample {
        t_ms,
        bid,
        ask: bid + 1.0,
        mark: bid,
        funding: None,
    };
    let spans = vec![
        PriceSpan {
            from_ms: 100,
            to_ms: 120,
            samples: vec![sample(100, 30.0)],
        },
        PriceSpan {
            from_ms: 121,
            to_ms: 150,
            samples: vec![sample(121, 20.0)],
        },
    ];
    let v = window(100, 150).prices("venue", spans);
    let tail = &v["spans"][1];
    assert_eq!(
        (tail["from_ms"].as_i64(), tail["to_ms"].as_i64()),
        (Some(121), Some(150))
    );
    assert_eq!(tail["effective_state_rows"], 1);
    assert_eq!(tail.get("raw_update_count"), Some(&Value::Null));
    assert_eq!(tail["bid_range"], json!([20.0, 20.0]));
    assert!(tail.get("carried_in").is_none());
}

/// Another host's tape is read from its own file, described in its words, and not created when it
/// is not there.
#[test]
fn a_hosts_own_tape_file_is_named_by_the_host_and_never_created() {
    let mut host = crate::mcp::Host::station();
    let name = format!("moon-ai-no-tape-{}.sqlite", std::process::id());
    host.tape = std::env::temp_dir().join(name);
    host.words.station_tape = "Copied from the user's server.";
    let args = json!({"core":"2","source":"tape","market":"BTCUSDT","from_ms":1,"to_ms":2,"view":"prints"});
    let answer = Selection::parse(&args)
        .unwrap()
        .read(Some("4:00000000"), &host)
        .unwrap();
    assert_eq!(answer["gaps_utc_ms"], json!([[1, 2]]));
    assert_eq!(answer["lineage"]["Station"], host.words.station_tape);
    assert!(!host.tape.exists());
}
