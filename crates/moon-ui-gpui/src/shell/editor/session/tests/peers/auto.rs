//! Exercise the shared AUTO projection, private tabs and settings through the serial writer.

use super::*;
use gpui::{Modifiers, MouseButton, VisualTestContext, point, px};
use moon_core::{
    config::presets::{
        PresetNode, PresetTopology,
        edit::{Source, Target},
        ids::kind_of,
        to_export_json,
    },
    session::take_sent_core_commands,
};

const MANUAL: &str = "UNIT_03";

/// Flip through the same revision that admits or refuses the live mode button.
fn mode(t: &mut Terminal, group: &str, mode: WorkspaceMode) {
    t.backend.update(&mut t.cx, |b, c| {
        assert!(b.set_workspace_mode(group, mode, c));
    });
    t.settle();
}

/// One strip exposes both the native active tab and the order of the movable chart.
fn strip() -> PresetTopology {
    PresetTopology {
        center: PresetNode::Tabs {
            panels: ["ChartTabs", "Report", "Log", "Orders"]
                .map(String::from)
                .into(),
            active: Some("Report".into()),
        },
        ..copies::row(&[])
    }
}

/// Read the installed dock, not the selection requested by the preset.
fn painted(shell: &Shell, cx: &gpui::App) -> (Vec<String>, String) {
    let PresetNode::Tabs { panels, active } = shell.preset_pixels(cx).0.center else {
        panic!("one tab strip expected");
    };
    (panels, active.expect("visible tab"))
}

/// A real activation must be retained even if the opening choice came from a legacy dock.
fn select(shell: &mut Shell, name: &str, w: &mut Window, c: &mut Context<Shell>) {
    shell.dock.update(c, |dock, app| {
        assert!(dock.activate_panel_by_name(name, w, app));
    });
}

/// One release creates one undo step. Only a successful save publishes the new rail to peers.
#[test]
fn rail_release_cancel_and_commit() {
    run(
        concat!(module_path!(), "::rail_release_cancel_and_commit"),
        |t| {
            t.open_peer(PEER, SIZE);
            mode(t, GROUP, WorkspaceMode::AutoTrading);
            mode(t, PEER, WorkspaceMode::AutoTrading);
            let id = copies::choose(t, PresetMode::Auto, &strip(), BlocksSection::default());
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            let rail = |v: &mut VisualTestContext| {
                let slot = v.debug_bounds("editor-rail").unwrap();
                assert_eq!(v.debug_bounds("workspace-rail"), Some(slot));
                slot.size.width
            };
            for done in [false, true] {
                act(t, |s, w, c| open(s, Entry::Current, w, c));
                let ed = t.with_shell(|s, _, _| s.editing.clone().unwrap());
                assert_eq!(rail(&mut v), px(340.));
                let from = v.debug_bounds("editor-rail-grip").unwrap().center();
                let left = MouseButton::Left;
                let none = Modifiers::none();
                v.simulate_mouse_move(from, None, none);
                v.simulate_mouse_down(from, left, none);
                for (x, expected) in [(1., 52.), (144., 140.), (304., 300.), (700., 560.)] {
                    v.simulate_mouse_move(point(px(x), from.y), left, none);
                    v.simulate_frame();
                    assert_eq!(rail(&mut v), px(expected));
                }
                v.simulate_mouse_up(point(px(700.), from.y), left, none);
                t.settle();
                ed.update(&mut t.cx, Editor::undo);
                t.settle();
                assert_eq!(rail(&mut v), px(340.));
                assert!(!ed.read_with(&t.cx, |e, _| e.record.draft.can_undo()));
                ed.update(&mut t.cx, Editor::redo);
                t.settle();
                assert_eq!(rail(&mut v), px(560.));
                let mut other =
                    VisualTestContext::from_window(t.peer.as_ref().unwrap().1.into(), &t.cx);
                let before = other.debug_bounds("workspace-rail").unwrap().size.width;
                assert_eq!(before, px(340.));
                act(t, if done { save } else { cancel });
                let saved = load(t);
                let dock = &saved.users.iter().find(|p| p.id == id).unwrap().sections["auto_dock"];
                if done {
                    assert_eq!(dock["rail_width"], 560.);
                } else {
                    assert!(dock.get("rail_width").is_none());
                }
                let width = if done { px(560.) } else { before };
                for window in [&mut v, &mut other] {
                    assert_eq!(
                        window.debug_bounds("workspace-rail").unwrap().size.width,
                        width
                    );
                }
            }
        },
    );
}

