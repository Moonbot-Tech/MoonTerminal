// Explicit imports, not `use super::*`: the parent pulls in `gpui::*`, whose `test` would shadow
// the built-in attribute.
use super::badge_text;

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
