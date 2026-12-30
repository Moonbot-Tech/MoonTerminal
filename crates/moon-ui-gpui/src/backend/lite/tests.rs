//! Group and server selection limits under mixed shortcut policies.

use super::*;
use moon_core::config::{LiteCfg, WindowLayout, lite};

/// A legacy fixture has the normal projection cache, with no installed preset or chart hosts.
#[derive(Default)]
struct Legacy {
    cache: crate::backend::bars::BarCache,
    presets: moon_core::config::presets::PresetState,
    charts: std::collections::HashMap<String, crate::chart_tabs::hosts::ChartHosts>,
}

impl Legacy {
    /// Wire the fixture to the same group and inheritance rules as a coordination tick.
    fn rows<'a>(&'a self, layout: &'a WindowLayout) -> BarSource<'a> {
        BarSource {
            layout,
            cache: &self.cache,
            presets: &self.presets,
            charts: &self.charts,
            detached: &[],
        }
    }
}

impl Backend {
    /// Fixture access to an inherited section, independent of any installed ordered rows.
    pub(crate) fn lite_cfg(&self, group: &str) -> LiteCfg {
        lite::resolve(self.layout.lite_for(group))
    }

    /// Simulate a persisted legacy override entering through a profile update.
    pub(crate) fn edit_lite(
        &mut self,
        group: &str,
        edit: impl FnOnce(&mut LiteCfg),
        cx: &mut gpui::Context<Self>,
    ) {
        let mut cfg = lite::resolve(self.layout.lite_for(group));
        edit(&mut cfg);
        if self.layout.lite_for(group) == Some(&cfg) {
            return;
        }
        self.layout.lite_by_group.insert(group.to_owned(), cfg);
        self.bar_cache.invalidate(group);
        self.layout_dirty = true;
        // Bounded BEFORE the publication, so the first frame that draws fewer buttons already draws
        // the selection that the next order will use.
        if self.bound_lite_selection() {
            self.mark_backend_dirty(cx);
        }
        crate::chrome::lite::publish_change(cx);
    }

    /// Tests of a standalone layout must use the live policy without fabricating a full terminal.
    pub(crate) fn layout_hotkey_silenced(
        layout: &WindowLayout,
        group: &str,
        action: HotkeyAction,
    ) -> bool {
        Legacy::default()
            .rows(layout)
            .silenced(group, action, &installed(layout, &[group]))
    }
}

/// These legacy rows are fully installed and have no custom buttons.
fn installed(layout: &WindowLayout, groups: &[&str]) -> VisibleSlots {
    let mut own = VisibleSlots::default();
    for group in groups {
        own.publish(
            group,
            crate::backend::workspace_scope::group_mode(layout, group),
            std::iter::empty(),
        );
    }
    own
}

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
    let known = installed(&layout, &["GROUP_A", "GROUP_B"]);
    assert!(bound_selections(
        &Legacy::default().rows(&layout),
        None,
        &known,
        &mut groups,
        std::iter::once(("GROUP_B", &mut server))
    ));
    assert_eq!(groups[0].trade.order_size_sel, 1);
    assert_eq!(groups[1].trade.order_size_sel, 4);
    assert_eq!(server.order_size_sel, 4);
    assert_eq!(server.exit.fixed_sell_slot, Some(5));

    layout.lite_silence_by_group.insert("GROUP_B".into(), true);
    assert!(bound_selections(
        &Legacy::default().rows(&layout),
        None,
        &known,
        &mut groups,
        std::iter::once(("GROUP_B", &mut server))
    ));
    assert_eq!(groups[1].trade.order_size_sel, 1);
    assert_eq!(server.order_size_sel, 1);
    assert_eq!(server.exit.fixed_sell_slot, None);
    assert!(!bound_selections(
        &Legacy::default().rows(&layout),
        None,
        &known,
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
    bound_selections(
        &Legacy::default().rows(&layout),
        None,
        &installed(&layout, &["A", "B"]),
        &mut groups,
        std::iter::once(("A", &mut server)),
    );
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
            if !Backend::layout_hotkey_silenced(&layout, "A", action) {
                match action {
                    HotkeyAction::OrderSize(index) => groups[0].trade.order_size_sel = index,
                    HotkeyAction::SellPreset(index) => {
                        groups[0].trade.exit.fixed_sell_slot = Some(index + 1)
                    }
                    _ => unreachable!(),
                }
            }
        }
        assert!(!bound_selections(
            &Legacy::default().rows(&layout),
            None,
            &installed(&layout, &["A"]),
            &mut groups,
            std::iter::empty()
        ));
        assert_eq!(groups[0].trade.order_size_sel, if silence { 0 } else { 4 });
        assert_eq!(
            groups[0].trade.exit.fixed_sell_slot,
            (!silence).then_some(5)
        );
    }
}

