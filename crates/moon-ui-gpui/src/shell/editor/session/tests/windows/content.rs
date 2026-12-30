//! Captured secondary docks in an actual draft and its installed desktop.

use super::*;
use crate::shell::presets::tests::windows::{save as save_desk, secondary, separate};
use moon_core::config::presets::{
    DockId, PresetNode, Sections, WindowsSection,
    edit::{Source, Target},
};

/// A kept draft is the only durable association between the first capture and its native files.
#[test]
fn resuming_first_adoption_reconnects_panel_and_chart_after_handle_loss() {
    run(
        concat!(
            module_path!(),
            "::resuming_first_adoption_reconnects_panel_and_chart_after_handle_loss"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let source = copies::choose(
                t,
                mode,
                &copies::row(&["Orders", "ChartTabs"]),
                Default::default(),
            );
            act(t, |s, _, c| s.defer_detach_panel("Orders".into(), false, c));
            crate::chart_tabs::tests::desktop::detach(t, "ChartTabs", 7);
            act(t, |s, w, c| open(s, Entry::New { empty: false }, w, c));
            type_name(t, "Restart");
            let state = load(t);
            let draft = state.drafts.iter().next().unwrap();
            let wanted = draft.record.draft.view().windows.clone().unwrap();
            assert_eq!(wanted.windows.len(), 2);
            // Discard all process-local handles' identities. Read only the saved draft on resume.
            act(t, close);
            t.backend.update(&mut t.cx, |b, _| {
                b.presets = state;
                b.preset_windows.identities.get_mut().clear();
            });
            act(t, |s, w, c| open(s, Entry::Resume, w, c));
            act(t, save);
            let saved = load(t);
            assert_ne!(saved.active(GROUP, mode), source);
            let panel = t.backend.read_with(&t.cx, |b, c| {
                let session = b.presets.groups[GROUP]
                    .live_manual
                    .window_session
                    .as_ref()
                    .unwrap();
                assert!(session.kept_windows.as_ref().unwrap().is_empty());
                let panel = session
                    .open
                    .iter()
                    .find(|host| host.window.dock.panel_names() == ["Orders"])
                    .unwrap();
                assert_eq!(panel.slot.as_ref().unwrap().preset, source);
                let name = wanted
                    .panel_names()
                    .find(|name| name.starts_with("ChartTabs~"))
                    .unwrap();
                let chart = b.preset_charts[GROUP].named(&name).unwrap();
                let origin = &session.origins[&wanted
                    .windows
                    .iter()
                    .find(|w| w.dock.panel_names().contains(&name))
                    .unwrap()
                    .id];
                assert_eq!(origin.chart.as_ref().unwrap().num, 7);
                let block = crate::chart_tabs::blocks::chart(b, GROUP, &name)
                    .expect("captured Add settings");
                assert!(crate::chart_tabs::blocks::numbered(block).any(|(_, n)| n == 7));
                let host = &b.preset_charts[GROUP].by_name[&name];
                assert!(
                    chart.read(c).add_has_market(7, (1, MARKET.into()), c),
                    "captured Add, visible {:?}, open {:?}, remaining seeds: {}",
                    host.numbers,
                    host.open,
                    b.preset_windows.seeds.len()
                );
                b.preset_windows
                    .live
                    .values()
                    .find(|live| live.item.window.id == panel.window.id)
                    .unwrap()
                    .handle
            });
            assert!(gpui::VisualTestContext::from_window(panel.into(), &t.cx).simulate_close());
            panel
                .update(&mut t.cx, |_, w, _| w.remove_window())
                .unwrap();
            t.settle();
            t.choose(&source);
            assert!(secondary(t).is_empty());
            t.backend
                .read_with(&t.cx, |b, _| assert!(b.detached.is_empty()));
        },
    );
}

/// A local AUTO reservation lives in the shared template but only once in the owner's draft.
#[test]
fn edit_current_after_a_local_auto_detach_keeps_one_panel() {
    run(
        concat!(
            module_path!(),
            "::edit_current_after_a_local_auto_detach_keeps_one_panel"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, c| {
                b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, c);
            });
            t.settle();
            let id = save_desk(
                t,
                PresetMode::Auto,
                &["Report", "Orders"],
                Default::default(),
                None,
            );
            t.choose(&id);
            act(t, |s, _, c| s.defer_detach_panel("Report".into(), false, c));
            let before = secondary(t);
            assert_eq!(before.len(), 1);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            t.with_shell(|s, _, c| {
                let draft = &s
                    .editing
                    .as_ref()
                    .expect("valid current draft")
                    .read(c)
                    .record
                    .draft;
                assert_eq!(draft.view().dock.panel_names(), ["Orders"]);
                assert_eq!(
                    draft.view().windows.as_ref().unwrap().windows[0]
                        .dock
                        .panel_names(),
                    ["Report"]
                );
                assert!(!draft.is_changed());
            });
            act(t, cancel);
            assert_eq!(secondary(t), before);
            t.backend.read_with(&t.cx, |b, _| {
                assert!(
                    b.auto_dock_topology()
                        .unwrap()
                        .panel_names()
                        .iter()
                        .any(|name| name == "Report")
                );
            });
        },
    );
}

