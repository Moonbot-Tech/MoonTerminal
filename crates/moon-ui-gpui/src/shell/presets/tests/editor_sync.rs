//! Journal authority, parked identities and cross-window edits in marked layouts.

use super::super::{bridge, topology};
use super::{panel, terminal::Terminal};
use crate::test_support::fixtures;
use moon_core::config::{
    WorkspaceMode,
    presets::{
        Axis, DockEngine, Preset, PresetId, PresetMode, PresetNode as Node, PresetTopology,
        Sections,
    },
};
use moon_ui::DockTopologyNode as Live;

const GROUP: &str = "UNIT_01";
const PEER: &str = "UNIT_02";
const COPY: &str = "ChartTabs~copy";

/// A tab strip, another one and a chart block outside the Classic layout.
fn layout() -> PresetTopology {
    PresetTopology {
        engine: Some(DockEngine::Editor),
        center: Node::Split {
            axis: Axis::Horizontal,
            fixed_px: None,
            children: vec![
                (
                    Node::Tabs {
                        panels: vec!["Report".into(), "Log".into(), "News".into()],
                        active: Some("Report".into()),
                    },
                    None,
                ),
                (
                    Node::Tabs {
                        panels: vec!["Assets".into(), "Orders".into()],
                        active: Some("Assets".into()),
                    },
                    Some(0.27),
                ),
                (panel(COPY), Some(0.32)),
            ],
        },
        ..Default::default()
    }
}

/// A real picker selection so that capture and cache reads see the same journal.
fn choose(t: &mut Terminal, mode: PresetMode, tree: &PresetTopology) {
    let id = PresetId::user("00000000-0000-4000-8000-000000000033");
    let key = if mode == PresetMode::Manual {
        "manual_dock"
    } else {
        "auto_dock"
    };
    t.backend.update(&mut t.cx, |b, _| {
        b.presets.users.push(Preset {
            id: id.clone(),
            name: Default::default(),
            description: Default::default(),
            mode,
            sections: Sections::from([(key.into(), serde_json::json!(tree))]),
        })
    });
    t.choose(&id);
}

/// Create independent group hosts on a single isolated backend.
fn open(width: f32) -> Terminal {
    let mut cx = Terminal::app();
    let backend = cx.update(|app| fixtures::backend_with_cores(2, app));
    backend.update(&mut cx, |b, _| {
        b.layout
            .workspace_mode_by_group
            .insert(GROUP.into(), WorkspaceMode::Classic);
        b.presets.group_mut(GROUP);
        b.presets_writable = true;
        b.auto_dock_automatic_persistence_allowed = true;
    });
    Terminal::open(cx, backend, GROUP, [width, 900.], None)
}

/// Change mode through the same revision channel as the toolbar.
fn flip(t: &mut Terminal, mode: WorkspaceMode) {
    t.backend.update(&mut t.cx, |b, app| {
        assert!(b.set_workspace_mode(GROUP, mode, app))
    });
    t.settle();
}

/// Select a shared layout from a smaller window while its peer is already open.
fn pair(tree: &PresetTopology, width: f32) -> Terminal {
    let mut t = open(width);
    flip(&mut t, WorkspaceMode::AutoTrading);
    t.backend.update(&mut t.cx, |b, _| {
        b.presets.group_mut(PEER);
        b.layout
            .workspace_mode_by_group
            .insert(PEER.into(), WorkspaceMode::AutoTrading);
    });
    t.open_peer(PEER, [2560., 1440.]);
    choose(&mut t, PresetMode::Auto, tree);
    t
}

