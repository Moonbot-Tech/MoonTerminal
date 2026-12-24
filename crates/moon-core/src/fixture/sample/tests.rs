use super::{
    catalog_version, exact_pair, price_tick, prints, resolve, screener_rows, search, ticker,
};

/// The whole point of the gate: a process with no bench is every normal run, and a catalog answering
/// there would offer a live core's search markets it does not have, or show it an invented price.
#[test]
fn nothing_answers_outside_a_capture_run() {
    assert!(search("ace", 10).is_empty());
    assert_eq!(resolve("ACE"), None);
    assert!(screener_rows(1).is_empty());
    assert_eq!(catalog_version(), None);
    assert_eq!(exact_pair("BTC", "USDT"), None);
    assert_eq!(price_tick("BTCUSDT"), None);
    assert!(ticker("BTCUSDT").is_none());
    assert!(prints("BTCUSDT", 0, 60_000).is_none());
}
