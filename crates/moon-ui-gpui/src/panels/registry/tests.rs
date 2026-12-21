// Explicit imports (not `use super::*`): the crate's panel modules re-export `gpui::*`, whose
// `test` macro would shadow the built-in `#[test]` and recurse. The rule is kept uniform.
use crate::panels::registry::{DOCK_PANELS, home_ordered_names};
use crate::persistence::panel_meta::tab_label;

/// Removing a panel's translation key would expose its internal name on dock and window tabs.
#[test]
fn every_registry_panel_has_a_localized_label() {
    let _locale = crate::test_locale::force("en");
    // Adding a panel to the registry but forgetting its label reddens here rather than shipping an
    // English tab caption. The oracle (panel_meta::tab_label) is an independent file.
    for kind in DOCK_PANELS {
        assert!(
            tab_label(kind.name).is_some(),
            "{} is a registered dock panel but has no entry in panel_meta::tab_label",
            kind.name
        );
    }
}

#[test]
fn panel_names_are_unique() {
    // A copy-paste that duplicates a name would make `find` shadow one entry silently.
    let mut seen = std::collections::HashSet::new();
    for kind in DOCK_PANELS {
        assert!(seen.insert(kind.name), "duplicate panel name {}", kind.name);
    }
}

/// `registry.rs:DOCK_PANELS` changing Log from `Some(6)` to `Some(3)` must fail here; otherwise
/// the diagnostic tab appears before News and Core Status instead of at the end of the home strip.
#[test]
fn home_strip_membership() {
    assert_eq!(
        home_ordered_names(),
        [
            "Orders",
            "Assets",
            "Report",
            "Alerts",
            "News",
            "CoreStatus",
            "Log",
        ]
    );
}

/// Coins is restored by its stable name and stays off the default home strip.
#[test]
fn coins_restores_by_stable_name_and_is_not_a_home_tab() {
    let _locale = crate::test_locale::force("en");
    let kind = crate::panels::registry::find("Coins").expect("Coins registered");
    assert_eq!(kind.home_order, None);
    assert!(!home_ordered_names().contains(&"Coins"));
    assert!(tab_label("Coins").is_some());
}

/// BtcMini is restored by its stable name and stays off the default home strip.
#[test]
fn btc_mini_restores_by_stable_name_and_is_not_a_home_tab() {
    let _locale = crate::test_locale::force("en");
    let kind = crate::panels::registry::find("BtcMini").expect("BtcMini registered");
    assert_eq!(kind.home_order, None);
    assert!(!home_ordered_names().contains(&"BtcMini"));
    assert!(tab_label("BtcMini").is_some());
    assert!(tab_label("DetectsStrip").is_some());
}