/// A missing or older docks file must not discard a journal copy or adopt a stranger.
#[test]
fn recover_missing_and_stale_manual_panels() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::recover_missing_and_stale_manual_panels"),
        || {
            fixtures::on_visual_stack(|| {
                let mut first = open(1600.);
                first.act(|shell, _, cx| {
                    let dump = shell.dock.read(cx).dump(cx);
                    shell
                        .backend
                        .update(cx, |b, _| b.store_manual_edit(GROUP.into(), dump));
                });
                let stale = first.backend.read_with(&first.cx, |b, _| {
                    serde_json::to_vec(&b.dock_states).expect("old dock")
                });
                let tree = layout();
                choose(&mut first, PresetMode::Manual, &tree);
                let (journal, users) = first.backend.read_with(&first.cx, |b, _| {
                    (
                        serde_json::to_vec(&b.presets).expect("journal"),
                        b.presets.users.clone(),
                    )
                });
                drop(first);
                for missing in [false, true] {
                    let mut cx = Terminal::app();
                    let backend = cx.update(|app| fixtures::backend_with_cores(2, app));
                    backend.update(&mut cx, |b, _| {
                        b.layout
                            .workspace_mode_by_group
                            .insert(GROUP.into(), WorkspaceMode::Classic);
                        b.presets = serde_json::from_slice(&journal).expect("journal");
                        b.presets.users = users.clone();
                        b.presets_writable = true;
                        if !missing {
                            b.dock_states = serde_json::from_slice(&stale).expect("docks");
                            assert!(b.dock_states.contains_key(GROUP));
                        }
                    });
                    let mut t = Terminal::open(cx, backend, GROUP, [1600., 900.], None);
                    t.with_shell(|s, _, cx| {
                        assert_eq!(
                            s.dock.read(cx).topology_by_name(cx).panel_names(),
                            tree.panel_names()
                        );
                        assert!(
                            s.preset_hidden
                                .iter()
                                .any(|p| p.panel_name(cx).as_ref() == "ChartTabs")
                        );
                    });
                }
            })
        },
    );
}

/// Read the installed tab from the dock itself, independently of the journal.
fn first_tab(shell: &crate::shell::Shell, app: &gpui::App) -> String {
    let Node::Split { children, .. } = topology::raw_pixels(&shell.dock.read(app).dump(app)).center
    else {
        panic!("split");
    };
    let Node::Tabs { active, .. } = &children[0].0 else {
        panic!("tabs")
    };
    active.clone().expect("active")
}

/// A manual tab click survives a switch, a new copy and a journal-only restart without an edit.
#[test]
fn manual_navigation_survives_switch_copy_and_restart() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::manual_navigation_survives_switch_copy_and_restart"
        ),
        || {
            fixtures::on_visual_stack(|| {
                use moon_core::config::{paths, presets::user};
                let mut t = open(1600.);
                let mode = PresetMode::Manual;
                choose(&mut t, mode, &layout());
                t.act(|s, window, cx| {
                    s.dock.update(cx, |dock, app| {
                        assert!(dock.activate_panel_by_name("Log", window, app));
                    })
                });
                let id = t
                    .backend
                    .read_with(&t.cx, |b, _| b.presets.active(GROUP, mode));
                let other = PresetId::builtin("scalping");
                t.choose(&other);
                t.backend.read_with(&t.cx, |b, _| {
                    assert!(!b.presets.is_edited(GROUP, &id, |_| Sections::new()));
                });
                t.choose(&id);
                let copy = t.act(|s, window, cx| {
                    assert_eq!(first_tab(s, cx), "Log");
                    let sections = s.preset_snapshot(window, cx).expect("snapshot");
                    let copy = user::snapshot("Copy", mode, sections).expect("copy");
                    let id = s.backend.update(cx, |b, _| {
                        b.presets
                            .add_user(&paths::user_presets_dir(), copy, &[], false)
                            .expect("saved")
                    });
                    s.adopt_copy(mode, &id, window, cx).expect("adopt");
                    id
                });
                t.choose(&other);
                t.choose(&copy);
                t.with_shell(|s, _, cx| assert_eq!(first_tab(s, cx), "Log"));
                let (journal, users) = t.backend.read_with(&t.cx, |b, _| {
                    (
                        serde_json::to_vec(&b.presets).expect("journal"),
                        b.presets.users.clone(),
                    )
                });
                drop(t);
                let mut cx = Terminal::app();
                let backend = cx.update(|app| fixtures::backend_with_cores(2, app));
                backend.update(&mut cx, |b, _| {
                    b.layout
                        .workspace_mode_by_group
                        .insert(GROUP.into(), WorkspaceMode::Classic);
                    b.presets = serde_json::from_slice(&journal).expect("restore");
                    b.presets.users = users;
                    b.presets_writable = true;
                });
                let mut t = Terminal::open(cx, backend, GROUP, [1600., 900.], None);
                t.with_shell(|s, _, cx| assert_eq!(first_tab(s, cx), "Log"));
            })
        },
    );
}

