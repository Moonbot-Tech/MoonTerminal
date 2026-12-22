//! Wire-format regressions for shared Mini App response allocations.

use super::*;

/// Uniform fields keep the old wire shape. Mixed values follow the target order, including blanks.
#[test]
fn strategy_mixed_values_extend_only_mixed_fields() {
    let wire = serde_json::json!({
        "name": "Comment", "type_name": "String", "control": "text",
        "choices": [], "value": "same", "default": false
    });
    let mut field: StrategyFieldDto = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(serde_json::to_value(&field).unwrap(), wire);
    field.value = None;
    field.values = vec!["B".into(), String::new(), "A".into()];
    let mixed = serde_json::to_value(field).unwrap();
    assert!(mixed["value"].is_null());
    assert_eq!(mixed["values"], serde_json::json!(["B", "", "A"]));
}

/// Moving Orders rows from Vec to Arc must not change the JSON or deep-clone a cached response.
#[test]
fn orders_shared_rows_keep_the_wire_array_and_clone_cheaply() {
    let dto = OrdersDto {
        orders: Vec::new().into(),
        can_control: true,
    };
    assert_eq!(
        serde_json::to_string(&dto).expect("serialize Orders"),
        r#"{"orders":[],"can_control":true}"#
    );
    let cloned = dto.clone();
    assert!(std::sync::Arc::ptr_eq(&dto.orders, &cloned.orders));
}

/// The Detects contract the page is built against: field names, a string core id, and the card
/// order the host chose. Renaming a field or turning `core` into a number breaks the page.
#[test]
fn detects_wire_shape_is_the_page_contract() {
    let dto = DetectsDto {
        run: "r1".into(),
        now_ms: 1_000,
        detects: vec![DetectDto {
            core: "18446744073709551615".into(),
            core_name: "Core A".into(),
            seq: 7,
            market: "XALPHAUSDT".into(),
            coin: "XALPHA".into(),
            time_ms: 900,
            ttl_ms: 60_000,
            strat_name: String::new(),
            kind: 22,
            kind_label: "AL".into(),
            is_short: false,
            is_alert: true,
            add_to_chart: 0,
            text: "Price crossed".into(),
        }],
    };
    let json: serde_json::Value = serde_json::to_value(&dto).expect("serialize Detects");
    assert_eq!(
        json,
        serde_json::json!({
            "run": "r1",
            "now_ms": 1000,
            "detects": [{
                "core": "18446744073709551615",
                "core_name": "Core A",
                "seq": 7,
                "market": "XALPHAUSDT",
                "coin": "XALPHA",
                "time_ms": 900,
                "ttl_ms": 60000,
                "strat_name": "",
                "kind": 22,
                "kind_label": "AL",
                "is_short": false,
                "is_alert": true,
                "add_to_chart": 0,
                "text": "Price crossed"
            }]
        })
    );
}

/// A chart price travels as a decimal string both ways: what the page sends is read exactly as
/// written, and what the host writes reads back as the same `f64`, never in exponent form.
///
/// Mutation: write prices with `{:e}` or a fixed number of decimals, or read them with
/// `str::parse::<f64>` alone. A tick of `1e-8` then reaches the page as `1e-8` (or `0.00`), and
/// `"NaN"`/`"1e5"` become order prices. Oracle: hand-written decimal literals.
#[test]
fn chart_prices_are_exact_decimal_strings() {
    assert_eq!(price_text(0.00000001), "0.00000001");
    assert_eq!(price_text(64000.5), "64000.5");
    assert_eq!(price_text(0.1 + 0.2), "0.30000000000000004");
    for text in ["0.00000001", "64000.5", "1", "0.30000000000000004", ".5"] {
        let price = parse_price(text).expect(text);
        assert_eq!(
            price_text(price).trim_start_matches('0'),
            text.trim_start_matches('0')
        );
    }
    for text in [
        "", ".", "1e5", "inf", "NaN", "-1", "+1", "0", "0.0", "1.2.3", " 1", "1,5",
    ] {
        assert_eq!(parse_price(text), None, "{text:?}");
    }
    assert_eq!(parse_price(&"1".repeat(33)), None);
}

/// A write's `intent` is the key a retried tap is recognized by: 8 to 64 characters of
/// `[A-Za-z0-9_-]` and nothing else.
#[test]
fn chart_intent_bounds() {
    assert!(intent_ok("abcd-_09"));
    assert!(intent_ok(&"a".repeat(64)));
    assert!(!intent_ok("abc-_09"));
    assert!(!intent_ok(&"a".repeat(65)));
    assert!(!intent_ok("abcd efg"));
    assert!(!intent_ok("abcdéfgh"));
}

