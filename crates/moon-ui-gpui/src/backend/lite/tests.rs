//! Group and server selection limits under mixed shortcut policies.

use super::*;

/// A non-silencing group must keep its hidden hotkey selection on the next coordination tick.
#[test]
fn server_keeps_slot_five_until_its_owner_silences() {
    let mut layout = WindowLayout::default();
    let mut groups = [GroupConfig::new("GROUP_A"), GroupConfig::new("GROUP_B")];
    let mut server = GroupTradeSettings {
        order_size_sel: 4,
        ..Default::default()
    };
    server.exit.fixed_sell_slot = Some(5);
    for group in &mut groups {
        group.trade = server.clone();
        layout.lite_by_group.insert(
            group.name.clone(),
            LiteCfg {
                on: true,
                size_buttons: 2,
                sell_buttons: 2,
                ..Default::default()
            },
        );
    }
    layout.lite_silence_by_group.insert("GROUP_B".into(), false);
    assert!(bound_selections(
        &layout,
        &mut groups,
        std::iter::once(("GROUP_B", &mut server))
    ));
    assert_eq!(groups[0].trade.order_size_sel, 1);
    assert_eq!(groups[1].trade.order_size_sel, 4);
    assert_eq!(server.order_size_sel, 4);
    assert_eq!(server.exit.fixed_sell_slot, Some(5));

    layout.lite_silence_by_group.insert("GROUP_B".into(), true);
    assert!(bound_selections(
        &layout,
        &mut groups,
        std::iter::once(("GROUP_B", &mut server))
    ));
    assert_eq!(groups[1].trade.order_size_sel, 1);
    assert_eq!(server.order_size_sel, 1);
    assert_eq!(server.exit.fixed_sell_slot, None);
    assert!(!bound_selections(
        &layout,
        &mut groups,
        std::iter::once(("GROUP_B", &mut server))
    ));
}

/// An unrelated Full group must not leave a hidden size or sell preset live on A's server.
#[test]
fn phase_one_regression_unrelated_full_group() {
    let mut layout = WindowLayout::default();
    layout.lite_by_group.insert(
        "A".into(),
        LiteCfg {
            on: true,
            size_buttons: 2,
            sell_buttons: 2,
            ..Default::default()
        },
    );
    let mut groups = [GroupConfig::new("A"), GroupConfig::new("B")];
    let mut server = GroupTradeSettings {
        order_size_sel: 4,
        ..Default::default()
    };
    server.exit.fixed_sell_slot = Some(5);
    bound_selections(&layout, &mut groups, std::iter::once(("A", &mut server)));
    assert_eq!(server.order_size_sel, 1);
    assert_eq!(server.exit.fixed_sell_slot, None);
}

/// The same resolved F5/S5 actions must survive dispatch and the next tick together.
#[test]
fn preset_flag_controls_hidden_slot_dispatch_and_clamping() {
    for silence in [false, true] {
        let mut layout = WindowLayout::default();
        layout.lite_by_group.insert(
            "A".into(),
            LiteCfg {
                on: true,
                size_buttons: 2,
                sell_buttons: 2,
                ..Default::default()
            },
        );
        layout.lite_silence_by_group.insert("A".into(), silence);
        let mut groups = [GroupConfig::new("A")];
        groups[0].trade.order_size_sel = 0;
        for action in [HotkeyAction::OrderSize(4), HotkeyAction::SellPreset(4)] {
            if !Backend::hotkey_silenced(&layout, "A", action) {
                match action {
                    HotkeyAction::OrderSize(index) => groups[0].trade.order_size_sel = index,
                    HotkeyAction::SellPreset(index) => {
                        groups[0].trade.exit.fixed_sell_slot = Some(index + 1)
                    }
                    _ => unreachable!(),
                }
            }
        }
        assert!(!bound_selections(&layout, &mut groups, std::iter::empty()));
        assert_eq!(groups[0].trade.order_size_sel, if silence { 0 } else { 4 });
        assert_eq!(
            groups[0].trade.exit.fixed_sell_slot,
            (!silence).then_some(5)
        );
    }
}