/// Redocking one panel must not replay the preset selection over a different strip.
#[test]
fn redock_keeps_manual_navigation() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::redock_keeps_manual_navigation"),
        || {
            fixtures::on_visual_stack(|| {
                let mut t = open(1600.);
                choose(&mut t, PresetMode::Manual, &layout());
                t.act(|s, _, cx| s.defer_detach_panel("Orders".into(), false, cx));
                t.act(|s, window, cx| {
                    s.dock.update(cx, |dock, app| {
                        assert!(dock.activate_panel_by_name("Log", window, app))
                    })
                });
                assert_eq!(t.shell.read_with(&t.cx, first_tab), "Log");
                let handle = t.backend.read_with(&t.cx, |b, _| {
                    b.detached_panel_windows[&(GROUP.into(), "Orders".into())]
                });
                assert!(
                    gpui::VisualTestContext::from_window(handle.into(), &t.cx).simulate_close()
                );
                handle
                    .update(&mut t.cx, |_, window, _| window.remove_window())
                    .expect("orders");
                t.settle();
                assert_eq!(t.shell.read_with(&t.cx, first_tab), "Log");
                assert!(t.shell.read_with(&t.cx, |s, cx| {
                    s.dock
                        .read(cx)
                        .topology_by_name(cx)
                        .panel_names()
                        .contains(&"Orders".into())
                }));
            })
        },
    );
}

/// Force an underfilled row with clamped wishes so a fresh allocation differs from its release.
fn held_row() -> Terminal {
    let mut tree = layout();
    let Node::Split { children, .. } = &mut tree.center else {
        panic!("split")
    };
    children[0].1 = Some(0.12);
    children[1].1 = Some(0.18);
    children[2].1 = Some(0.25);
    let mut t = pair(&tree, 1600.);
    t.act(|s, window, cx| {
        s.dock.update(cx, |dock, app| {
            let mut live = dock.topology_by_name(app);
            let Live::Split { sizes, .. } = &mut live.center else {
                panic!("split")
            };
            sizes[0] = Some(405.);
            assert!(dock.apply_topology_by_name(&live, Vec::new(), window, app));
        })
    });
    let Live::Split { sizes, .. } = installed(&t) else {
        panic!("split")
    };
    assert!((sizes[0].expect("released") - 405.).abs() < 0.5);
    t
}

/// Read the installed bases from the native dock, independently of the projection cache.
fn installed(t: &Terminal) -> Live {
    t.shell
        .read_with(&t.cx, |s, cx| s.dock.read(cx).topology_by_name(cx).center)
}

