//! Both Save As routes, a fresh draft and the map must agree on what was taken.

use super::*;
mod content;
use moon_core::config::presets::{PresetTopology, sections::windows::effective, user};

/// A real detached window, not simply a stored specification.
fn away(t: &mut Terminal) -> PresetId {
    let source = copies::choose(
        t,
        PresetMode::Manual,
        &copies::row(&["Orders", "Report"]),
        Default::default(),
    );
    act(t, |s, _, c| s.defer_detach_panel("Orders".into(), false, c));
    t.backend
        .read_with(&t.cx, |b, _| assert_eq!(b.detached_panel_windows.len(), 1));
    source
}

/// Publish a single copy, reload it from disk, then leave for the original preset.
fn adopted(t: &mut Terminal, source: PresetId) {
    let state = load(t);
    let id = state.active(GROUP, PresetMode::Manual);
    assert_ne!(id, source);
    let preset = state.users.iter().find(|p| p.id == id).expect("new file");
    let desktop = effective(&preset.sections, PresetMode::Manual)
        .unwrap()
        .expect("windows");
    assert_eq!(desktop.windows.len(), 1);
    assert_eq!(desktop.windows[0].dock.panel_names(), ["Orders"]);
    assert!(desktop.windows[0].rect.display_uuid.is_some());
    let dock: PresetTopology =
        serde_json::from_value(preset.sections["manual_dock"].clone()).unwrap();
    assert_eq!(dock.panel_names(), ["Report"]);
    t.choose(&source);
    let panels = t.with_shell(|s, _, c| s.dock.read(c).topology_by_name(c).panel_names());
    assert_eq!(panels, ["Orders", "Report"]);
    t.cx.update(|app| assert_eq!(app.windows().len(), 1));
}

/// An empty draft remains empty, a current-window draft starts with the real topology.
#[test]
fn new_from_current_takes_the_open_panel_once() {
    run(
        concat!(
            module_path!(),
            "::new_from_current_takes_the_open_panel_once"
        ),
        |t| {
            let source = away(t);
            act(t, |s, w, c| open(s, Entry::New { empty: true }, w, c));
            t.with_shell(|s, _, c| {
                assert!(
                    s.editing
                        .as_ref()
                        .unwrap()
                        .read(c)
                        .record
                        .draft
                        .view()
                        .windows
                        .is_none()
                )
            });
            act(t, cancel);
            act(t, |s, w, c| open(s, Entry::New { empty: false }, w, c));
            t.with_shell(|s, _, c| {
                let draft = &s.editing.as_ref().unwrap().read(c).record.draft;
                assert_eq!(draft.view().dock.panel_names(), ["Report"]);
                assert_eq!(
                    draft.view().windows.as_ref().unwrap().windows[0]
                        .dock
                        .panel_names(),
                    ["Orders"]
                );
            });
            type_name(t, "New desktop");
            act(t, save);
            adopted(t, source);
        },
    );
}

/// Catalogue Save As must not write the captured window back into the departing definition.
#[test]
fn picker_save_as_takes_the_open_panel_once() {
    run(
        concat!(module_path!(), "::picker_save_as_takes_the_open_panel_once"),
        |t| {
            let source = away(t);
            act(t, |s, w, c| {
                let fields = s.preset_snapshot(w, c).unwrap();
                let p = user::snapshot("Picker copy", PresetMode::Manual, fields).unwrap();
                save_copy(s, p, w, c);
            });
            adopted(t, source);
        },
    );
}

/// A copy made inside the editor adopts the desktop on Done.
#[test]
fn editor_save_as_takes_the_open_panel_once() {
    run(
        concat!(module_path!(), "::editor_save_as_takes_the_open_panel_once"),
        |t| {
            let source = away(t);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            act(t, |s, w, c| save_as(s, "Editor copy".into(), w, c));
            adopted(t, source);
        },
    );
}