/// A suspended Classic panel keeps both its rectangle and the tab between its neighbours.
#[test]
fn auto_save_preserves_the_detached_slot() {
    run(
        concat!(module_path!(), "::auto_save_preserves_the_detached_slot"),
        |t| {
            copies::choose(t, PresetMode::Manual, &strip(), BlocksSection::default());
            let before = t.with_shell(|s, _, c| painted(s, c).0);
            let key = (GROUP.to_string(), "Log".to_string());
            act(t, |s, _, c| s.defer_detach_panel("Log".into(), false, c));
            let specs = t.backend.read_with(&t.cx, |b, _| {
                assert!(b.detached_panel_windows.contains_key(&key));
                json!(b.detached)
            });
            mode(t, GROUP, WorkspaceMode::AutoTrading);
            copies::choose(t, PresetMode::Auto, &strip(), BlocksSection::default());
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::Remove("Log".into()));
            act(t, save);
            drain(t);
            t.with_shell(|s, _, c| {
                assert!(s.editing.is_none());
                assert!(!painted(s, c).0.contains(&key.1));
                let b = s.backend.read(c);
                assert_eq!(json!(b.detached), specs);
                assert!(!b.detached_panel_windows.contains_key(&key));
            });
            mode(t, GROUP, WorkspaceMode::Classic);
            let handle = t.backend.read_with(&t.cx, |b, _| {
                assert_eq!(json!(b.detached), specs);
                b.detached_panel_windows[&key]
            });
            assert!(!t.with_shell(|s, _, c| painted(s, c).0).contains(&key.1));
            assert!(VisualTestContext::from_window(handle.into(), &t.cx).simulate_close());
            handle
                .update(&mut t.cx, |_, w, _| w.remove_window())
                .unwrap();
            t.settle();
            assert_eq!(t.with_shell(|s, _, c| painted(s, c).0), before);
        },
    );
}

/// Check the editor separately from starting another window or changing its live mode.
fn assert_quiet(stage: &str) {
    let sent = take_sent_core_commands();
    assert!(sent.is_empty(), "{stage}: {sent:?}");
}

/// Wait to pump the UI until the writer owns the stage and the editor is still open.
/// After acknowledgement a newly installed live Assets panel requests its wallet snapshot.
fn save_quietly(t: &mut Terminal) {
    t.with_shell(|s, w, c| {
        save(s, w, c);
        assert!(s.editing.as_ref().unwrap().read(c).saving);
        assert_quiet("submit the draft");
    });
    drain(t);
    t.with_shell(|s, _, _| assert!(s.editing.is_none()));
    for request in take_sent_core_commands() {
        assert_eq!(request.command, "RefreshTransferAssets");
        assert!([1, 2, 3, 11].contains(&request.core), "{request:?}");
    }
}