/// Save from either Auto window and make a second edit in the one with a squeezed row.
#[test]
fn saved_copy_inherits_each_windows_release() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::saved_copy_inherits_each_windows_release"),
        || {
            fixtures::on_visual_stack(|| {
                use moon_core::config::{paths, presets::user};
                let mode = PresetMode::Auto;
                for from_peer in [false, true] {
                    let mut tree = layout();
                    let Node::Split { children, .. } = &mut tree.center else {
                        panic!("split")
                    };
                    for ((_, f), share) in children.iter_mut().zip([0.1, 0.5, 0.4]) {
                        *f = Some(share);
                    }
                    let mut t = pair(&tree, 1600.);
                    t.act(|s, window, cx| {
                        s.dock.update(cx, |dock, app| {
                            let mut live = dock.topology_by_name(app);
                            let Live::Split { sizes, .. } = &mut live.center else {
                                panic!("split")
                            };
                            sizes[0] = Some(405.);
                            assert!(dock.apply_topology_by_name(&live, Vec::new(), window, app));
                        });
                    });
                    let released = installed(&t);
                    let wish = t.backend.read_with(&t.cx, |b, _| {
                        bridge::wish(&b.presets, GROUP, mode).expect("wish")
                    });
                    let (owner, handle) = if from_peer {
                        t.peer.clone().expect("peer")
                    } else {
                        (t.shell.clone(), t.window)
                    };
                    let id = handle
                        .update(&mut t.cx, |_, window, app| {
                            owner.update(app, |s, cx| {
                                let sections = s.preset_snapshot(window, cx).expect("snapshot");
                                let copy = user::snapshot("Release", mode, sections).expect("copy");
                                let id = s.backend.update(cx, |b, _| {
                                    b.presets
                                        .add_user(&paths::user_presets_dir(), copy, &[], false)
                                        .expect("save")
                                });
                                s.adopt_copy(mode, &id, window, cx).expect("adopt");
                                id
                            })
                        })
                        .expect("owner");
                    t.settle();
                    assert_eq!(installed(&t), released);
                    // The picker compares all live sections of the saving group.
                    // Another Auto group can have its own non-dock preferences.
                    handle
                        .update(&mut t.cx, |_, window, app| {
                            owner.update(app, |s, cx| {
                                let snapshot = s.preset_snapshot(window, cx).expect("picker");
                                let mut state = s.backend.read(cx).presets.clone();
                                state.remember(&s.group, &id, snapshot);
                                assert!(!state.is_edited(&s.group, &id, |_| Sections::new()));
                            });
                        })
                        .expect("owner");
                    t.with_shell(|s, window, cx| {
                        let sections = s.preset_snapshot(window, cx).expect("copy");
                        assert_eq!(
                            sections["auto_dock"],
                            serde_json::json!(wish),
                            "peer: {from_peer}"
                        );
                    });
                    t.act(|s, window, cx| {
                        s.dock.update(cx, |dock, app| {
                            let mut live = dock.topology_by_name(app);
                            let Live::Split { sizes, .. } = &mut live.center else {
                                panic!("split")
                            };
                            sizes[2] = Some(sizes[2].expect("chart") + 30.);
                            assert!(dock.apply_topology_by_name(&live, Vec::new(), window, app));
                        });
                    });
                    let next = t.backend.read_with(&t.cx, |b, _| {
                        bridge::wish(&b.presets, GROUP, mode).expect("next")
                    });
                    let Node::Split { children: old, .. } = wish.center else {
                        panic!("split")
                    };
                    let Node::Split { children, .. } = next.center else {
                        panic!("split")
                    };
                    assert_eq!(children[0].1, old[0].1);
                    assert!(children[2].1 > old[2].1);
                }
            })
        },
    );
}

/// A solitary bottom strip has no inner split to save its released pixel height.
#[test]
fn bottom_strip_saves_and_resets_its_height() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::bottom_strip_saves_and_resets_its_height"),
        || {
            fixtures::on_visual_stack(|| {
                let mode = PresetMode::Manual;
                let mut t = open(1600.);
                let mut tree = layout();
                tree.bottom = Some((panel("DetectsStrip"), 0.2));
                choose(&mut t, mode, &tree);
                let height = |t: &Terminal| {
                    t.shell.read_with(&t.cx, |s, cx| {
                        s.dock
                            .read(cx)
                            .topology_by_name(cx)
                            .bottom
                            .expect("bottom")
                            .size
                    })
                };
                let before = height(&t);
                t.act(|s, window, cx| {
                    s.dock.update(cx, |dock, app| {
                        let mut live = dock.topology_by_name(app);
                        live.bottom.as_mut().expect("bottom").size = 246.;
                        assert!(dock.apply_topology_by_name(&live, Vec::new(), window, app));
                    });
                });
                let id = t.backend.read_with(&t.cx, |b, _| {
                    let saved = bridge::wish(&b.presets, GROUP, mode).expect("saved");
                    let mut visible = saved.clone();
                    visible.retain_panels(|n| n != "Orders");
                    let kept = super::super::slots::keep(
                        visible,
                        tree.clone(),
                        &["Orders".into()],
                        [1600., 900.],
                    );
                    assert_eq!(kept.bottom, saved.bottom);
                    for h in [900., 1260., 1800.] {
                        let restored = bridge::project(&saved, [1600., h]);
                        assert!((restored.bottom.expect("bottom").size - 246.).abs() < 0.01);
                    }
                    b.presets.active(GROUP, mode)
                });
                assert!((height(&t) - 246.).abs() < 0.01);
                assert!(t.act(|s, window, cx| s.reset_preset(mode, &id, window, cx)));
                assert!((height(&t) - before).abs() < 0.01);
            })
        },
    );
}