/// A separate tab survives conversion to an independent host and leaves the original set.
#[test]
fn picker_save_as_adopts_a_live_detached_chart() {
    run(
        concat!(
            module_path!(),
            "::picker_save_as_adopts_a_live_detached_chart"
        ),
        |t| {
            let source = copies::choose(
                t,
                PresetMode::Manual,
                &copies::row(&["ChartTabs"]),
                Default::default(),
            );
            crate::chart_tabs::tests::desktop::detach(t, "ChartTabs", 7);
            let old = t
                .backend
                .read_with(&t.cx, |b, _| b.detached_chart_windows[0].1.window_id());
            act(t, |s, w, c| {
                let fields = s.preset_snapshot(w, c).unwrap();
                save_copy(
                    s,
                    user::snapshot("Separate chart", PresetMode::Manual, fields).unwrap(),
                    w,
                    c,
                );
            });
            let state = load(t);
            let current = state.active(GROUP, PresetMode::Manual);
            let fields = &state
                .users
                .iter()
                .find(|p| p.id == current)
                .unwrap()
                .sections;
            let set = effective(fields, PresetMode::Manual)
                .unwrap()
                .expect("chart on the map");
            assert_eq!(set.windows.len(), 1);
            let names = set.windows[0].dock.panel_names();
            assert_eq!(names.len(), 1);
            assert!(names[0].starts_with("ChartTabs~"));
            let tabs = &fields["blocks"]["entries"][&names[0]]["settings"]["tabs"];
            assert_eq!(tabs[0]["kind"], "main");
            assert_eq!(tabs[1]["kind"], "add");
            assert_eq!(tabs[1]["set"], 7);
            let child = crate::shell::presets::tests::windows::secondary(t);
            assert_eq!(child.len(), 1);
            assert_ne!(child[0].window_id(), old);
            t.backend.read_with(&t.cx, |b, c| {
                assert!(b.detached_chart_windows.is_empty());
                assert!(b.chart_specs.iter().all(|s| s.detached.is_none()));
                let chart = b.preset_charts[GROUP]
                    .named(&names[0])
                    .expect("new chart owner");
                assert!(chart.read(c).add_has_market(7, (1, MARKET.into()), c));
            });
            t.choose(&source);
            assert!(crate::shell::presets::tests::windows::secondary(t).is_empty());
        },
    );
}

/// A pending map edit must never resize a peer, including when both reload a MANUAL definition.
#[test]
fn only_done_moves_the_edited_terminal_on_the_map() {
    use moon_core::config::{
        layout::GeomRect,
        presets::{WindowsSection, edit::windows::WindowOp},
    };
    run_with_groups(
        concat!(
            module_path!(),
            "::only_done_moves_the_edited_terminal_on_the_map"
        ),
        true,
        |t| {
            let mode = PresetMode::Manual;
            let id = copies::choose(t, mode, &copies::row(&["Orders"]), Default::default());
            t.open_peer(PEER, [1480., 830.]);
            let (shell, peer) = t.peer.clone().unwrap();
            peer.update(&mut t.cx, |_, w, c| {
                assert!(shell.update(c, |s, c| s.switch_preset(mode, &id, w, c)))
            })
            .unwrap();
            t.settle();
            let bounds = |t: &mut Terminal| {
                [t.window, peer].map(|h| h.update(&mut t.cx, |_, w, _| w.bounds()).unwrap())
            };
            let before = bounds(t);
            let platform = std::rc::Rc::new(t.cx.clone());
            t.cx.update(|app| {
                app.set_global(
                    crate::window::preset_window::main_placement::tests::Platform(
                        std::rc::Rc::downgrade(&platform),
                    ),
                );
            });
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            act(t, |s, _, c| {
                let monitor = crate::window::preset_window::geometry::monitors(c)
                    .into_iter()
                    .find(|m| m.primary)
                    .unwrap();
                s.editing.as_ref().unwrap().update(c, |e, c| {
                    let window = GeomRect {
                        x: 75,
                        y: 90,
                        w: 1234,
                        h: 795,
                        maximized: false,
                        fullscreen: false,
                        display_uuid: Some(uuid::Uuid::from_u128(77)),
                    };
                    e.record
                        .draft
                        .apply_window(
                            WindowOp::Enable {
                                windows: WindowsSection::default(),
                                blocks: BlocksSection::default(),
                            },
                            e.area.gap,
                            1.,
                        )
                        .unwrap();
                    e.record
                        .draft
                        .apply_window(
                            WindowOp::PlaceMain {
                                monitor,
                                rect: window,
                            },
                            e.area.gap,
                            1.,
                        )
                        .unwrap();
                    e.changed(c);
                });
            });
            assert_eq!(bounds(t), before);
            act(t, save);
            let _ = load(t);
            let after = bounds(t);
            assert_eq!(after[0].origin, gpui::point(gpui::px(75.), gpui::px(90.)));
            t.backend.read_with(&t.cx, |b, _| {
                let saved = &b.layout.groups[GROUP];
                assert_eq!((saved.x, saved.y), (75, 90));
            });
            assert_eq!(after[0].size, gpui::size(gpui::px(1234.), gpui::px(795.)));
            assert_eq!(after[1], before[1]);
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.presets.active(PEER, mode)),
                id
            );
        },
    );
}