/// An AUTO window joining during an edit sees the old dock until the acknowledgement.
/// A later flip restores the new one without moving the independent MANUAL window.
#[test]
fn all_kinds_and_copies_reach_only_auto_windows() {
    run_with_roster(
        concat!(
            module_path!(),
            "::all_kinds_and_copies_reach_only_auto_windows"
        ),
        21,
        |t| {
            t.backend.update(&mut t.cx, |b, _| {
                b.presets.group_mut(MANUAL);
                b.layout
                    .workspace_mode_by_group
                    .insert(MANUAL.into(), WorkspaceMode::Classic);
            });
            t.open_peer(MANUAL, SIZE);
            let (manual, _handle) = t.peer.take().unwrap();
            let original = manual.read_with(&t.cx, |s, c| s.preset_pixels(c).0);
            mode(t, GROUP, WorkspaceMode::AutoTrading);
            let id = copies::choose(t, PresetMode::Auto, &strip(), BlocksSection::default());
            take_sent_core_commands();
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            let ed = t.with_shell(|s, _, _| s.editing.clone().unwrap());
            let mut names = vec![
                "Report".to_owned(),
                "Log".into(),
                "Orders".into(),
                "ChartTabs".into(),
            ];
            ed.update(&mut t.cx, |e, c| {
                e.apply(
                    EditOp::Place {
                        source: Source::Existing("ChartTabs".into()),
                        target: Target::Tab {
                            strip: "Log".into(),
                            index: 3,
                        },
                    },
                    c,
                )
                .unwrap();
                for &kind in BlockKind::ALL {
                    let first = kind.panel_name();
                    if !names.iter().any(|name| name == first) {
                        let placed = e
                            .apply(
                                EditOp::Place {
                                    source: Source::New(kind),
                                    target: Target::Tab {
                                        strip: "Log".into(),
                                        index: names.len(),
                                    },
                                },
                                c,
                            )
                            .unwrap();
                        assert_eq!(placed.name, first);
                        names.push(placed.name);
                    }
                    let copy = e
                        .apply(
                            EditOp::Place {
                                source: Source::Copy(first.into()),
                                target: Target::Tab {
                                    strip: "Log".into(),
                                    index: names.len(),
                                },
                            },
                            c,
                        )
                        .unwrap();
                    assert_ne!(copy.name, first);
                    assert_eq!(kind_of(&copy.name), Some(kind));
                    names.push(copy.name);
                }
            });
            t.settle();
            assert_quiet("move, tab, add and copy");
            // A covered tab may not even have mounted its preview. Show each in turn.
            for name in names.iter().map(String::as_str).chain(["Orders"]) {
                ed.update(&mut t.cx, |e, c| e.select(Some(name.into()), c));
                t.settle();
                assert_quiet(name);
            }
            t.open_peer(PEER, SIZE);
            mode(t, PEER, WorkspaceMode::AutoTrading);
            peer(t, |s, w, c| {
                assert_eq!(painted(s, c).0, ["ChartTabs", "Report", "Log", "Orders"]);
                select(s, "Log", w, c);
            });
            let (seen, active) = peer(t, |s, _, c| painted(s, c));
            assert_eq!(seen.len(), 4);
            assert_eq!(active, "Log");
            take_sent_core_commands();
            save_quietly(t);
            let saved = load(t);
            assert!(saved.drafts.is_empty());
            assert_eq!(saved.active_auto, id);
            assert_eq!(
                t.with_shell(|s, _, c| painted(s, c)),
                (names.clone(), "Orders".into())
            );
            assert_eq!(
                peer(t, |s, _, c| painted(s, c)),
                (names.clone(), "Log".into())
            );
            assert_eq!(
                saved.resolved(PEER, &id, |_| Default::default())["blocks"]["shown"],
                json!(["Log"])
            );
            mode(t, PEER, WorkspaceMode::Classic);
            mode(t, PEER, WorkspaceMode::AutoTrading);
            assert_eq!(
                peer(t, |s, _, c| painted(s, c)),
                (names.clone(), "Log".into())
            );
            take_sent_core_commands();
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::Remove("ChartTabs".into()));
            assert_quiet("remove main chart");
            save_quietly(t);
            names.retain(|name| name != "ChartTabs");
            assert_eq!(peer(t, |s, _, c| painted(s, c)).0, names);
            assert_eq!(
                manual.read_with(&t.cx, |s, c| s.preset_pixels(c).0),
                original
            );
        },
    );
}

/// Converting a pinned legacy layout must not replace the peer's selected tab with the owner's.
#[test]
fn first_shared_edit_preserves_the_other_legacy_tab() {
    run(
        concat!(
            module_path!(),
            "::first_shared_edit_preserves_the_other_legacy_tab"
        ),
        |t| {
            t.open_peer(PEER, SIZE);
            mode(t, GROUP, WorkspaceMode::AutoTrading);
            mode(t, PEER, WorkspaceMode::AutoTrading);
            let mut old = strip();
            old.engine = None;
            let id = copies::choose(t, PresetMode::Auto, &old, BlocksSection::default());
            peer(t, |s, w, c| select(s, "Log", w, c));
            assert_eq!(peer(t, |s, _, c| painted(s, c)).1, "Log");
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::RailWidth(310.));
            act(t, save);
            let saved = load(t);
            assert_eq!(t.with_shell(|s, _, c| painted(s, c)).1, "Report");
            assert_eq!(peer(t, |s, _, c| painted(s, c)).1, "Log");
            assert_eq!(
                saved.resolved(PEER, &id, |_| Default::default())["blocks"]["shown"],
                json!(["Log"])
            );
        },
    );
}