/// A temporary switch must not discard this window's release or spread it to the peer.
#[test]
fn held_lengths_follow_mode_and_preset() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::held_lengths_follow_mode_and_preset"),
        || {
            fixtures::on_visual_stack(|| {
                let mut t = held_row();
                let before = installed(&t);
                let id = t
                    .backend
                    .read_with(&t.cx, |b, _| b.presets.active_auto.clone());
                flip(&mut t, WorkspaceMode::Classic);
                flip(&mut t, WorkspaceMode::AutoTrading);
                assert_eq!(installed(&t), before);
                t.choose(&PresetId::builtin("full_auto"));
                t.choose(&id);
                assert_eq!(installed(&t), before);
            })
        },
    );
}

/// Revealing a tab in a squeezed dock must publish only the insertion.
#[test]
fn reveal_leaves_shared_wishes_alone() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::reveal_leaves_shared_wishes_alone"),
        || {
            fixtures::on_visual_stack(|| {
                let mut t = held_row();
                let shared = |t: &Terminal| {
                    t.backend.read_with(&t.cx, |b, _| {
                        bridge::wish(&b.presets, GROUP, PresetMode::Auto).expect("wish")
                    })
                };
                let before = shared(&t);
                t.act(|s, window, cx| s.sync_auto_dock_topology(Some("CoreStatus"), window, cx));
                let mut after = shared(&t);
                assert!(after.panel_names().contains(&"CoreStatus".into()));
                after.retain_panels(|n| n != "CoreStatus");
                assert_eq!(after, before);
            })
        },
    );
}

/// Reading the revision at the first deferred sync is too late when a peer writes first.
#[test]
fn peer_update_between_press_and_defer_wins() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::peer_update_between_press_and_defer_wins"),
        || {
            fixtures::on_visual_stack(|| {
                let mut t = pair(&layout(), 1600.);
                let mut visual = gpui::VisualTestContext::from_window(t.window.into(), &t.cx);
                visual.simulate_mouse_down(
                    gpui::point(gpui::px(5.), gpui::px(5.)),
                    gpui::MouseButton::Left,
                    gpui::Modifiers::none(),
                );
                t.with_shell(|s, window, cx| {
                    s.dock_dragging.set(true);
                    let mut changed = layout();
                    changed.retain_panels(|n| n != "News");
                    s.publish_editor_auto(changed.clone(), cx);
                    s.refit_dock(window, cx);
                    s.dock_dragging.set(false);
                    assert!(s.remember_editor_change(window, cx));
                    assert_eq!(
                        bridge::wish(&s.backend.read(cx).presets, GROUP, PresetMode::Auto),
                        Some(changed)
                    );
                });
            })
        },
    );
}

/// Shared Auto application must overlay each receiving group's local navigation.
#[test]
fn auto_switch_restores_each_window() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::auto_switch_restores_each_window"),
        || {
            fixtures::on_visual_stack(|| {
                let mut t = pair(&layout(), 1600.);
                let (peer, handle) = t.peer.clone().expect("peer");
                t.act(|s, window, cx| {
                    s.dock.update(cx, |d, app| {
                        assert!(d.activate_panel_by_name("Log", window, app))
                    });
                });
                handle
                    .update(&mut t.cx, |_, window, app| {
                        peer.update(app, |s, cx| {
                            s.dock.update(cx, |d, app| {
                                assert!(d.activate_panel_by_name("News", window, app))
                            })
                        });
                    })
                    .expect("peer");
                t.settle();
                let id = t
                    .backend
                    .read_with(&t.cx, |b, _| b.presets.active_auto.clone());
                t.choose(&PresetId::builtin("full_auto"));
                t.choose(&id);
                assert_eq!(t.shell.read_with(&t.cx, first_tab), "Log");
                assert_eq!(peer.read_with(&t.cx, first_tab), "News");
            })
        },
    );
}