/// A saved desktop can predate an ordinary OS move. Changing a child must leave that move alone.
#[test]
fn editing_only_the_child_keeps_the_terminal_where_the_owner_put_it() {
    use crate::shell::presets::tests::windows::separate;
    use moon_core::config::presets::{WindowsSection, edit::WindowOp};
    run(
        concat!(
            module_path!(),
            "::editing_only_the_child_keeps_the_terminal_where_the_owner_put_it"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let id = copies::choose(t, mode, &copies::row(&["Orders"]), Default::default());
            let child = separate(61, &["News"]);
            let saved = child.rect;
            let key = child.id;
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            act(t, |s, _, c| {
                s.editing.as_ref().unwrap().update(c, |e, c| {
                    e.record
                        .draft
                        .apply_window(
                            WindowOp::Enable {
                                windows: WindowsSection {
                                    main: Some(saved),
                                    windows: vec![child],
                                },
                                blocks: BlocksSection::default(),
                            },
                            e.area.gap,
                            1.,
                        )
                        .unwrap();
                    e.changed(c);
                });
            });
            act(t, save);
            let _ = load(t);
            let platform = std::rc::Rc::new(t.cx.clone());
            t.cx.update(|app| {
                app.set_global(
                    crate::window::preset_window::main_placement::tests::Platform(
                        std::rc::Rc::downgrade(&platform),
                    ),
                )
            });
            let origin = gpui::point(gpui::px(103.), gpui::px(122.));
            platform.simulate_window_move(t.window.into(), origin);
            t.settle();
            let before = t.with_shell(|_, w, _| w.bounds());
            assert_eq!(before.origin, origin);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            act(t, |s, _, c| {
                s.editing.as_ref().unwrap().update(c, |e, c| {
                    e.record
                        .draft
                        .apply_window(
                            WindowOp::Rename {
                                id: key,
                                name: Some("Desk B".into()),
                            },
                            e.area.gap,
                            1.,
                        )
                        .unwrap();
                    e.changed(c);
                });
            });
            act(t, save);
            let state = load(t);
            assert_eq!(t.with_shell(|_, w, _| w.bounds()), before);
            let fields = state.resolved(GROUP, &id, |p| crate::shell::presets::factory(mode, p));
            let set = effective(&fields, mode).unwrap().unwrap();
            assert_eq!(set.main, Some(saved));
            assert_eq!(set.windows[0].name.as_deref(), Some("Desk B"));
        },
    );
}

/// A local close remains private when an unrelated edit rewrites the shared AUTO file.
#[test]
fn rewriting_auto_preserves_the_shared_desk_and_only_the_owners_override() {
    use moon_core::config::{
        layout::GeomRect,
        presets::{PresetWindow, Sections, WindowsSection},
    };
    run_with_groups(
        concat!(
            module_path!(),
            "::rewriting_auto_preserves_the_shared_desk_and_only_the_owners_override"
        ),
        true,
        |t| {
            t.open_peer(PEER, SIZE);
            for group in [GROUP, PEER] {
                t.backend.update(&mut t.cx, |b, c| {
                    assert!(b.set_workspace_mode(group, WorkspaceMode::AutoTrading, c));
                });
                t.settle();
            }
            let mode = PresetMode::Auto;
            let set = WindowsSection {
                main: None,
                windows: vec![PresetWindow {
                    id: uuid::Uuid::from_u128(17),
                    name: None,
                    enabled: true,
                    rect: GeomRect {
                        x: 25,
                        y: 30,
                        w: 575,
                        h: 355,
                        maximized: false,
                        fullscreen: false,
                        display_uuid: None,
                    },
                    dock: copies::row(&["News"]),
                }],
            };
            let mut local = set.clone();
            local.windows[0].enabled = false;
            local.windows[0].rect.x = 416;
            let def = user::snapshot(
                "Shared desktop",
                mode,
                Sections::from([
                    ("auto_dock".into(), json!(copies::row(&["Orders"]))),
                    ("auto_windows".into(), json!(set)),
                ]),
            )
            .unwrap();
            let id = t.backend.update(&mut t.cx, |b, _| {
                let id = b
                    .presets
                    .add_user(&paths::user_presets_dir(), def, &[], false)
                    .unwrap();
                b.presets.remember(
                    GROUP,
                    &id,
                    Sections::from([("windows".into(), json!(local))]),
                );
                id
            });
            t.choose(&id);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            type_name(t, "Renamed desktop");
            act(t, save);
            let state = load(t);
            let saved = state.users.iter().find(|p| p.id == id).unwrap();
            assert_eq!(saved.name, PresetName::Text("Renamed desktop".into()));
            assert_eq!(saved.sections.get("auto_windows"), Some(&json!(set)));
            assert!(!saved.sections.contains_key("windows"));
            for (group, expected) in [(GROUP, local), (PEER, set)] {
                let sections =
                    state.resolved(group, &id, |i| crate::shell::presets::factory(mode, i));
                assert_eq!(
                    effective(&sections, mode).unwrap(),
                    Some(expected),
                    "{group}"
                );
            }
        },
    );
}

