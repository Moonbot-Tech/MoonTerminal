// Explicit imports, not `use super::*`: the parent pulls in `gpui::*`, whose `test` would shadow
// the built-in attribute.
use super::{badge_text, switch_choices};

#[test]
fn a_venue_without_a_book_shows_its_quote_alone() {
    assert_eq!(badge_text(None, Some(" USDT ")), Some("USDT".to_string()));
}

#[test]
fn nothing_is_drawn_before_the_core_names_anything() {
    assert_eq!(badge_text(None, None), None);
    assert_eq!(badge_text(None, Some("")), None);
}

#[test]
fn a_book_is_named_beside_its_settlement_token() {
    assert_eq!(
        badge_text(Some("xyz".to_string()), Some("USDC")),
        Some("xyz · USDC".to_string())
    );
    assert_eq!(
        badge_text(Some("xyz".to_string()), None),
        Some("xyz".to_string())
    );
}

#[test]
fn a_connected_core_offering_several_currencies_gets_a_picker() {
    let offered = ["BTC".to_string(), "ETH".to_string()];
    assert_eq!(switch_choices(&offered, true), Some(&offered[..]));
}

#[test]
fn one_currency_or_a_disconnected_core_stays_a_plain_badge() {
    let one = ["BTC".to_string()];
    assert_eq!(switch_choices(&one, true), None);
    let two = ["BTC".to_string(), "ETH".to_string()];
    assert_eq!(switch_choices(&two, false), None);
}