/// Refitting a new host before reading the native basis loses the whole gesture.
#[test]
fn resize_while_held_keeps_drag() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::resize_while_held_keeps_drag"),
        || {
            fixtures::on_visual_stack(|| {
                let mut t = open(1600.);
                let mode = PresetMode::Manual;
                choose(&mut t, mode, &layout());
                t.with_shell(|s, window, cx| {
                    let original = s.dock_extent.get();
                    s.refit_dock(window, cx);
                    s.dock_dragging.set(true);
                    s.dock.update(cx, |d, app| {
                        let mut live = d.topology_by_name(app);
                        let Live::Split { sizes, .. } = &mut live.center else {
                            panic!("split")
                        };
                        sizes[2] = Some(600.);
                        assert!(d.apply_topology_by_name(&live, Vec::new(), window, app));
                    });
                    s.dock_extent
                        .set(gpui::size(original.width + gpui::px(320.), original.height));
                    s.refit_dock(window, cx);
                    s.dock_dragging.set(false);
                    assert!(s.remember_editor_change(window, cx));
                    let tree =
                        bridge::wish(&s.backend.read(cx).presets, GROUP, mode).expect("journal");
                    let Node::Split { children, .. } = tree.center else {
                        panic!("split")
                    };
                    assert!(
                        (children[2].1.expect("dragged") * f32::from(original.width) - 600.).abs()
                            < 1.
                    );
                });
            })
        },
    );
}

/// Book edits and pre-detach capture use the same writer as divider edits.
#[test]
fn manual_writers_invalidate_projection() {
    use super::super::slots;
    use moon_core::config::{BookKind, presets::PresetState};
    let mut state = PresetState::default();
    let mut tree = layout();
    tree.right = Some((panel("ExchangeBooks"), 0.2));
    let before = state.revision;
    slots::remember_dock(&mut state, GROUP, serde_json::json!(tree));
    assert_ne!(before, state.revision);
    let revision = state.revision;
    assert!(slots::remember_book(
        &mut state,
        GROUP,
        Some(BookKind::Ladder)
    ));
    assert_ne!(revision, state.revision);
}

/// A resize changes the host on every frame, but decodes the journal once per revision.
#[test]
fn resize_decodes_once() {
    fixtures::in_own_data_dir(concat!(module_path!(), "::resize_decodes_once"), || {
        fixtures::on_visual_stack(|| {
            let mut t = open(1600.);
            choose(&mut t, PresetMode::Manual, &layout());
            t.with_shell(|shell, window, cx| {
                bridge::DECODES.with(|n| n.set(0));
                for revision in 1..=2 {
                    shell.backend.update(cx, |b, _| b.presets.invalidate_rows());
                    for i in 0..50 {
                        shell
                            .dock_extent
                            .set(gpui::size(gpui::px(1600. + i as f32), gpui::px(900.)));
                        shell.refit_dock(window, cx);
                    }
                    bridge::DECODES.with(|n| assert_eq!(n.get(), revision));
                }
            });
        })
    });
}

/// Changing a clamped wish can leave the source pixels identical but move a wider peer.
#[test]
fn same_pixels_still_wake_peer() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::same_pixels_still_wake_peer"),
        || {
            fixtures::on_visual_stack(|| {
                let mut tree = layout();
                let Node::Split { children, .. } = &mut tree.center else {
                    panic!("split")
                };
                children[1].1 = Some(0.12);
                let mut t = pair(&tree, 1094.);
                let peer = t.peer.as_ref().expect("peer").0.clone();
                let before = peer.read_with(&t.cx, |s, cx| s.dock.read(cx).topology_by_name(cx));
                let Node::Split { children, .. } = &mut tree.center else {
                    panic!("split")
                };
                children[1].1 = Some(0.18);
                t.act(|s, _, cx| {
                    let size = s.dock_extent.get();
                    let layout = bridge::project(&tree, [size.width.into(), size.height.into()]);
                    assert_eq!(layout, s.dock.read(cx).topology_by_name(cx));
                    s.backend
                        .update(cx, |b, app| b.set_auto_dock_topology(layout, app));
                });
                t.act(|s, _, cx| {
                    s.publish_editor_auto(tree.clone(), cx);
                });
                peer.read_with(&t.cx, |s, cx| {
                    let size = s.dock_extent.get();
                    let after = s.dock.read(cx).topology_by_name(cx);
                    assert_ne!(before, after);
                    assert_eq!(
                        after,
                        bridge::project(&tree, [size.width.into(), size.height.into()])
                    );
                });
            })
        },
    );
}