/// A late order guard can leave the old physical desktop editable after the new journal is written.
#[test]
fn pending_install_parks_only_the_detachments_still_present_at_release() {
    use crate::window::detached::DetachedSpec;
    use moon_core::config::presets::{WindowsSection, edit::windows::WindowOp};
    run(
        concat!(
            module_path!(),
            "::pending_install_parks_only_the_detachments_still_present_at_release"
        ),
        |t| {
            away(t);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            act(t, |s, _, c| {
                s.editing.as_ref().unwrap().update(c, |e, c| {
                    e.record
                        .draft
                        .apply_window(
                            WindowOp::Enable {
                                windows: WindowsSection::default(),
                                blocks: BlocksSection::default(),
                            },
                            e.area.gap,
                            1.,
                        )
                        .unwrap();
                    e.changed(c);
                })
            });
            let guard = t.with_shell(|s, w, c| {
                save(s, w, c);
                s.backend.update(c, |b, _| {
                    assert!(b.persistence.borrow().committing());
                    b.preset_guards.hold(Some(GROUP.into()))
                })
            });
            assert!(load(t).groups[GROUP].pending_manual_apply);
            // Here the native close has been acknowledged and a new window awaits its first frame.
            let old = t.backend.update(&mut t.cx, |b, _| {
                let removed = crate::window::detached::take_windows(b, |group| group == GROUP);
                b.detached.retain(|d| d.group != GROUP);
                b.detached
                    .push(DetachedSpec::new(GROUP.into(), "News".into()));
                removed
            });
            t.cx.update(|c| crate::window::windowing::close_all(old, c));
            drop(guard);
            t.backend.update(&mut t.cx, |_, c| c.notify());
            t.settle();
            t.backend.read_with(&t.cx, |b, _| {
                let session = b.presets.groups[GROUP]
                    .live_manual
                    .window_session
                    .as_ref()
                    .unwrap();
                assert!(session.claim.is_some());
                let saved = session.kept_windows.as_ref().unwrap();
                assert_eq!(saved.len(), 1);
                assert_eq!(saved[0].window.dock.panel_names(), ["News"]);
                assert!(!b.detached.iter().any(|d| d.group == GROUP));
            });
        },
    );
}

/// A peer keeps its independent position, but cannot own a second copy of the new shared tab.
#[test]
fn moving_an_auto_block_home_prunes_only_that_block_from_the_peer() {
    use crate::shell::presets::tests::windows::{save as save_desk, separate};
    use moon_core::config::presets::{
        Sections, WindowsSection,
        edit::{Source, Target},
    };
    run_with_groups(
        concat!(
            module_path!(),
            "::moving_an_auto_block_home_prunes_only_that_block_from_the_peer"
        ),
        true,
        |t| {
            t.open_peer(PEER, SIZE);
            for group in [GROUP, PEER] {
                t.backend.update(&mut t.cx, |b, c| {
                    assert!(b.set_workspace_mode(group, WorkspaceMode::AutoTrading, c));
                });
                t.settle();
            }
            let mode = PresetMode::Auto;
            let child = separate(22, &["News", "Report"]);
            let id = save_desk(
                t,
                mode,
                &["Orders"],
                Default::default(),
                Some(vec![child.clone()]),
            );
            let mut local = child;
            local.rect.x = 416;
            t.backend.update(&mut t.cx, |b, _| {
                b.presets.remember(
                    PEER,
                    &id,
                    Sections::from([(
                        "windows".into(),
                        json!(WindowsSection {
                            main: None,
                            windows: vec![local]
                        }),
                    )]),
                );
            });
            t.choose(&id);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(
                t,
                EditOp::Place {
                    source: Source::Existing("News".into()),
                    target: Target::Tab {
                        strip: "Orders".into(),
                        index: 1,
                    },
                },
            );
            act(t, save);
            let state = load(t);
            let fields = state.resolved(PEER, &id, |i| crate::shell::presets::factory(mode, i));
            let dock: PresetTopology = serde_json::from_value(fields["auto_dock"].clone()).unwrap();
            assert_eq!(dock.panel_names(), ["Orders", "News"]);
            let set = effective(&fields, mode).unwrap().unwrap();
            assert_eq!(set.windows[0].rect.x, 416);
            assert_eq!(set.windows[0].dock.panel_names(), ["Report"]);
        },
    );
}

