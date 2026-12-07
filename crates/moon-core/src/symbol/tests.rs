use super::{coin_list_separator, coin_of_market};

/// One key, both spellings: the report side and the list side must land on it.
/// The list side and the report side must land on the same keys, deduplicated.
#[test]
fn parse_list_dedups_by_key() {
    let l = super::parse_coin_list("BTC, btc_rp ;; ETH\nmith");
    assert_eq!(l.len(), 3, "BTC and btc_rp are one coin: {l:?}");
    assert!(l.contains("MITH"));
    assert!(super::parse_coin_list("  ").is_empty());
    // A JSON-array spelling must not produce bracketed pseudo-coins.
    let j = super::parse_coin_list("[\"BTC\",\"ETH\"]");
    assert_eq!(j.len(), 2, "{j:?}");
    assert!(j.contains("BTC") && j.contains("ETH"));
}

#[test]
fn coin_plain() {
    assert_eq!(coin_of_market("ADAUSDT"), "ADA");
    assert_eq!(coin_of_market("BTCUSDT"), "BTC");
    assert_eq!(coin_of_market("VANRY_USDT"), "VANRY");
}

#[test]
fn coin_hip3_strips_dex() {
    assert_eq!(coin_of_market("xyz:BIRD"), "BIRD");
    assert_eq!(coin_of_market("xyz:BIRDUSDC"), "BIRD");
}

/// The quote drives the USD conversion, so an unrecognized one must stay empty rather than
/// guess: a wrong quote silently misprices every size label on that market.
#[test]
fn quote_is_canonical_uppercase_or_empty() {
    assert_eq!(super::resolve_quote("BEAT-USDT-SWAP"), "USDT");
    assert_eq!(super::resolve_quote("btcusdt"), "USDT");
    assert_eq!(super::resolve_quote("KAITO"), "");
    assert_eq!(super::resolve_quote("@206"), "");
}

/// A list is rewritten with the separator it already uses; a field of one entry or none gets the
/// default, and a leading separator run is not taken for the convention.
#[test]
fn coin_list_separator_reuses_the_fields_own() {
    assert_eq!(coin_list_separator("A, B"), ", ");
    assert_eq!(coin_list_separator("a b"), " ");
    assert_eq!(coin_list_separator("A;B"), ";");
    assert_eq!(coin_list_separator(", A,B"), ",");
    assert_eq!(coin_list_separator("A"), ", ");
    assert_eq!(coin_list_separator(""), ", ");
}