/// One legacy top-tab preference cannot describe two independently selected strips.
#[test]
fn first_shared_edit_keeps_each_peer_strip() {
    run(
        concat!(module_path!(), "::first_shared_edit_keeps_each_peer_strip"),
        |t| {
            t.open_peer(PEER, SIZE);
            mode(t, GROUP, WorkspaceMode::AutoTrading);
            mode(t, PEER, WorkspaceMode::AutoTrading);
            let old = PresetTopology {
                center: PresetNode::Split {
                    axis: moon_core::config::presets::Axis::Vertical,
                    fixed_px: None,
                    children: vec![
                        (
                            PresetNode::Tabs {
                                panels: ["ChartTabs", "Report", "Log"].map(String::from).into(),
                                active: Some("Report".into()),
                            },
                            None,
                        ),
                        (
                            PresetNode::Tabs {
                                panels: ["Orders", "Assets"].map(String::from).into(),
                                active: Some("Orders".into()),
                            },
                            Some(0.35),
                        ),
                    ],
                },
                ..Default::default()
            };
            let id = copies::choose(t, PresetMode::Auto, &old, BlocksSection::default());
            peer(t, |s, w, c| select(s, "Log", w, c));
            peer(t, |s, w, c| select(s, "Assets", w, c));
            let tabs = |t: &mut Terminal| {
                peer(t, |s, _, c| {
                    let PresetNode::Split { children, .. } = s.preset_pixels(c).0.center else {
                        panic!("expected both strips");
                    };
                    children
                        .into_iter()
                        .map(|(node, _)| match node {
                            PresetNode::Tabs {
                                active: Some(name), ..
                            } => name,
                            _ => panic!("missing active tab"),
                        })
                        .collect::<Vec<_>>()
                })
            };
            assert_eq!(tabs(t), ["Log", "Assets"]);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::RailWidth(310.));
            act(t, save);
            let saved = load(t);
            assert_eq!(tabs(t), ["Log", "Assets"]);
            assert_eq!(
                saved.resolved(PEER, &id, |_| Default::default())["blocks"]["shown"],
                json!(["Log", "Assets"])
            );
        },
    );
}

/// A real tab click and a local table edit between submission and acknowledgment
/// must reach both the installed dock and the journal read at the next launch.
#[test]
fn late_auto_choices_survive_publication() {
    use moon_core::config::presets::sections::blocks::{
        BlockSettings, TableBlock, TableCores, TableKind,
    };

    run(
        concat!(module_path!(), "::late_auto_choices_survive_publication"),
        |t| {
            t.open_peer(PEER, SIZE);
            mode(t, GROUP, WorkspaceMode::AutoTrading);
            mode(t, PEER, WorkspaceMode::AutoTrading);
            let id = copies::choose(t, PresetMode::Auto, &strip(), BlocksSection::default());
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::RailWidth(310.));
            let choice = BlockSettings::Table(TableBlock {
                cores: TableCores::All,
                real: Some(TableKind::Emu),
                filter_row: Some(false),
                columns: None,
            });
            t.with_shell(save);
            peer(t, |s, w, c| {
                assert!(s.backend.read(c).persistence.borrow().committing());
                select(s, "Log", w, c);
                s.backend.update(c, |b, c| {
                    b.edit_block(PEER, "Orders", |e| e.settings = Some(choice.clone()), c);
                });
            });
            let saved = load(t);
            assert_eq!(peer(t, |s, _, c| painted(s, c)).1, "Log");
            let blocks = &saved.resolved(PEER, &id, |_| Default::default())["blocks"];
            assert_eq!(blocks["shown"], json!(["Log"]));
            assert_eq!(blocks["entries"]["Orders"]["settings"], json!(choice));
            t.backend.read_with(&t.cx, |b, _| {
                assert_eq!(
                    b.block(PEER, "Orders").unwrap().settings.as_ref(),
                    Some(&choice)
                );
                assert!(b.block(GROUP, "Orders").is_none());
            });
        },
    );
}

/// A guard installed after submission defers the dock, but cannot undo a later peer click.
#[test]
fn guarded_publication_keeps_late_legacy_tab() {
    run(
        concat!(
            module_path!(),
            "::guarded_publication_keeps_late_legacy_tab"
        ),
        |t| {
            t.open_peer(PEER, SIZE);
            mode(t, GROUP, WorkspaceMode::AutoTrading);
            mode(t, PEER, WorkspaceMode::AutoTrading);
            let mut old = strip();
            old.engine = None;
            let id = copies::choose(t, PresetMode::Auto, &old, BlocksSection::default());
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::RailWidth(310.));
            t.with_shell(save);
            let guard = peer(t, |s, w, c| {
                assert!(s.backend.read(c).persistence.borrow().committing());
                select(s, "Log", w, c);
                s.backend
                    .update(c, |b, _| b.preset_guards.hold(Some(PEER.into())))
            });
            let saved = load(t);
            assert!(saved.pending_auto_apply);
            assert_eq!(
                saved.resolved(PEER, &id, |_| Default::default())["blocks"]["shown"],
                json!(["Log"])
            );
            drop(guard);
            t.backend.update(&mut t.cx, |_, c| c.notify());
            t.settle();
            assert_eq!(peer(t, |s, _, c| painted(s, c)).1, "Log");
            t.backend
                .read_with(&t.cx, |b, _| assert!(!b.presets.pending_auto_apply));
        },
    );
}

