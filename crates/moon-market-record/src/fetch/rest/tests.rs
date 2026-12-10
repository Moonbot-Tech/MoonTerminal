use serde_json::json;

use super::*;

/// An HTTP success with no usable book is absence, including a blank or invalid body.
#[test]
fn book_ticker_accepts_empty_answers_without_a_transport_failure() {
    for body in [
        "",
        "{}",
        r#"{"symbol":"XALPHA","bidPrice":"2","askPrice":"1"}"#,
    ] {
        let response = ureq::http::Response::builder()
            .status(200)
            .body(ureq::Body::builder().data(body))
            .unwrap();
        assert_eq!(decode_book_ticker(response, "XALPHA").unwrap(), None);
        assert_eq!(exchange_notice().status, 200);
    }
}

/// A malformed error body must not turn deterministic 400s into host outages; limit statuses
/// and venue-specific permanent errors must retain their original precedence.
#[test]
fn decode_separates_request_faults_from_host_failures() {
    let response = |status, body: &'static str| {
        ureq::http::Response::builder()
            .status(status)
            .body(ureq::Body::builder().data(body))
            .unwrap()
    };
    for body in ["bad bounds", "{}"] {
        assert!(matches!(
            decode_and_classify(response(400, body), "bitget", bitget::classify_fills),
            Err(FetchError::RequestFault(_))
        ));
    }
    assert_eq!(
        decode_and_classify(
            response(400, "{\"code\":\"40034\"}"),
            "bitget",
            bitget::classify_fills
        ),
        Err(FetchError::UnknownSymbol)
    );
    for status in [403, 408, 500, 503] {
        assert!(matches!(
            decode_and_classify(response(status, "{}"), "bitget", bitget::classify_fills),
            Err(FetchError::Transient(_))
        ));
    }
    for status in [418, 429] {
        assert!(matches!(
            decode_and_classify(
                response(status, "bad body"),
                "bitget",
                bitget::classify_fills
            ),
            Err(FetchError::Throttled { .. })
        ));
    }
}

/// `rest/mod.rs:split_no_fill` reading a zero only as a JSON number, or only as text, lets one
/// venue's spelling of "nothing traded" back into the hole check as a malformed row — and the
/// page it sits on is refused with a host backoff, the outage of 2026-09-21 on Gate futures.
#[test]
fn split_no_fill_reads_every_spelling_of_zero_and_keeps_the_rest() {
    let rows = vec![
        json!({"q": 0}),
        json!({"q": "0"}),
        json!({"q": "0.000"}),
        json!({"q": -0.0}),
        json!({"q": "1.5"}),
        json!({"q": 2}),
        // No quantity at all, or text that is not a number: not a zero, so it stays for the
        // row parser to reject — a malformed row must still count as one.
        json!({"p": "1"}),
        json!({"q": "n/a"}),
    ];
    let (fills, no_fill) = split_no_fill(&rows, "q");
    assert_eq!(no_fill, 4);
    assert_eq!(fills.len(), 4);
    assert_eq!(fills[0]["q"], json!("1.5"));
    assert_eq!(fills[1]["q"], json!(2));
}

/// `rest/binance.rs:parse_agg_trades` refusing a page over a zero-quantity row sends the host
/// into a backoff for a row that holds no fill — the same trap Gate futures sprang, on the one
/// route whose docs never mention a zero either. Binance stands in for the routes that share
/// the split; the Gate futures fixture pins the venue it was recorded on.
#[test]
fn binance_skips_a_zero_quantity_row_and_still_refuses_a_malformed_one() {
    let row = |id: u64, qty: &str| json!({"a": id, "T": 5_000, "p": "10", "q": qty, "m": false});
    let page =
        binance::parse_agg_trades(&json!([row(1, "1"), row(2, "0"), row(3, "2")]), 5_000, 10)
            .expect("a zero-quantity row is no fill, not a refusal");
    assert_eq!(page.ticks.len(), 2);
    let malformed = binance::parse_agg_trades(&json!([row(1, "1"), row(2, "abc")]), 5_000, 10);
    assert!(
        matches!(malformed, Err(FetchError::Transient(ref text)) if text.contains("1 unparseable")),
        "{malformed:?}"
    );
    // Nothing but zero rows on a full page: an empty page whose cursor still moves on.
    let dead = json!([row(1, "0"), row(2, "0")]);
    let page = binance::parse_agg_trades(&dead, 5_000, 2).expect("a dead page parses");
    assert!(page.ticks.is_empty());
    assert!(
        page.next.is_some(),
        "the venue's row count, not the fill count, fills a page"
    );
}