/// Secondary navigation is local to the group and must reach the mounted dock without a rebuild.
#[test]
fn done_shows_the_selected_child_tab_without_rewriting_the_definition() {
    run(
        concat!(
            module_path!(),
            "::done_shows_the_selected_child_tab_without_rewriting_the_definition"
        ),
        |t| {
            for mode in [PresetMode::Manual, PresetMode::Auto] {
                if mode == PresetMode::Auto {
                    t.backend.update(&mut t.cx, |b, c| {
                        b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, c);
                    });
                    t.settle();
                }
                let mut child = separate(9, &[]);
                child.dock.center = PresetNode::Tabs {
                    panels: vec!["Orders".into(), "ChartTabs".into()],
                    active: Some("Orders".into()),
                };
                let id = save_desk(
                    t,
                    mode,
                    &["Report"],
                    Default::default(),
                    Some(vec![child.clone()]),
                );
                t.choose(&id);
                let host = secondary(t)[0];
                let visible = |t: &Terminal| {
                    t.backend.read_with(&t.cx, |b, _| {
                        b.preset_charts[GROUP].by_name["ChartTabs"].visible
                    })
                };
                assert!(!visible(t));
                act(t, |s, w, c| open(s, Entry::Current, w, c));
                act(t, |s, _, c| {
                    s.editing.as_ref().unwrap().update(c, |e, c| {
                        e.record
                            .draft
                            .open_window(DockId::Window(child.id))
                            .unwrap();
                        assert!(e.record.draft.show("ChartTabs"));
                        e.changed(c);
                    })
                });
                act(t, save);
                let state = load(t);
                assert_eq!(secondary(t), [host]);
                let p = state.users.iter().find(|p| p.id == id).unwrap();
                assert_eq!(
                    effective(&p.sections, mode).unwrap().unwrap().windows,
                    [child]
                );
                assert!(visible(t), "tab still covered in {mode:?}");
            }
        },
    );
}

/// Moving a shared panel to a window must not strand it behind a peer's private rectangle.
#[test]
fn a_new_secondary_tab_reaches_an_auto_peer_with_local_geometry() {
    run_with_groups(
        concat!(
            module_path!(),
            "::a_new_secondary_tab_reaches_an_auto_peer_with_local_geometry"
        ),
        true,
        |t| {
            t.open_peer(PEER, SIZE);
            for group in [GROUP, PEER] {
                t.backend.update(&mut t.cx, |b, c| {
                    b.set_workspace_mode(group, WorkspaceMode::AutoTrading, c);
                });
                t.settle();
            }
            let mode = PresetMode::Auto;
            let mut child = separate(22, &["Report"]);
            let id = save_desk(
                t,
                mode,
                &["News", "Orders"],
                Default::default(),
                Some(vec![child.clone()]),
            );
            child.rect.x = 416;
            t.backend.update(&mut t.cx, |b, _| {
                b.presets.remember(
                    PEER,
                    &id,
                    Sections::from([(
                        "windows".into(),
                        json!(WindowsSection {
                            main: None,
                            windows: vec![child.clone()]
                        }),
                    )]),
                )
            });
            t.choose(&id);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            act(t, |s, _, c| {
                s.editing.as_ref().unwrap().update(c, |e, c| {
                    e.record
                        .draft
                        .open_window(DockId::Window(child.id))
                        .unwrap();
                    e.apply(
                        EditOp::Place {
                            source: Source::Existing("News".into()),
                            target: Target::Tab {
                                strip: "Report".into(),
                                index: 1,
                            },
                        },
                        c,
                    )
                    .unwrap();
                })
            });
            act(t, save);
            let state = load(t);
            let fields = state.resolved(PEER, &id, |i| crate::shell::presets::factory(mode, i));
            let main: PresetTopology = serde_json::from_value(fields["auto_dock"].clone()).unwrap();
            assert_eq!(main.panel_names(), ["Orders"]);
            let set = effective(&fields, mode).unwrap().unwrap();
            assert_eq!(set.windows[0].rect.x, 416);
            assert_eq!(set.windows[0].dock.panel_names(), ["Report", "News"]);
        },
    );
}

