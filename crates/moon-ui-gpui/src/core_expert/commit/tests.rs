//! An unstaged coin lift must not become a parameter OK writes to every selected core.

use super::blacklist_lift;

/// Nothing staged: both sides lose the coin and the caller must not stage the field.
///
/// Staging it would send the anchor's blacklist text to every selected core on OK.
#[test]
fn an_unstaged_lift_rewrites_both_sides_and_does_not_stage() {
    let mut base = "XALPHA, WBTC".to_string();
    let draft = "XALPHA, WBTC";
    let lift = blacklist_lift(false, &mut base, draft, "XALPHA");
    assert_eq!(base, " WBTC");
    assert_eq!(lift, base);
    assert!(
        !base
            .split(',')
            .any(|token| token.trim().eq_ignore_ascii_case("XALPHA"))
    );
    assert!(lift.split(',').any(|token| token.trim() == "WBTC"));
}

/// A staged blacklist stays the only field the caller rewrites, and the base is left alone.
///
/// Rewriting the base as well would make the field look unchanged and drop a parameter the
/// user had already staged.
#[test]
fn a_staged_lift_rewrites_only_the_draft() {
    let mut base = "XALPHA, WBTC".to_string();
    let draft = "XALPHA, ETH";
    let lift = blacklist_lift(true, &mut base, draft, "XALPHA");
    assert_eq!(base, "XALPHA, WBTC");
    assert_eq!(lift, " ETH");
    assert!(lift.split(',').any(|token| token.trim() == "ETH"));
}