/// The legacy owner can select a new tab after the editor closes but before installation.
#[test]
fn postponed_install_keeps_the_owners_late_legacy_tab() {
    run(
        concat!(
            module_path!(),
            "::postponed_install_keeps_the_owners_late_legacy_tab"
        ),
        |t| {
            mode(t, GROUP, WorkspaceMode::AutoTrading);
            let mut old = strip();
            old.engine = None;
            let id = copies::choose(t, PresetMode::Auto, &old, BlocksSection::default());
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::RailWidth(310.));
            let guard = t.with_shell(|s, w, c| {
                save(s, w, c);
                s.backend.update(c, |b, _| {
                    assert!(b.persistence.borrow().committing());
                    b.preset_guards.hold(Some(GROUP.into()))
                })
            });
            assert!(load(t).pending_auto_apply);
            act(t, |s, w, c| select(s, "Log", w, c));
            assert_eq!(t.with_shell(|s, _, c| painted(s, c)).1, "Log");
            drop(guard);
            t.backend.update(&mut t.cx, |_, c| c.notify());
            t.settle();
            assert_eq!(t.with_shell(|s, _, c| painted(s, c)).1, "Log");
            t.backend.read_with(&t.cx, |b, _| {
                assert!(!b.presets.pending_auto_apply);
                let saved = b.presets.resolved(GROUP, &id, |_| Default::default());
                assert_eq!(saved["blocks"]["shown"], json!(["Log"]));
                assert_eq!(saved["auto_dock"]["rail_width"], 310.);
            });
        },
    );
}

/// A pending MANUAL navigation and an upgrade to a marked dock both keep a later click.
fn legacy_manual_click(t: &mut Terminal, navigation: bool) {
    let mut old = strip();
    old.engine = None;
    let id = copies::choose(t, PresetMode::Manual, &old, BlocksSection::default());
    act(t, |s, w, c| open(s, Entry::Current, w, c));
    if navigation {
        act(t, |s, _, c| {
            s.editing.as_ref().unwrap().update(c, |e, c| {
                assert!(e.record.draft.show("Orders"));
                e.changed(c);
            })
        });
    } else {
        edit(
            t,
            EditOp::SetBlock {
                name: "Orders".into(),
                entry: Box::new(BlockEntry {
                    header: Some(false),
                    ..Default::default()
                }),
            },
        );
    }
    let guard = t.with_shell(|s, w, c| {
        save(s, w, c);
        s.backend.update(c, |b, _| {
            assert!(b.persistence.borrow().committing());
            b.preset_guards.hold(Some(GROUP.into()))
        })
    });
    assert!(load(t).groups[GROUP].pending_manual_apply);
    act(t, |s, w, c| select(s, "Log", w, c));
    assert_eq!(t.with_shell(|s, _, c| painted(s, c)).1, "Log");
    drop(guard);
    t.backend.update(&mut t.cx, |_, c| c.notify());
    t.settle();
    assert_eq!(t.with_shell(|s, _, c| painted(s, c)).1, "Log");
    t.backend.read_with(&t.cx, |b, _| {
        assert!(!b.presets.groups[GROUP].pending_manual_apply);
        let saved = b.presets.resolved(GROUP, &id, |_| Default::default());
        if navigation {
            assert_eq!(saved["manual_dock"]["center"]["active"], "Log");
            assert!(saved["manual_dock"].get("engine").is_none());
        } else {
            assert_eq!(saved["blocks"]["entries"]["Orders"]["header"], false);
            assert_eq!(saved["blocks"]["shown"], json!(["Log"]));
        }
    });
}

/// A pure navigation keeps the legacy MANUAL wire shape.
#[test]
fn postponed_manual_navigation_keeps_the_last_live_click() {
    run(
        concat!(
            module_path!(),
            "::postponed_manual_navigation_keeps_the_last_live_click"
        ),
        |t| legacy_manual_click(t, true),
    );
}

/// On the first edit the new engine reads the late tab from the local block layer.
#[test]
fn postponed_first_manual_edit_keeps_the_last_live_click() {
    run(
        concat!(
            module_path!(),
            "::postponed_first_manual_edit_keeps_the_last_live_click"
        ),
        |t| legacy_manual_click(t, false),
    );
}

