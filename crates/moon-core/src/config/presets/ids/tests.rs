//! Wire grammar and deterministic allocation under collisions.

use super::*;

/// A bad suffix must never fall back to a known panel.
#[test]
fn accepts_only_complete_names() {
    for name in ["Alerts", "Alerts~az09", "Alerts~aaaaaaaa"] {
        assert_eq!(kind_of(name), Some(BlockKind::Figures));
    }
    assert_eq!(BlockKind::from_panel_name("Alerts~az09"), None);
    assert!(!is_copy("Orders"));
    for name in [
        "Other",
        "Other~abcd",
        "Orders~",
        "Orders~abc",
        "Orders~abcdefghi",
        "Orders~abcD",
        "Orders~ab_c",
        "Orders~ц123",
        "Orders~abcd~ef",
    ] {
        assert_eq!(kind_of(name), None);
        assert!(!is_copy(name));
    }
}

/// Probe past occupied suffixes, including a wrap at the end of the range.
#[test]
fn names_are_repeatable_and_unique() {
    let mut used = std::collections::HashSet::new();
    for seed in 0..10_000 {
        let next = || issue(BlockKind::Orders, seed, &|s| used.contains(s));
        let name = next();
        assert_eq!(name, next());
        assert_eq!(is_copy(&name), seed != 0);
        assert!(used.insert(name));
    }
    assert_eq!(
        issue(BlockKind::Orders, u32::MAX.into(), &|s| s == "Orders"
            || s.ends_with("ffffffff")),
        "Orders~00000000"
    );
}