/// An actual previously detached panel remains in the same native window through every preview.
#[test]
fn the_map_takes_the_open_panel_on_enable_and_cancel_keeps_its_handle() {
    use crate::shell::presets::tests::windows::secondary;
    run(
        concat!(
            module_path!(),
            "::the_map_takes_the_open_panel_on_enable_and_cancel_keeps_its_handle"
        ),
        |t| {
            away(t);
            let before = live(t);
            let old = secondary(t);
            assert_eq!(old.len(), 1);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            let mut view = gpui::VisualTestContext::from_window(t.window.into(), &t.cx);
            let click = |v: &mut gpui::VisualTestContext, id: &'static str| {
                let at = v
                    .debug_bounds(id)
                    .unwrap_or_else(|| panic!("missing {id}"))
                    .center();
                v.simulate_mouse_move(at, None, gpui::Modifiers::none());
                v.simulate_click(at, gpui::Modifiers::none());
                v.simulate_frame();
            };
            click(&mut view, "moon-tab:1");
            click(&mut view, "editor-win-switch");
            t.settle();
            t.with_shell(|s, _, c| {
                let draft = &s.editing.as_ref().unwrap().read(c).record.draft;
                let set = draft.view().windows.as_ref().unwrap();
                assert_eq!(set.windows.len(), 1);
                assert_eq!(set.windows[0].dock.panel_names(), ["Orders"]);
                assert!(set.windows[0].rect.display_uuid.is_some());
                assert_eq!(draft.view().dock.panel_names(), ["Report"]);
            });
            click(&mut view, "editor-win-open-1");
            click(&mut view, "editor-win-delete-1");
            t.settle();
            assert_eq!(secondary(t), old);
            act(t, cancel);
            assert_eq!(secondary(t), old);
            assert_eq!(live(t), before);
        },
    );
}

/// Drive the complete path, including the actual Done command and the reloaded preset file.
#[test]
fn the_saved_window_is_installed_once_after_the_map_reaches_done() {
    use crate::shell::presets::tests::windows::secondary;
    run(
        concat!(
            module_path!(),
            "::the_saved_window_is_installed_once_after_the_map_reaches_done"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let id = copies::choose(t, mode, &copies::row(&["Orders"]), Default::default());
            let before = live(t);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            let mut v = gpui::VisualTestContext::from_window(t.window.into(), &t.cx);
            let click = |v: &mut gpui::VisualTestContext, id: &'static str| {
                let at = v
                    .debug_bounds(id)
                    .unwrap_or_else(|| panic!("missing {id}"))
                    .center();
                v.simulate_mouse_move(at, None, gpui::Modifiers::none());
                v.simulate_click(at, gpui::Modifiers::none());
                v.simulate_frame();
            };
            for control in [
                "moon-tab:1",
                "editor-win-switch",
                "editor-win-add",
                "editor-card-BtcMini",
                "moon-tab:1",
                "editor-win-name",
            ] {
                click(&mut v, control);
                t.settle();
            }
            v.simulate_input("Desk A");
            t.settle();
            assert_eq!(live(t), before);
            assert!(secondary(t).is_empty());
            click(&mut v, "editor-done");
            let state = load(t);
            let saved = state.users.iter().find(|p| p.id == id).unwrap();
            let set = effective(&saved.sections, mode)
                .unwrap()
                .expect("installed desktop");
            assert_eq!(set.windows.len(), 1);
            let item = &set.windows[0];
            assert_eq!(item.name.as_deref(), Some("Desk A"));
            assert_eq!(item.dock.panel_names(), ["BtcMini"]);
            let windows = secondary(t);
            assert_eq!(windows.len(), 1);
            let actual = windows[0]
                .update(&mut t.cx, |_, w, c| {
                    crate::window::preset_window::geometry::capture(w, c)
                })
                .unwrap()
                .unwrap();
            assert_eq!(actual, item.rect);
            assert!(t.with_shell(|s, _, _| s.editing.is_none()));
        },
    );
}
