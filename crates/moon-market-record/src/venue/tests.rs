use super::{Brand, MarketKind, Venue, deep_volume_is_quote, venue};
use crate::symbol::Exchange;

/// Pin the COIN-M ordinal and keep unlisted venues free of quote-volume assumptions.
#[test]
fn listed_and_unlisted_codes_resolve_independently() {
    let coin_m = Venue {
        brand: Brand::Binance,
        kind: MarketKind::Quarterly,
    };
    assert_eq!(venue(6), Some(coin_m));
    assert_eq!(coin_m.naming(), Exchange::BinanceCoinM);
    assert!(deep_volume_is_quote(6));
    assert_eq!(venue(221), None);
    assert!(!deep_volume_is_quote(221));
}