/// A custom slot must survive the next tick without making intermediate slots,
/// another group or the next preset eligible for a hidden selection.
#[test]
fn own_slots_are_sparse_and_only_extend_the_installed_group() {
    use moon_core::config::{KeySlot, WorkspaceMode};
    crate::test_support::fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::own_slots_are_sparse_and_only_extend_the_installed_group"
        ),
        1,
        |backend, cx| {
            backend.update(cx, |b, _| {
                // Startup has already published the original server's empty set. Replace the
                // groups afterwards to exercise the interval before new rows are installed.
                let initial = &b.config.servers[0].group;
                assert!(
                    b.own_button_slots
                        .for_group(initial, b.workspace_mode(initial))
                        .is_some_and(|slots| slots.is_empty())
                );
                let group = "GROUP_A";
                let other = "GROUP_B";
                b.config.servers[0].group = group.into();
                let mut selected = GroupTradeSettings {
                    order_size_sel: 4,
                    ..Default::default()
                };
                selected.exit.fixed_sell_slot = Some(6);
                b.config.groups.clear();
                for name in [group, other] {
                    let mut row = GroupConfig::new(name);
                    row.trade = selected.clone();
                    b.config.groups.push(row);
                    b.layout
                        .workspace_mode_by_group
                        .insert(name.into(), WorkspaceMode::Classic);
                    b.layout.lite_by_group.insert(
                        name.into(),
                        LiteCfg {
                            on: true,
                            size_buttons: 2,
                            sell_buttons: 2,
                            ..Default::default()
                        },
                    );
                }
                b.config.servers[0].trade = Some(selected.clone());
                b.preview = Some(b.config.clone());
                let slots = [KeySlot::OrderSize(4), KeySlot::SellPreset(5)];
                // The coordination tick can run before either group publishes its rows.
                for name in [group, other] {
                    assert!(
                        b.own_button_slots
                            .for_group(name, WorkspaceMode::Classic)
                            .is_none()
                    );
                }
                assert!(!b.bound_lite_selection());
                assert_eq!(b.config.groups[0].trade, selected);
                assert_eq!(b.config.groups[1].trade, selected);
                assert_eq!(b.config.servers[0].trade.as_ref(), Some(&selected));
                b.set_own_button_slots(other, std::iter::empty());
                b.set_own_button_slots(group, slots.into_iter());
                assert!(b.bound_lite_selection());
                let clamped = |trade: &GroupTradeSettings| {
                    assert_eq!(trade.order_size_sel, 1);
                    assert_eq!(trade.exit.fixed_sell_slot, None);
                };
                for config in [&b.config, b.preview.as_ref().unwrap()] {
                    assert_eq!(config.groups[0].trade, selected);
                    assert_eq!(config.servers[0].trade.as_ref(), Some(&selected));
                    clamped(&config.groups[1].trade);
                }
                assert!(!b.bound_lite_selection());
                b.config.groups[0].trade.order_size_sel = 3;
                b.config.groups[0].trade.exit.fixed_sell_slot = Some(5);
                assert!(b.bound_lite_selection());
                clamped(&b.config.groups[0].trade);
                b.layout
                    .workspace_mode_by_group
                    .insert(group.into(), WorkspaceMode::AutoTrading);
                assert!(!b.bound_lite_selection());
                assert_eq!(b.config.servers[0].trade.as_ref(), Some(&selected));
                b.set_own_button_slots(group, slots.into_iter());
                b.config.groups[0].trade = selected.clone();
                assert!(!b.bound_lite_selection());
                assert_eq!(b.config.groups[0].trade, selected);
                b.set_own_button_slots(group, std::iter::empty());
                assert!(b.bound_lite_selection());
                clamped(&b.config.groups[0].trade);
                for config in [&b.config, b.preview.as_ref().unwrap()] {
                    clamped(config.servers[0].trade.as_ref().unwrap());
                }
            })
        },
    );
}
