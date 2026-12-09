use super::*;
use moonproto::state::TopOfBook;

#[test]
fn expiry_and_reconnect_release_the_lease() {
    assert_eq!(
        lease_terminal(|| false, false, true),
        Some(("connection_changed", true))
    );
    assert_eq!(
        lease_terminal(|| false, false, false),
        Some(("connection_changed", false))
    );
    assert_eq!(
        lease_terminal(|| true, true, true),
        Some(("expired", false))
    );
    assert_eq!(lease_terminal(|| true, false, true), None);
}

#[test]
fn market_and_book_kind_count_matching_applies_and_select_the_latest() {
    let apply = |name: &str, kind, is_full| {
        Event::OrderBook(OrderBookEvent::Apply {
            #[cfg(feature = "moonproto-diagnostics")]
            market_index: 42,
            #[cfg(feature = "moonproto-diagnostics")]
            seq: 4,
            market_name: Some(name.into()),
            kind,
            is_full,
            top: TopOfBook::default(),
        })
    };
    let other = apply("ETHUSDT", OrderBookKind::Futures, false);
    let spot = apply("DOGEUSDT", OrderBookKind::Spot, false);
    let first = apply("DOGEUSDT", OrderBookKind::Futures, false);
    let last = apply("DOGEUSDT", OrderBookKind::Futures, true);
    assert_eq!(
        drained_applies(
            &[first, other, last, spot],
            "DOGEUSDT",
            OrderBookKind::Futures
        ),
        Some((true, 2))
    );
    assert_eq!(
        drained_applies(&[], "DOGEUSDT", OrderBookKind::Futures),
        None
    );
}
