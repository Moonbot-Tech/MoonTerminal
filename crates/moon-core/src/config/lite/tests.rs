use super::*;
use crate::config::WindowLayout;

/// Protects the upgrade path: a `layout.toml` written before Lite existed must load and resolve to
/// FULL mode. Seeding an established profile, or a `LiteCfg::default` with `on: true`, would hide
/// half the main window from every existing user on update.
#[test]
fn an_old_layout_without_the_section_loads_in_full_mode() {
    let old = "default_workspace_mode = \"classic\"\n\
               [quiet]\n\
               manual_on = false\n";
    let mut layout: WindowLayout = toml::from_str(old).expect("old layout must still parse");
    layout.apply_profile_defaults(ProfileAge::Established);
    assert!(
        layout.lite.is_none(),
        "an established profile is not seeded"
    );
    assert!(!resolve(layout.lite.as_ref()).on, "no section means Full");
    assert_eq!(lite_limits(layout.lite.as_ref()), None);
}

/// Protects the newcomer seed and its "seed, not override" rule: a first run with no section opens
/// in Lite, and a first run that somehow already stored one keeps it.
#[test]
fn a_first_run_is_seeded_with_lite_and_a_stored_choice_wins() {
    let seeded = first_run_lite(ProfileAge::FirstRun, None).expect("first run seeds");
    assert!(seeded.on);
    assert_eq!(seeded.size_buttons(), SIZE_BUTTONS_DEFAULT);
    assert_eq!(seeded.sell_buttons(), SELL_BUTTONS_DEFAULT);

    let stored = LiteCfg::default();
    assert_eq!(first_run_lite(ProfileAge::FirstRun, Some(&stored)), None);
    assert_eq!(first_run_lite(ProfileAge::Established, None), None);

    let mut layout = WindowLayout::default();
    layout.apply_profile_defaults(ProfileAge::FirstRun);
    assert!(layout.lite.as_ref().is_some_and(|cfg| cfg.on));
}

/// Protects the round trip of a stored choice through `layout.toml`, and the lenient read: a
/// malformed section must cost only Lite (back to Full), never the whole window layout.
#[test]
fn the_section_round_trips_and_a_malformed_one_is_dropped_alone() {
    let mut layout = WindowLayout::default();
    let mut cfg = LiteCfg {
        on: true,
        ..LiteCfg::default()
    };
    cfg.set_size_buttons(5);
    cfg.set_shown("header.clock", true, false);
    layout.lite = Some(cfg.clone());
    let text = toml::to_string(&layout).expect("layout serializes");
    let back: WindowLayout = toml::from_str(&text).expect("layout parses back");
    assert_eq!(back.lite, Some(cfg));

    let broken = "default_workspace_mode = \"auto-trading\"\nlite = \"yes\"\n";
    let back: WindowLayout =
        toml::from_str(broken).expect("a bad lite value must not fail the file");
    assert_eq!(back.lite, None);
    assert_eq!(
        back.default_workspace_mode(),
        crate::config::WorkspaceMode::AutoTrading
    );
}

/// Protects the counts' bounds on read: a hand-edited zero must still show one size button, since
/// an order always has a size; and the override map keeps only real choices.
#[test]
fn counts_are_clamped_and_defaults_are_not_stored() {
    let cfg = LiteCfg {
        on: true,
        size_buttons: 0,
        sell_buttons: 40,
        controls: BTreeMap::new(),
    };
    assert_eq!(cfg.size_buttons(), 1);
    assert_eq!(cfg.sell_buttons(), 6);

    let mut cfg = LiteCfg::default();
    cfg.set_shown("toolbar.live", true, false);
    assert!(!cfg.shows("toolbar.live", true));
    cfg.set_shown("toolbar.live", true, true);
    assert!(
        cfg.controls.is_empty(),
        "a value equal to the default is not an override"
    );
    assert!(cfg.shows("toolbar.live", true));

    cfg.set_shown("header.ticker", false, true);
    cfg.set_size_buttons(6);
    cfg.on = true;
    cfg.reset_to_newcomer();
    assert!(cfg.controls.is_empty());
    assert_eq!(cfg.size_buttons(), SIZE_BUTTONS_DEFAULT);
    assert!(cfg.on, "the reset leaves the mode switch alone");
}

/// Protects the value-integrity rule: a selected size past the visible buttons moves onto the LAST
/// visible one (not the first), and an engaged sell slot past the visible ones falls back to TP.
#[test]
fn a_selection_past_the_visible_buttons_is_moved_on_screen() {
    let mut trade = GroupTradeSettings {
        order_size_sel: 4,
        ..GroupTradeSettings::default()
    };
    trade.exit.fixed_sell_slot = Some(3);
    assert!(bound_trade_selection(&mut trade, 3, 2));
    assert_eq!(trade.order_size_sel, 2, "F5 with three buttons moves to F3");
    assert_eq!(
        trade.exit.fixed_sell_slot, None,
        "S3 with two buttons falls back to TP"
    );

    // Already on screen: nothing moves, and the caller is told so.
    let mut trade = GroupTradeSettings {
        order_size_sel: 1,
        ..GroupTradeSettings::default()
    };
    trade.exit.fixed_sell_slot = Some(2);
    assert!(!bound_trade_selection(&mut trade, 3, 2));
    assert_eq!(trade.order_size_sel, 1);
    assert_eq!(trade.exit.fixed_sell_slot, Some(2));

    // Zero sell buttons: any engaged slot goes.
    trade.exit.fixed_sell_slot = Some(1);
    assert!(bound_trade_selection(&mut trade, 1, 0));
    assert_eq!(trade.order_size_sel, 0);
    assert_eq!(trade.exit.fixed_sell_slot, None);
}