/// The chart's book carries the best [`BOOK_DEPTH`] levels a side, best first, each price as the
/// shortest decimal of its `f32` and each quantity likewise, and leaves out a level that is not a
/// positive finite number; an empty book is `null`, and `book` is always on the wire.
///
/// A side with more usable levels than that says it was cut, so the page does not call its last
/// level the end of the book.
///
/// Mutation: widen the price to `f64` before writing it, drop the depth cap, keep a zero-qty
/// level, or count the cut over the unusable levels too. The ladder then shows `0.0025160000664`,
/// ships every level a venue sends per poll, draws a level that is not there, or calls a short
/// book cut.
#[test]
fn the_chart_book_is_its_best_levels_as_exact_decimals() {
    use crate::feed::{Level, OrderBook};
    let level = |price: f32, qty: f32| Level { price, qty };
    let bids: Vec<Level> = (0..BOOK_DEPTH + 40)
        .map(|i| level(0.002516 - i as f32 * 0.000001, 1.5))
        .collect();
    let mut asks = vec![level(0.002517, 0.0), level(f32::NAN, 1.0)];
    asks.extend((0..3).map(|i| level(0.002517 + i as f32 * 0.000001, 12.25)));
    let dto = BookDto::from_book(&OrderBook { bids, asks }, 1_700_000_000_000).expect("a book");
    assert_eq!(dto.bids.len(), BOOK_DEPTH);
    assert_eq!(dto.bids[0], ("0.002516".to_string(), 1.5));
    assert_eq!(dto.asks.len(), 3, "the zero and NaN levels are left out");
    assert!(dto.bids_cut, "the bids went on past the depth");
    assert!(!dto.asks_cut, "every usable ask was kept");
    let wire = serde_json::to_value(&dto).expect("serializes");
    assert_eq!(wire["bids_cut"], serde_json::json!(true));
    assert!(wire.get("asks_cut").is_none(), "an uncut side says nothing");
    assert_eq!(dto.asks[0], ("0.002517".to_string(), 12.25));
    assert_eq!(dto.at_ms, 1_700_000_000_000);
    assert_eq!(BookDto::from_book(&OrderBook::default(), 1), None);
    let wire = serde_json::to_value(CoinTicksDto::default()).expect("serializes");
    assert_eq!(wire["book"], serde_json::Value::Null);
}

/// A full-depth book stays a few kilobytes on the wire: it rides every changed live frame, up to
/// four a second. The levels carry the widest figures a chart sees (eight significant digits of
/// price, a six-figure quantity with decimals), so the bound holds for any real market.
///
/// Mutation: raise [`BOOK_DEPTH`] past a few hundred, or serialize the prices as `f64` — each
/// frame then grows past the bound and the socket carries tens of kilobytes a second.
#[test]
fn the_chart_book_stays_small_at_full_depth() {
    use crate::feed::{Level, OrderBook};
    let side = |sign: f32| -> Vec<Level> {
        (0..BOOK_DEPTH + 50)
            .map(|i| Level {
                price: 0.012_345_67 + sign * i as f32 * 0.000_000_37,
                qty: 123_456.78 + i as f32 * 3.17,
            })
            .collect()
    };
    let dto = BookDto::from_book(
        &OrderBook {
            bids: side(-1.0),
            asks: side(1.0),
        },
        1_765_000_000_000,
    )
    .expect("a book");
    assert_eq!(dto.bids.len() + dto.asks.len(), 2 * BOOK_DEPTH);
    let bytes = serde_json::to_vec(&dto).expect("serializes").len();
    assert!(bytes <= 6 * 1024, "a full book frame is {bytes} bytes");
}

/// The chart's mark line, liquidations, session result and core are on the wire as the page reads
/// them: `[t_ms, "price"]` pairs, `{t_ms, price, qty, side}` objects, a number, `{name, balance}`
/// — and each `null` while the host has none.
#[test]
fn chart_mark_liquidations_and_session_wire_shapes() {
    let empty = serde_json::to_value(CoinTicksDto::default()).expect("serializes");
    for field in ["mark", "liquidations", "session_usd", "chart_core"] {
        assert_eq!(empty[field], serde_json::Value::Null, "{field}");
    }
    let dto = CoinTicksDto {
        mark: Some(vec![(1_000, "0.002481".to_string())]),
        liquidations: Some(vec![LiquidationDto {
            t_ms: 2_000,
            price: "0.0025".to_string(),
            qty: 10.5,
            side: "short",
        }]),
        session_usd: Some(-2.83),
        chart_core: Some(ChartCoreDto {
            name: "BinF1".to_string(),
            balance: CoreBalanceFigureDto {
                state: BalanceStateDto::Stale,
                free: Some(1_234.5),
                total: Some(2_000.0),
                free_text: "1 234.50$".to_string(),
                total_text: "2 000.00$".to_string(),
            },
        }),
        ..Default::default()
    };
    let wire = serde_json::to_value(dto).expect("serializes");
    assert_eq!(wire["mark"], serde_json::json!([[1_000, "0.002481"]]));
    assert_eq!(
        wire["liquidations"],
        serde_json::json!([{"t_ms": 2_000, "price": "0.0025", "qty": 10.5, "side": "short"}])
    );
    assert_eq!(wire["session_usd"], serde_json::json!(-2.83));
    assert_eq!(
        wire["chart_core"],
        serde_json::json!({"name": "BinF1", "balance": {"state": "stale", "free": 1_234.5,
            "total": 2_000.0, "free_text": "1 234.50$", "total_text": "2 000.00$"}})
    );
}
