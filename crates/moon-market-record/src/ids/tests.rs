use super::{PRICE_LINE_GAP, PricePoint};

/// Gaps retain their timestamp and are distinct from positive market prices.
#[test]
fn gap_is_a_timed_negative_price_sentinel() {
    let point = PricePoint::gap(42.0);
    assert_eq!(point.time_ms, 42.0);
    assert_eq!(point.price, -1.0);
    assert_eq!(point.price, PRICE_LINE_GAP);
    assert!(point.is_gap());
    assert!(
        !PricePoint {
            time_ms: 42.0,
            price: 1.0
        }
        .is_gap()
    );
}
