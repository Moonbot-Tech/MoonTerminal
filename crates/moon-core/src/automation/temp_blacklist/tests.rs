//! What a temporary ban request may ask for, without a live core.

use super::*;

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|name| (*name).to_owned()).collect()
}

/// Zero hours must lift, never set a row of no length; hours must not reach the core as days.
#[test]
fn hours_become_a_ban_and_zero_becomes_a_lift() {
    let markets = names(&["BTCUSDT"]);
    let ban = vec![("BTCUSDT".to_owned(), Duration::from_secs(129_600))];
    assert_eq!(delta(&markets, 36), (ban, Vec::new()));
    assert_eq!(delta(&markets, 0), (Vec::new(), markets));
}

/// The core ignores 100 days and more, so such a request would look accepted and never hold.
#[test]
fn a_request_the_core_would_drop_is_refused() {
    let one = names(&["BTCUSDT"]);
    assert!(check(&one, 2376).is_ok());
    assert!(check(&one, 2400).is_err());
    assert!(check(&[], 1).is_err());
    assert!(check(&names(&["BTCUSDT", "btcusdt"]), 1).is_err());
}
