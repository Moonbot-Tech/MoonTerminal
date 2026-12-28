//! Restore through the application's panel registry and move real Orders entities.

use gpui::{AppContext, px, size};
use moon_core::config::presets::ids::BlockKind;
use moon_ui::{DockAreaState, PanelInfo, PanelState};

use super::super::{
    DOCK_VERSION, RegisteredInstances, group_of, panel_state_with_group, register_instances,
    register_panels, registry,
};
use crate::test_support::fixtures;
use moon_ui::{DockArea, DockTopologyByName, DockTopologyNode, Root};

/// Every detachable panel must participate in bare-name registration.
#[test]
fn registered_kinds_cover_the_panel_catalogue() {
    for panel in registry::DOCK_PANELS {
        assert!(
            BlockKind::from_panel_name(panel.name).is_some(),
            "{}",
            panel.name
        );
    }
    for kind in BlockKind::ALL {
        if !matches!(
            kind,
            BlockKind::Chart | BlockKind::Detects | BlockKind::DetectsStrip
        ) {
            assert!(registry::find(kind.panel_name()).is_some());
        }
    }
}

/// A missing factory keeps the name. Registered copies also retain group metadata.
#[test]
fn restore_move_detach_and_close_one_of_two_orders() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::restore_move_detach_and_close_one_of_two_orders"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _locale = crate::test_locale::force("en");
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend(Vec::new(), cx));
                app.update(|cx| {
                    register_panels(cx, backend.clone(), 0.);
                    register_instances(
                        cx,
                        &backend,
                        0.,
                        ["Orders~copy".into(), "Orders~copy".into()],
                    );
                    assert_eq!(cx.default_global::<RegisteredInstances>().0.len(), 1);
                });
                app.open_window(size(px(1200.), px(800.)), |window, cx| {
                    let area = cx.new(|cx| DockArea::new("orders", Some(DOCK_VERSION), window, cx));
                    area.update(cx, |dock, cx| {
                        let one = |name| DockAreaState {
                            version: Some(DOCK_VERSION),
                            center: panel_state_with_group(name, "A"),
                            ..Default::default()
                        };
                        dock.load(one("Orders~lost"), window, cx).expect("fallback");
                        assert_eq!(dock.dump(cx).center.panel_name, "Orders~lost");
                        dock.load(one("Orders"), window, cx).expect("first");
                        let bare = dock.dump(cx);
                        dock.load(bare.clone(), window, cx).expect("reload");
                        assert_eq!(
                            serde_json::to_vec(&dock.dump(cx)).expect("dump"),
                            serde_json::to_vec(&bare).expect("legacy")
                        );
                        let mut state = one("Orders");
                        state.center = PanelState::new("Tabs")
                            .info(PanelInfo::tabs(0))
                            .child(bare.center)
                            .child(panel_state_with_group("Orders~copy", "A"));
                        dock.load(state, window, cx).expect("two orders");
                        let both = dock.dump(cx);
                        assert_eq!(both.center.children.len(), 2);
                        assert_eq!(group_of(&both.center.children[1].info), "A");
                        dock.load(both, window, cx).expect("both restored");
                        let split = DockTopologyByName {
                            center: DockTopologyNode::Split {
                                horizontal: true,
                                items: ["Orders", "Orders~copy"]
                                    .into_iter()
                                    .map(|name| DockTopologyNode::Panel { name: name.into() })
                                    .collect(),
                                sizes: vec![None, None],
                            },
                            ..Default::default()
                        };
                        assert!(dock.apply_topology_by_name(&split, vec![], window, cx));
                        assert_eq!(dock.topology_by_name(cx), split);
                        let copy = dock
                            .take_panel_by_name("Orders~copy", window, cx)
                            .expect("detach copy");
                        assert_eq!(copy.dump(cx).panel_name, "Orders~copy");
                        let tabs = DockTopologyByName::tab_preset(["Orders", "Orders~copy"]);
                        assert!(dock.apply_topology_by_name(&tabs, vec![copy], window, cx));
                        assert!(dock.activate_panel_by_name("Orders~copy", window, cx));
                        assert!(dock.remove_panel_by_name("Orders", window, cx));
                        assert!(dock.activate_panel_by_name("Orders~copy", window, cx));
                        assert_eq!(dock.topology_by_name(cx).panel_names(), ["Orders~copy"]);
                    });
                    Root::new(area, window, cx)
                });
            });
        },
    );
}
