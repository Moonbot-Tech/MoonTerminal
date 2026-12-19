use super::*;
use crate::config::WindowLayout;

/// A `layout.toml` written before the tour existed — it has a Lite section, so the reader cannot
/// get past it by failing early — must load, keep its other settings and leave the tour enabled.
#[test]
fn layout_without_the_tour_section_loads_and_auto_starts() {
    let old =
        "profit_monitor_open = true\n\n[lite]\non = true\nsize_buttons = 3\nsell_buttons = 3\n";
    let layout: WindowLayout = toml::from_str(old).expect("old layout.toml must still parse");
    assert!(layout.tour.is_none());
    assert!(layout.profit_monitor_open);
    assert!(layout.lite.as_ref().is_some_and(|lite| lite.on));
    assert!(auto_start(layout.tour.as_ref()));
}

/// The «Don't show again» tick survives a save and a reload, and stops the automatic start.
#[test]
fn disabled_tour_round_trips_through_layout_toml() {
    let layout: WindowLayout =
        toml::from_str("[tour]\ndisabled = true\n").expect("a ticked tour section parses");
    let text = toml::to_string(&layout).expect("layout serializes");
    let back: WindowLayout = toml::from_str(&text).expect("layout reloads");
    assert_eq!(back.tour, Some(TourCfg { disabled: true }));
    assert!(!auto_start(back.tour.as_ref()));
}

/// A malformed hand edit of the section costs that section only, never the whole layout.
#[test]
fn malformed_tour_section_falls_back_without_losing_the_layout() {
    let text = "profit_monitor_open = true\n\n[tour]\ndisabled = \"yes please\"\n";
    let layout: WindowLayout = toml::from_str(text).expect("a bad tour section must not fail");
    assert!(layout.tour.is_none());
    assert!(layout.profit_monitor_open);
}