/// The first owner of a guarded install also keeps controls changed after acknowledgement.
fn postponed_owner(t: &mut Terminal, mode_id: PresetMode) {
    let auto = mode_id == PresetMode::Auto;
    if auto {
        mode(t, GROUP, WorkspaceMode::AutoTrading);
    }
    let id = copies::choose(
        t,
        mode_id,
        &copies::row(&["ChartTabs", "Orders", "Report"]),
        BlocksSection::default(),
    );
    act(t, |s, w, c| open(s, Entry::Current, w, c));
    if !auto {
        edit(
            t,
            EditOp::SetBlock {
                name: "Orders".into(),
                entry: Box::new(BlockEntry {
                    header: Some(false),
                    ..Default::default()
                }),
            },
        );
    }
    edit(
        t,
        if auto {
            EditOp::RailWidth(310.)
        } else {
            EditOp::Add(BlockKind::Log)
        },
    );
    let guard = t.with_shell(|s, w, c| {
        save(s, w, c);
        s.backend.update(c, |b, _| {
            assert!(b.persistence.borrow().committing());
            b.preset_guards.hold(Some(GROUP.into()))
        })
    });
    let ack = load(t);
    assert!(if auto {
        ack.pending_auto_apply
    } else {
        ack.groups[GROUP].pending_manual_apply
    });
    t.backend.update(&mut t.cx, |b, c| {
        if !auto {
            b.edit_block(GROUP, "Report", |entry| entry.header = Some(false), c);
        }
        let mut lite = b.lite_cfg(GROUP);
        lite.on = true;
        lite.controls.insert("header.clock".into(), false);
        b.layout.lite_by_group.insert(GROUP.into(), lite);
        b.layout_dirty = true;
        c.notify();
    });
    t.settle();
    drop(guard);
    t.backend.update(&mut t.cx, |_, c| c.notify());
    t.settle();
    t.backend.read_with(&t.cx, |b, _| {
        assert!(!b.presets.pending_auto_apply && !b.presets.groups[GROUP].pending_manual_apply);
        assert_eq!(b.lite_cfg(GROUP).controls.get("header.clock"), Some(&false));
        let selected = b.presets.resolved(GROUP, &id, |_| Default::default());
        assert_eq!(selected["lite"]["cfg"]["controls"]["header.clock"], false);
        if auto {
            assert_eq!(selected["auto_dock"]["rail_width"], 310.);
        } else {
            assert!(selected["manual_dock"].to_string().contains("Log"));
            for name in ["Orders", "Report"] {
                assert_eq!(
                    b.block(GROUP, name).and_then(|entry| entry.header),
                    Some(false)
                );
                assert_eq!(selected["blocks"]["entries"][name]["header"], false);
            }
        }
    });
}

/// AUTO can be pending even when this is the only window.
#[test]
fn postponed_auto_install_reads_the_owner_again() {
    run(
        concat!(
            module_path!(),
            "::postponed_auto_install_reads_the_owner_again"
        ),
        |t| postponed_owner(t, PresetMode::Auto),
    );
}

/// A pending MANUAL install is independent of every other group.
#[test]
fn postponed_manual_install_reads_the_owner_again() {
    run(
        concat!(
            module_path!(),
            "::postponed_manual_install_reads_the_owner_again"
        ),
        |t| postponed_owner(t, PresetMode::Manual),
    );
}

/// A surviving peer must be able to finish the write after the initiating window goes away.
#[test]
fn closed_saver_leaves_the_peer_its_latest_controls() {
    run(
        concat!(
            module_path!(),
            "::closed_saver_leaves_the_peer_its_latest_controls"
        ),
        |t| {
            t.open_peer(PEER, SIZE);
            mode(t, GROUP, WorkspaceMode::AutoTrading);
            mode(t, PEER, WorkspaceMode::AutoTrading);
            let id = copies::choose(t, PresetMode::Auto, &strip(), BlocksSection::default());
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::RailWidth(310.));
            let guard = t.with_shell(|s, w, c| {
                save(s, w, c);
                s.backend.update(c, |b, _| {
                    assert!(b.persistence.borrow().committing());
                    b.group_windows.remove(GROUP);
                    b.preset_guards.hold(Some(PEER.into()))
                })
            });
            let (remaining, window) = t.peer.take().unwrap();
            let owner = std::mem::replace(&mut t.window, window);
            t.shell = remaining;
            owner
                .update(&mut t.cx, |_, window, _| window.remove_window())
                .unwrap();
            assert!(load(t).pending_auto_apply);
            t.backend.update(&mut t.cx, |b, c| {
                let mut lite = b.lite_cfg(PEER);
                lite.on = true;
                lite.controls.insert("header.clock".into(), false);
                b.layout.lite_by_group.insert(PEER.into(), lite);
                b.layout_dirty = true;
                c.notify();
            });
            drop(guard);
            t.backend.update(&mut t.cx, |_, c| c.notify());
            t.settle();
            t.backend.read_with(&t.cx, |b, _| {
                assert!(!b.presets.pending_auto_apply);
                assert_eq!(b.lite_cfg(PEER).controls.get("header.clock"), Some(&false));
                let fields = b.presets.resolved(PEER, &id, |_| Default::default());
                assert_eq!(fields["lite"]["cfg"]["controls"]["header.clock"], false);
            });
        },
    );
}