/// Shared edits must transport fractions and names, never the source window's pixel bases.
#[test]
fn drag_move_and_close_reach_peer() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::drag_move_and_close_reach_peer"),
        || {
            fixtures::on_visual_stack(|| {
                let mut t = pair(&layout(), 1600.);
                let peer = t.peer.as_ref().expect("peer").0.clone();
                for step in 0..3 {
                    t.act(|s, window, cx| {
                        if step == 2 {
                            s.rehome_auto_panel_from_user("News", cx);
                            return;
                        }
                        s.dock.update(cx, |dock, app| {
                            let mut live = dock.topology_by_name(app);
                            let Live::Split { items, sizes, .. } = &mut live.center else {
                                panic!("split")
                            };
                            if step == 0 {
                                sizes[0] = Some(260.);
                            } else {
                                let Live::Tabs { names } = &mut items[0] else {
                                    panic!("tabs")
                                };
                                let moved = names.remove(2);
                                let Live::Tabs { names } = &mut items[1] else {
                                    panic!("tabs")
                                };
                                names.push(moved);
                            }
                            assert!(dock.apply_topology_by_name(&live, Vec::new(), window, app));
                        });
                    });
                    peer.read_with(&t.cx, |s, cx| {
                        let shared =
                            bridge::wish(&s.backend.read(cx).presets, PEER, PresetMode::Auto)
                                .expect("shared");
                        let Node::Split { children, .. } = &shared.center else {
                            panic!("split")
                        };
                        assert_eq!(children[2].1, Some(0.32));
                        assert_ne!(children[1].1, Some(0.27));
                        let Node::Tabs { panels, .. } = &children[1].0 else {
                            panic!("tabs")
                        };
                        assert_eq!(panels.iter().any(|n| n == "News"), step == 1);
                        assert_eq!(shared.panel_names().contains(&"News".into()), step != 2);
                        let size = s.dock_extent.get();
                        assert_eq!(
                            s.dock.read(cx).topology_by_name(cx),
                            bridge::project(&shared, [size.width.into(), size.height.into()])
                        );
                    });
                }
            })
        },
    );
}

/// A deferred reveal and a newer shared edit must win over the stale local release.
#[test]
fn replay_before_capture() {
    fixtures::in_own_data_dir(concat!(module_path!(), "::replay_before_capture"), || {
        fixtures::on_visual_stack(|| {
            let mut t = pair(&layout(), 1600.);
            t.with_shell(|s, window, cx| {
                s.dock_dragging.set(true);
                s.sync_auto_dock_topology(Some("CoreStatus"), window, cx);
                let mut changed = layout();
                changed.retain_panels(|n| n != "News");
                s.publish_editor_auto(changed, cx);
                s.refit_dock(window, cx);
                assert!(
                    s.dock
                        .read(cx)
                        .topology_by_name(cx)
                        .panel_names()
                        .contains(&"News".into())
                );
                s.dock_dragging.set(false);
                assert!(s.remember_editor_change(window, cx));
            });
            t.settle();
            t.with_shell(|s, _, cx| {
                let shared = bridge::wish(&s.backend.read(cx).presets, GROUP, PresetMode::Auto)
                    .expect("wish");
                assert!(!shared.panel_names().contains(&"News".into()));
                assert!(shared.panel_names().contains(&"CoreStatus".into()));
                assert_eq!(
                    s.dock.read(cx).topology_by_name(cx).panel_names(),
                    shared.panel_names()
                );
            });
        })
    });
}