/// A position reported after Done must reach the install and the next startup together.
#[test]
fn an_acknowledged_edit_preserves_the_latest_drag_of_another_desktop() {
    run_with_groups(
        concat!(
            module_path!(),
            "::an_acknowledged_edit_preserves_the_latest_drag_of_another_desktop"
        ),
        true,
        |t| {
            let mode = PresetMode::Manual;
            copies::choose(t, mode, &copies::row(&["Orders"]), Default::default());
            t.open_peer(PEER, SIZE);
            let mut item = separate(104, &["News"]);
            item.rect.display_uuid =
                t.cx.update(|app| app.primary_display().unwrap().uuid().ok());
            let other = save_desk(t, mode, &["Report"], Default::default(), Some(vec![item]));
            peers::peer(t, |s, w, c| assert!(s.switch_preset(mode, &other, w, c)));
            let child = secondary(t)[0];
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::Add(BlockKind::Log));
            t.with_shell(|s, w, c| {
                save(s, w, c);
                let mut raw = child
                    .update(c, |_, w, c| {
                        crate::window::windowing::window_geom_rect(w, c)
                    })
                    .unwrap();
                raw.x = 239;
                raw.y = 151;
                s.backend.update(c, |b, c| {
                    assert!(b.persistence.borrow().committing());
                    assert_eq!(
                        b.preset_windows.live[&child.window_id()].binding.group,
                        PEER
                    );
                    crate::shell::presets::windows::move_sample(b, child, raw, c);
                });
            });
            let saved = load(t);
            let check = |state: &PresetState| {
                let session = state.groups[PEER]
                    .live_manual
                    .window_session
                    .as_ref()
                    .unwrap();
                let rect = session.open[0].window.rect;
                assert_eq!((rect.x, rect.y), (239, 151));
                let fields = state.resolved(PEER, &other, |_| Default::default());
                assert_eq!(
                    effective(&fields, mode).unwrap().unwrap().windows[0].rect,
                    rect
                );
            };
            t.backend.read_with(&t.cx, |b, _| {
                check(&b.presets);
                assert!(b.preset_windows.pending_bounds.is_empty());
                assert_eq!(
                    b.preset_windows.live[&child.window_id()].item.window.rect.x,
                    239
                );
            });
            check(&saved);
        },
    );
}

/// A local resize follows shared moves. A peer's own move of a different tab still wins.
#[test]
fn an_auto_peer_only_follows_moves_from_the_same_shared_window() {
    run_with_groups(
        concat!(
            module_path!(),
            "::an_auto_peer_only_follows_moves_from_the_same_shared_window"
        ),
        true,
        |t| {
            t.open_peer(PEER, SIZE);
            for group in [GROUP, PEER] {
                t.backend.update(&mut t.cx, |b, c| {
                    b.set_workspace_mode(group, WorkspaceMode::AutoTrading, c);
                });
                t.settle();
            }
            let mode = PresetMode::Auto;
            let source = separate(105, &["News", "Log", "Report"]);
            let dest = separate(106, &["Assets"]);
            let third = separate(107, &["CoreStatus"]);
            let id = save_desk(
                t,
                mode,
                &["Orders"],
                Default::default(),
                Some(vec![source.clone(), dest.clone(), third.clone()]),
            );
            let mut local = WindowsSection {
                main: None,
                windows: vec![source.clone(), dest.clone(), third.clone()],
            };
            local.windows[0].dock = copies::row(&["News", "Report"]);
            local.windows[1].rect.x = 411;
            local.windows[1].enabled = false;
            local.windows[2].dock = copies::row(&["CoreStatus", "Log"]);
            t.backend.update(&mut t.cx, |b, _| {
                b.presets.remember(
                    PEER,
                    &id,
                    Sections::from([("windows".into(), json!(local))]),
                );
            });
            t.choose(&id);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            for (name, index) in [("News", 1), ("Log", 2)] {
                act(t, |s, _, c| {
                    s.editing.as_ref().unwrap().update(c, |e, c| {
                        e.record.draft.open_window(DockId::Window(dest.id)).unwrap();
                        e.apply(
                            EditOp::Place {
                                source: Source::Existing(name.into()),
                                target: Target::Tab {
                                    strip: "Assets".into(),
                                    index,
                                },
                            },
                            c,
                        )
                        .unwrap();
                    });
                });
            }
            act(t, save);
            let state = load(t);
            let desktop = |group| {
                let fields = state.resolved(group, &id, |_| Default::default());
                effective(&fields, mode).unwrap().unwrap()
            };
            let owner = desktop(GROUP);
            assert_eq!(
                owner.get(dest.id).unwrap().dock.panel_names(),
                ["Assets", "News", "Log"]
            );
            let peer = desktop(PEER);
            assert_eq!(peer.get(source.id).unwrap().dock.panel_names(), ["Report"]);
            let target = peer.get(dest.id).unwrap();
            assert!(!target.enabled);
            assert_eq!(target.rect.x, 411);
            assert_eq!(target.dock.panel_names(), ["Assets", "News"]);
            assert_eq!(
                peer.get(third.id).unwrap().dock.panel_names(),
                ["CoreStatus", "Log"]
            );
        },
    );
}