/// A guarded write has already been acknowledged. Later controls still belong to the peer.
#[test]
fn postponed_install_reads_the_peer_again() {
    use moon_core::config::presets::{
        Sections,
        sections::{
            chart_view::{ChartViews, KindView},
            lite::LiteSectionPayload,
        },
    };
    run(
        concat!(module_path!(), "::postponed_install_reads_the_peer_again"),
        |t| {
            t.open_peer(PEER, SIZE);
            mode(t, GROUP, WorkspaceMode::AutoTrading);
            mode(t, PEER, WorkspaceMode::AutoTrading);
            let mut old = strip();
            old.engine = None;
            let id = copies::choose(t, PresetMode::Auto, &old, BlocksSection::default());
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::RailWidth(310.));
            t.with_shell(save);
            let guard = t.backend.update(&mut t.cx, |b, _| {
                assert!(b.persistence.borrow().committing());
                b.preset_guards.hold(Some(PEER.into()))
            });
            assert!(load(t).pending_auto_apply);
            peer(t, |s, w, c| {
                let mut lite = LiteSectionPayload::default();
                lite.cfg.on = true;
                lite.cfg.controls.insert("header.clock".into(), false);
                let mut main = KindView::default();
                main.candle_view.tf_min = 60;
                let views = ChartViews {
                    main: Some(main),
                    ..Default::default()
                };
                let values = Sections::from([
                    ("chart_view".into(), json!(views)),
                    ("lite".into(), json!(lite)),
                ]);
                s.unmeasured_lease(PresetMode::Auto, w, c).apply(
                    PresetMode::Auto,
                    &id,
                    &values,
                    false,
                );
                select(s, "Log", w, c);
            });
            t.settle();
            assert_eq!(peer(t, |s, _, c| painted(s, c)).1, "Log");
            drop(guard);
            t.backend.update(&mut t.cx, |_, c| c.notify());
            t.settle();
            assert_eq!(peer(t, |s, _, c| painted(s, c)).1, "Log");
            let peer_controls = peer(t, |s, w, c| {
                s.unmeasured_lease(PresetMode::Auto, w, c)
                    .capture_auto_group(PEER)
            });
            assert_eq!(
                peer_controls["lite"]["cfg"]["controls"]["header.clock"],
                false
            );
            assert_eq!(
                peer_controls["chart_view"]["main"]["candle_view"]["tf_min"],
                60
            );
            t.backend.read_with(&t.cx, |b, _| {
                assert!(!b.presets.pending_auto_apply);
                let saved = b.presets.resolved(PEER, &id, |_| Default::default());
                assert_eq!(saved["blocks"]["shown"], json!(["Log"]));
                assert_eq!(saved["lite"]["cfg"]["controls"]["header.clock"], false);
                assert_eq!(saved["chart_view"]["main"]["candle_view"]["tf_min"], 60);
            });
        },
    );
}

/// Real section adapters write outside the blocks too. Preserve local chart and header
/// settings, group column order and shared visibility through the pending publication.
#[test]
fn late_auto_sections_survive_publication() {
    use moon_core::config::presets::{
        Sections,
        sections::{
            chart_view::{ChartViews, KindView},
            lite::LiteSectionPayload,
        },
    };
    run(
        concat!(module_path!(), "::late_auto_sections_survive_publication"),
        |t| {
            t.open_peer(PEER, SIZE);
            mode(t, GROUP, WorkspaceMode::AutoTrading);
            mode(t, PEER, WorkspaceMode::AutoTrading);
            let id = copies::choose(t, PresetMode::Auto, &strip(), BlocksSection::default());
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::RailWidth(310.));
            let mut lite = LiteSectionPayload::default();
            lite.cfg.on = true;
            lite.cfg.controls.insert("header.clock".into(), false);
            let mut main = KindView::default();
            main.candle_view.tf_min = 60;
            let views = ChartViews {
                main: Some(main),
                ..Default::default()
            };
            let values = Sections::from([
                ("chart_view".into(), json!(views)),
                ("lite".into(), json!(lite)),
                (
                    "columns".into(),
                    json!({
                        "orders":{"order":["size","core"], "visible":["size"]},
                        "report":{"order":["buydate","coin"], "visible":["buydate"]}
                    }),
                ),
            ]);
            let check = |sections: &Sections| {
                assert_eq!(sections["lite"]["cfg"]["on"], true);
                assert_eq!(sections["lite"]["cfg"]["controls"]["header.clock"], false);
                assert_eq!(sections["chart_view"]["main"]["candle_view"]["tf_min"], 60);
                assert_eq!(
                    sections["columns"]["report"]["order"],
                    json!(["buydate", "coin"])
                );
                assert_eq!(sections["columns"]["orders"]["visible"], json!(["size"]));
            };
            t.with_shell(save);
            peer(t, |s, w, c| {
                assert!(s.backend.read(c).persistence.borrow().committing());
                let mut ctx = s.unmeasured_lease(PresetMode::Auto, w, c);
                ctx.apply(PresetMode::Auto, &id, &values, false);
                check(&ctx.capture_auto_group(PEER));
            });
            let saved = load(t);
            check(&saved.resolved(PEER, &id, |_| Default::default()));
            peer(t, |s, w, c| {
                check(
                    &s.unmeasured_lease(PresetMode::Auto, w, c)
                        .capture_auto_group(PEER),
                );
            });
            let owner = saved.resolved(GROUP, &id, |_| Default::default());
            assert_ne!(owner["lite"]["cfg"]["on"], true);
            assert_ne!(owner["chart_view"]["main"]["candle_view"]["tf_min"], 60);
            assert_eq!(owner["columns"]["orders"]["visible"], json!(["size"]));
        },
    );
}