/// The exact chart host owns its open tabs and runtime markets. A recreated host loses them.
#[test]
fn auto_copy_survives_manual() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::auto_copy_survives_manual"),
        || {
            fixtures::on_visual_stack(|| {
                use crate::persistence::chart_persist::ChartTabSpec;
                use moon_core::config::{ChartBucket, presets::sections::chart_tabs::TabKind};
                let mut t = open(1600.);
                t.backend.update(&mut t.cx, |b, _| {
                    *b.session.store_mut() = fixtures::core_store(2, 1, 0, 0, 0);
                    b.config.charts_split_by_core = false;
                    let mut custom = ChartTabSpec::new(GROUP.into(), 9, ChartBucket::Shared);
                    custom.host = COPY.into();
                    custom.custom_coins = Some(vec![(1, "XALPHAUSDT".into())]);
                    b.chart_specs.push(custom);
                });
                flip(&mut t, WorkspaceMode::AutoTrading);
                choose(&mut t, PresetMode::Auto, &layout());
                t.backend.update(&mut t.cx, |_, app| {
                    app.emit(crate::chart_tabs::TabStep {
                        host: COPY.into(),
                        window: t.window.into(),
                        forward: true,
                    });
                });
                t.settle();
                let content = |t: &Terminal| {
                    t.backend.read_with(&t.cx, |b, cx| {
                        let hosts = &b.preset_charts[GROUP];
                        let tabs = hosts.named(COPY).expect("chart block");
                        assert_eq!(
                            tabs.read(cx).preset_kinds(cx),
                            [TabKind::Main, TabKind::Custom]
                        );
                        let panes = &hosts.by_name[COPY].panes;
                        assert_eq!(panes.len(), 1);
                        assert_eq!(panes[0].market, (1, "XALPHAUSDT".into()));
                    });
                };
                content(&t);
                let identity = |t: &mut Terminal| {
                    t.act(|s, window, cx| {
                        let guard = s.begin_auto_topology_application();
                        let view = s.dock.update(cx, |dock, app| {
                            let layout = dock.topology_by_name(app);
                            let panel = dock.take_panel_by_name(COPY, window, app).expect("copy");
                            dock.apply_topology_by_name(&layout, vec![panel.clone()], window, app);
                            panel
                        });
                        s.finish_auto_topology_application(guard, cx);
                        view
                    })
                };
                let initial = identity(&mut t);
                flip(&mut t, WorkspaceMode::Classic);
                flip(&mut t, WorkspaceMode::AutoTrading);
                assert!(std::rc::Rc::ptr_eq(&initial, &identity(&mut t)));
                content(&t);
                // Custom's delayed order-book gate owns the stack until its timer fires.
                t.cx.executor()
                    .advance_clock(std::time::Duration::from_secs(5));
                t.cx.run_until_parked();
            })
        },
    );
}

/// One group's activation cannot replace the preset choice or another group's selection.
#[test]
fn auto_tab_is_local_on_reentry() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::auto_tab_is_local_on_reentry"),
        || {
            fixtures::on_visual_stack(|| {
                let mut t = pair(&layout(), 1600.);
                t.act(|s, window, cx| {
                    s.dock.update(cx, |dock, app| {
                        assert!(dock.activate_panel_by_name("Log", window, app))
                    })
                });
                let (peer, handle) = t.peer.as_ref().expect("peer");
                handle
                    .update(&mut t.cx, |_, window, app| {
                        peer.update(app, |s, cx| {
                            s.dock.update(cx, |dock, app| {
                                assert!(dock.activate_panel_by_name("News", window, app))
                            });
                        })
                    })
                    .expect("peer");
                t.settle();
                flip(&mut t, WorkspaceMode::Classic);
                flip(&mut t, WorkspaceMode::AutoTrading);
                t.with_shell(|s, _, cx| {
                    let live = topology::raw_pixels(&s.dock.read(cx).dump(cx));
                    let Node::Split { children, .. } = live.center else {
                        panic!("split")
                    };
                    let Node::Tabs { active, .. } = &children[0].0 else {
                        panic!("tabs")
                    };
                    assert_eq!(active.as_deref(), Some("Log"));
                    let wish = bridge::wish(&s.backend.read(cx).presets, GROUP, PresetMode::Auto)
                        .expect("wish");
                    let Node::Split { children, .. } = wish.center else {
                        panic!("split")
                    };
                    let Node::Tabs { active, .. } = &children[0].0 else {
                        panic!("tabs")
                    };
                    assert_eq!(active.as_deref(), Some("Report"));
                });
            })
        },
    );
}