/// Each new definition starts from this window, but an existing sibling keeps its own choices.
fn copy_window(t: &mut Terminal, new: bool) {
    t.open_peer(PEER, SIZE);
    mode(t, GROUP, WorkspaceMode::AutoTrading);
    mode(t, PEER, WorkspaceMode::AutoTrading);
    let source = copies::choose(t, PresetMode::Auto, &strip(), BlocksSection::default());
    peer(t, |s, w, c| select(s, "Log", w, c));
    t.backend.update(&mut t.cx, |b, c| {
        for (group, header) in [(GROUP, false), (PEER, true)] {
            b.edit_block(group, "Report", |entry| entry.header = Some(header), c);
            b.edit_block(group, "Orders", |entry| entry.header = Some(true), c);
        }
    });
    let entry = if new {
        Entry::New { empty: false }
    } else {
        Entry::Current
    };
    act(t, |s, w, c| open(s, entry, w, c));
    take_sent_core_commands();
    edit(
        t,
        EditOp::SetBlock {
            name: "Orders".into(),
            entry: Box::new(BlockEntry {
                header: Some(false),
                ..Default::default()
            }),
        },
    );
    if new {
        act(t, save);
    } else {
        act(t, |s, w, c| save_as(s, "Other".into(), w, c));
    }
    let saved = load(t);
    let id = &saved.active_auto;
    assert_ne!(*id, source);
    let def = saved.users.iter().find(|p| p.id == *id).unwrap();
    let exported: Value = serde_json::from_str(&to_export_json(def)).unwrap();
    assert_eq!(
        exported["sections"]["blocks"]["entries"]["Report"]["header"],
        false
    );
    assert_eq!(def.sections["blocks"]["entries"]["Report"]["header"], false);
    assert!(def.sections["blocks"]["entries"].get("Orders").is_none());
    assert_eq!(
        def.sections["auto_blocks"]["entries"]["Orders"]["header"],
        false
    );
    for (group, header) in [(GROUP, false), (PEER, true)] {
        let sections = saved.resolved(group, id, |_| Default::default());
        assert_eq!(
            sections["blocks"]["entries"]["Report"]["header"], header,
            "{group}"
        );
        let before = saved.resolved(group, &source, |_| Default::default());
        assert_eq!(before["blocks"]["entries"]["Orders"]["header"], true);
        t.backend.read_with(&t.cx, |b, _| {
            assert_eq!(b.block(group, "Report").unwrap().header, Some(header));
            assert_eq!(b.block(group, "Orders").unwrap().header, Some(false));
        });
    }
    assert_eq!(peer(t, |s, _, c| painted(s, c)).1, "Log");
    assert!(take_sent_core_commands().is_empty());
}

/// Save As must export the same local layer as a copy from the picker.
#[test]
fn copy_includes_the_owners_blocks() {
    run(
        concat!(module_path!(), "::copy_includes_the_owners_blocks"),
        |t| copy_window(t, false),
    );
}

/// A provisional id is also a new definition, even when Done supplies no copy name.
#[test]
fn new_includes_the_owners_blocks() {
    run(
        concat!(module_path!(), "::new_includes_the_owners_blocks"),
        |t| copy_window(t, true),
    );
}
