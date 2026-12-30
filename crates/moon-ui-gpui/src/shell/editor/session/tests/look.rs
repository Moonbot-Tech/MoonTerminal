//! Real workspace hosts, scene mounts, staged writes and the first frame after a restart.

use super::*;
use crate::shell::presets::tests::terminal::first_frame;
use gpui::{VisualTestContext, WindowHandle};
use moon_core::{
    config::{UiThemeMode, presets::sections::look::LookSection},
    session::take_sent_core_commands,
};
use moon_ui::{MoonPalette, MoonTheme, Root};

mod sizes;
mod ui;

/// Sample real window state after applying pending native geometry, including detached hosts.
pub(super) fn visible(t: &Terminal, handle: WindowHandle<Root>, mode: UiThemeMode, zoom: f32) {
    let mut visual = VisualTestContext::from_window(handle.into(), &t.cx);
    visual.run_until_parked();
    visual.simulate_frame();
    visual.update(|w, c| {
        let expected = MoonTheme::from_config(crate::startup::moon_theme_config_for_presentation(
            mode, zoom,
        ));
        assert_eq!(MoonPalette::active(c), expected.palette);
        assert_eq!(w.content_zoom(), zoom);
        if !mode.is_light() {
            assert_eq!(t.backend.read(c).chart_appearance_in(w).mode, mode);
        }
    });
}

/// Reopen through the boot projection, without first switching to the active preset again.
fn restart(state: PresetState, mode: WorkspaceMode, zoom: f32) {
    let mut cx = Terminal::app();
    let backend = cx.update(|c| fixtures::backend_with_presets(11, state, c));
    backend.update(&mut cx, |b, _| {
        copies::seed(b);
        b.layout.workspace_mode_by_group.insert(GROUP.into(), mode);
        let expected = LookSection::new(Some(UiThemeMode::Obsidian), Some((zoom * 100.) as u16));
        assert_eq!(
            LookSection::from(b.look_of(GROUP, mode)),
            expected,
            "missing at boot"
        );
        b.presets_writable = true;
        b.auto_dock_automatic_persistence_allowed = true;
    });
    let first = first_frame(GROUP);
    let mut reopened = Terminal::open(cx, backend, GROUP, SIZE, None);
    let drawn = first.get().expect("first startup frame");
    assert_eq!((drawn.palette, drawn.zoom), (MoonPalette::OBSIDIAN, zoom));
    visible(&reopened, reopened.window, UiThemeMode::Obsidian, zoom);
    reopened.with_shell(|s, w, c| {
        let fields = s.preset_snapshot(w, c).expect("live capture");
        let choice = LookSection::from_sections(mode.into(), &fields);
        assert_eq!(choice.theme(), Some(UiThemeMode::Obsidian));
        assert_eq!(choice.scale(), Some((zoom * 100.) as u16));
    });
}

/// A draft zoom must not enlarge the native window. A committed choice must, even when
/// the rendered zoom already matches it. Switching back releases the old minimum.
#[test]
fn preset_look_live_minimum_tracks_commits_and_leaves_peers_alone() {
    run_with_groups(
        concat!(
            module_path!(),
            "::preset_look_live_minimum_tracks_commits_and_leaves_peers_alone"
        ),
        true,
        |t| {
            use crate::window::group_window::{GROUP_WINDOW_MIN_H, GROUP_WINDOW_MIN_W};
            use gpui::{px, size};
            let source = copies::choose(
                t,
                PresetMode::Manual,
                &copies::row(&["Orders", "Log"]),
                BlocksSection::default(),
            );
            t.open_peer(PEER, SIZE);
            let mut main = VisualTestContext::from_window(t.window.into(), &t.cx);
            let mut other =
                VisualTestContext::from_window(t.peer.as_ref().unwrap().1.into(), &t.cx);
            let normal = size(px(GROUP_WINDOW_MIN_W), px(GROUP_WINDOW_MIN_H));
            main.simulate_resize(normal);
            other.simulate_resize(normal);
            t.settle();
            let work = main.update(|w, c| {
                w.display(c)
                    .or_else(|| c.primary_display())
                    .unwrap()
                    .visible_bounds()
                    .size
            });
            let expected = size(
                (normal.width * 2.).min(work.width),
                (normal.height * 2.).min(work.height),
            );
            assert_ne!(expected, normal);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::Look(LookSection::new(None, Some(200))));
            assert_eq!(main.update(|w, _| w.bounds().size), normal);
            // A real resize during the preview still records the native size, independent of zoom.
            let wider = normal.width + px(16.);
            main.simulate_resize(size(wider, normal.height));
            t.settle();
            t.backend.read_with(&t.cx, |b, _| {
                assert_eq!(b.layout.groups[GROUP].w, wider.as_f32() as u32);
            });
            main.simulate_resize(normal);
            t.settle();
            t.with_shell(|s, w, c| save_as(s, "Scaled".into(), w, c));
            let state = load(t);
            assert_ne!(state.active(GROUP, PresetMode::Manual), source);
            assert_eq!(main.update(|w, _| w.bounds().size), expected);
            assert_eq!(other.update(|w, _| w.bounds().size), normal);
            main.simulate_resize(normal);
            assert_eq!(main.update(|w, _| w.bounds().size), expected);
            t.choose(&source);
            main.simulate_resize(normal);
            assert_eq!(main.update(|w, _| w.bounds().size), normal);
        },
    );
}

/// Editing repaints one real window, never its peer, the detached host or a live capture.
#[test]
fn preset_look_manual_preview_cancel_save_as_and_refused_switch() {
    run_with_groups(
        concat!(
            module_path!(),
            "::preset_look_manual_preview_cancel_save_as_and_refused_switch"
        ),
        true,
        |t| {
            use crate::window::detached::{self, DetachedSpec};
            let source = copies::choose(
                t,
                PresetMode::Manual,
                &copies::row(&["ChartTabs", "Orders"]),
                BlocksSection::default(),
            );
            t.open_peer(PEER, SIZE);
            let peer = t.peer.as_ref().unwrap().1;
            let mut spec = DetachedSpec::new(GROUP.into(), "Log".into());
            let child =
                t.cx.update(|c| detached::spawn(c, &t.backend, &mut spec, None, None))
                    .unwrap();
            t.settle();
            let change = LookSection::new(Some(UiThemeMode::Obsidian), Some(150));
            let before = live(t);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            take_sent_core_commands();
            edit(t, EditOp::Look(change));
            visible(t, t.window, UiThemeMode::Obsidian, 1.5);
            visible(t, child, UiThemeMode::Light, 1.);
            visible(t, peer, UiThemeMode::Light, 1.);
            assert_eq!(before, live(t));
            assert!(take_sent_core_commands().is_empty());
            act(t, |s, _, c| {
                s.editing.as_ref().unwrap().update(c, Editor::undo)
            });
            visible(t, t.window, UiThemeMode::Light, 1.);
            act(t, |s, _, c| {
                s.editing.as_ref().unwrap().update(c, Editor::redo)
            });
            visible(t, t.window, UiThemeMode::Obsidian, 1.5);
            act(t, cancel);
            visible(t, t.window, UiThemeMode::Light, 1.);
            assert_eq!(before, live(t));
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::Look(change));
            edit(t, EditOp::Add(BlockKind::Figures));
            act(t, |s, w, c| save_as(s, "Other".into(), w, c));
            let saved = load(t);
            let copy = saved.active(GROUP, PresetMode::Manual);
            assert_ne!(copy, source);
            visible(t, child, UiThemeMode::Obsidian, 1.5);
            visible(t, peer, UiThemeMode::Light, 1.);
            let hold = t
                .backend
                .update(&mut t.cx, |b, _| b.preset_guards.hold(Some(GROUP.into())));
            assert!(!act(t, |s, w, c| s.switch_preset(
                PresetMode::Manual,
                &source,
                w,
                c
            )));
            visible(t, t.window, UiThemeMode::Obsidian, 1.5);
            drop(hold);
            let first = first_frame(GROUP);
            t.choose(&source);
            let drawn = first.get().expect("first source frame");
            assert!(!drawn.panels.iter().any(|name| name == "Alerts"));
            assert_eq!((drawn.palette, drawn.zoom), (MoonPalette::LIGHT, 1.));
            visible(t, t.window, UiThemeMode::Light, 1.);
            visible(t, child, UiThemeMode::Light, 1.);
            let first = first_frame(GROUP);
            t.choose(&copy);
            let drawn = first.get().expect("first copy frame");
            assert!(
                drawn.panels.iter().any(|name| name == "Alerts"),
                "{:?}",
                drawn.panels
            );
            assert_eq!((drawn.palette, drawn.zoom), (MoonPalette::OBSIDIAN, 1.5));
            visible(t, t.window, UiThemeMode::Obsidian, 1.5);
            restart(saved, WorkspaceMode::Classic, 1.5);
        },
    );
}

/// Saving the active tab is a partial update, as is resetting just the layout. Neither
/// operation may clear the committed look on screen while the file still contains it.
#[test]
fn preset_look_tab_visit_and_dock_reset_preserve_the_selection() {
    run(
        concat!(
            module_path!(),
            "::preset_look_tab_visit_and_dock_reset_preserve_the_selection"
        ),
        |t| {
            use crate::shell::presets::DockReset;
            use moon_core::config::presets::{PresetNode, PresetTopology};
            let tree = PresetTopology {
                center: PresetNode::Tabs {
                    panels: vec!["Orders".into(), "Log".into()],
                    active: Some("Orders".into()),
                },
                ..Default::default()
            };
            let id = copies::choose(t, PresetMode::Manual, &tree, BlocksSection::default());
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            let own = LookSection::new(Some(UiThemeMode::Obsidian), Some(125));
            edit(t, EditOp::Look(own));
            t.with_shell(save);
            drain(t);
            visible(t, t.window, UiThemeMode::Obsidian, 1.25);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            act(t, |s, _, c| {
                s.editing.as_ref().unwrap().update(c, |e, c| {
                    assert!(e.record.draft.show("Log"));
                    e.changed(c);
                });
            });
            t.with_shell(save);
            let fields = load(t).resolved(GROUP, &id, |_| Default::default());
            assert_eq!(fields["manual_dock"]["center"]["active"], "Log");
            assert_eq!(LookSection::from_sections(PresetMode::Manual, &fields), own);
            visible(t, t.window, UiThemeMode::Obsidian, 1.25);
            assert_eq!(act(t, Shell::reset_preset_dock), DockReset::Done);
            visible(t, t.window, UiThemeMode::Obsidian, 1.25);
        },
    );
}

/// The editable definition and the actual journal must drop the look immediately, before
/// a reload has a chance to repair an empty section or forget an old file version.
#[test]
fn preset_look_user_clear_downgrades_the_live_and_stored_journal() {
    run(
        concat!(
            module_path!(),
            "::preset_look_user_clear_downgrades_the_live_and_stored_journal"
        ),
        |t| {
            let id = copies::choose(
                t,
                PresetMode::Manual,
                &copies::row(&["Orders", "Log"]),
                BlocksSection::default(),
            );
            for choice in [Some(UiThemeMode::Obsidian), None] {
                act(t, |s, w, c| open(s, Entry::Current, w, c));
                edit(t, EditOp::Look(LookSection::new(choice, None)));
                t.with_shell(save);
                drain(t);
                let own = choice.is_some();
                let current = t.backend.read_with(&t.cx, |b, _| {
                    let p = b
                        .presets
                        .users
                        .iter()
                        .find(|p| p.id == id)
                        .expect("live user");
                    assert_eq!(p.sections.contains_key("look"), own);
                    assert!(
                        b.presets.groups[GROUP]
                            .memory
                            .get(&id)
                            .is_none_or(|m| !m.contains_key("look"))
                    );
                    b.presets.journal_bytes().unwrap()
                });
                for bytes in [current, fs::read(paths::presets_state_path()).unwrap()] {
                    let data: Value = serde_json::from_slice(&bytes).unwrap();
                    assert_eq!(data["format"] == 6, own, "{data}");
                }
                let stored = load(t);
                let file = stored.users.iter().find(|p| p.id == id).unwrap();
                assert_eq!(file.sections.contains_key("look"), own);
            }
        },
    );
}

/// A factory preset must forget the departing appearance on either an explicit choice of
/// Common or a reset. Neither path should add a permanent empty v6 section to its journal.
#[test]
fn preset_look_ready_clear_and_reset_remove_the_previous_capture() {
    run(
        concat!(
            module_path!(),
            "::preset_look_ready_clear_and_reset_remove_the_previous_capture"
        ),
        |t| {
            let id = PresetId::builtin("arbitrage");
            let other = PresetId::builtin("scalping");
            t.choose(&id);
            for use_reset in [false, true] {
                act(t, |s, w, c| open(s, Entry::Current, w, c));
                edit(
                    t,
                    EditOp::Look(LookSection::new(Some(UiThemeMode::Graphite), Some(90))),
                );
                t.with_shell(save);
                let state = load(t);
                assert_eq!(
                    state.groups[GROUP].memory[&id]["look"],
                    json!({"theme":"graphite","scale":90})
                );
                t.choose(&other);
                visible(t, t.window, UiThemeMode::Light, 1.);
                t.choose(&id);
                visible(t, t.window, UiThemeMode::Graphite, 0.9);
                act(t, |s, w, c| open(s, Entry::Current, w, c));
                if use_reset {
                    act(t, reset);
                } else {
                    edit(t, EditOp::Look(LookSection::default()));
                }
                t.with_shell(save);
                let state = load(t);
                assert!(
                    state.groups[GROUP]
                        .memory
                        .get(&id)
                        .is_none_or(|m| !m.contains_key("look"))
                );
                t.choose(&other);
                t.choose(&id);
                visible(t, t.window, UiThemeMode::Light, 1.);
            }
        },
    );
}

/// Restoring an omitted appearance must clear the badge and Reset immediately, including on redo.
#[test]
fn omitted_look_reset_clears_the_badge_before_done() {
    run(
        concat!(
            module_path!(),
            "::omitted_look_reset_clears_the_badge_before_done"
        ),
        |t| {
            t.choose(&PresetId::builtin("arbitrage"));
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::Look(LookSection::new(None, Some(125))));
            t.with_shell(save);
            drain(t);
            let editor = act(t, |s, w, c| {
                open(s, Entry::Current, w, c);
                s.editing.clone().unwrap()
            });
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            let check = |v: &mut VisualTestContext, expected| {
                v.simulate_frame();
                assert_eq!(v.debug_bounds("editor-reset").is_some(), expected);
                assert_eq!(v.debug_bounds("editor-chip").is_some(), expected);
            };
            check(&mut v, true);
            act(t, reset);
            check(&mut v, false);
            editor.update(&mut t.cx, Editor::undo);
            t.settle();
            check(&mut v, true);
            editor.update(&mut t.cx, Editor::redo);
            t.settle();
            check(&mut v, false);
            act(t, cancel);
        },
    );
}

/// The live tab lent to the editor retains the arrival time and recolours its overlays,
/// even for a backend notification delivered with no ambient window.
#[test]
fn preset_look_borrowed_chart_marks_and_held_frame_follow_the_draft() {
    run(
        concat!(
            module_path!(),
            "::preset_look_borrowed_chart_marks_and_held_frame_follow_the_draft"
        ),
        |t| {
            copies::choose(
                t,
                PresetMode::Manual,
                &copies::row(&["ChartTabs", "Orders"]),
                BlocksSection::default(),
            );
            t.backend.update(&mut t.cx, |b, _| {
                crate::panels::ChartPanel::seed_test_marks(b)
            });
            let chart = act(t, |s, _, c| {
                let tabs = s.backend.read(c).preset_charts[GROUP]
                    .upgrade()
                    .expect("mounted charts");
                tabs.update(c, |tabs, cx| tabs.held_example(cx))
            });
            t.with_shell(|_, window, cx| chart.update(cx, |p, c| p.prepare_test_marks(window, c)));
            let (stamp, accent) =
                chart.read_with(&t.cx, |p, _| p.held_arrival().expect("live frame"));
            assert_eq!(
                accent,
                crate::chartdx::types::accent_rgb4(MoonPalette::LIGHT.accent)
            );
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            take_sent_core_commands();
            for mode in [Some(UiThemeMode::Obsidian), None] {
                edit(t, EditOp::Look(LookSection::new(mode, None)));
                t.backend.update(&mut t.cx, |_, c| c.notify());
                t.settle();
                let palette = if mode.is_some() {
                    MoonPalette::OBSIDIAN
                } else {
                    MoonPalette::LIGHT
                };
                chart.read_with(&t.cx, |p, _| {
                    assert_eq!(
                        p.held_arrival(),
                        Some((stamp, crate::chartdx::types::accent_rgb4(palette.accent)))
                    );
                    p.expect_test_marks(palette);
                });
            }
            assert!(take_sent_core_commands().is_empty());
        },
    );
}

/// Draw a real Bars book with no subsequent market traffic and two distinct colour tables.
fn idle_bars(t: &mut Terminal) -> Entity<crate::panels::ExchangeBooksPanel> {
    t.backend.update(&mut t.cx, |b, _| {
        b.config.ui_theme_mode = UiThemeMode::Light;
        b.config.theme.light.bg = [220; 3];
        b.config.theme.obsidian.bg = [13, 14, 15];
    });
    let mut tree = copies::row(&["ChartTabs", "ExchangeBooks"]);
    tree.exchange_books = Some(moon_core::config::BookKind::Bars);
    copies::choose(t, PresetMode::Manual, &tree, BlocksSection::default());
    let panel = copies::books(t).pop().expect("live depth plot");
    t.settle();
    panel
}

/// A Settings preview may change only the chart table, leaving app chrome untouched.
/// A quiet book must request one new frame without waiting for a price or a forced draw.
#[test]
fn preset_look_quiet_bars_notify_once_when_settings_change() {
    run(
        concat!(
            module_path!(),
            "::preset_look_quiet_bars_notify_once_when_settings_change"
        ),
        |t| {
            let panel = idle_bars(t);
            let poll = |t: &mut Terminal| panel.update(&mut t.cx, |p, c| p.poll_depth_color(c));
            assert_eq!(poll(t), [220; 3]);
            let count = std::rc::Rc::new(std::cell::Cell::new(0));
            let seen = count.clone();
            let _watch =
                t.cx.update(|c| c.observe(&panel, move |_, _| seen.set(seen.get() + 1)));
            for preview in [true, false] {
                t.backend.update(&mut t.cx, |b, _| {
                    b.preview = preview.then(|| {
                        let mut settings = b.config.clone();
                        settings.theme.light.bg = [34, 56, 78];
                        settings
                    });
                });
                count.set(0);
                let _ = poll(t);
                assert_eq!(count.get(), 1, "quiet colour change needs a frame");
                let _ = poll(t);
                assert_eq!(
                    count.get(),
                    1,
                    "a second tick must not request another frame"
                );
                t.settle();
                assert_eq!(poll(t), if preview { [34, 56, 78] } else { [220; 3] });
            }
        },
    );
}

/// A quiet depth plot drawn in the scene keeps its draft colours across ticks, without
/// waking the dock or the chooser to replace them with the committed palette.
#[test]
fn preset_look_idle_bars_poll_does_not_notify_or_replace_the_scene_colours() {
    use crate::panels::ExchangeBooksPanel;
    use std::{cell::OnceCell, rc::Rc};

    run(
        concat!(
            module_path!(),
            "::preset_look_idle_bars_poll_does_not_notify_or_replace_the_scene_colours"
        ),
        |t| {
            let live = idle_bars(t);
            // Even an unchanged book needs its own reader for the scene's neighbouring chart.
            let preview = Rc::new(OnceCell::new());
            let created = preview.clone();
            let _mounted = t.cx.update(|app| {
                app.observe_new::<ExchangeBooksPanel>(move |_, _, cx| {
                    assert!(
                        created.set(cx.weak_entity()).is_ok(),
                        "duplicate scene book"
                    );
                })
            });
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(
                t,
                EditOp::Look(LookSection::new(Some(UiThemeMode::Obsidian), None)),
            );
            let panel = preview.get().and_then(|p| p.upgrade()).expect("scene book");
            assert_ne!(panel.entity_id(), live.entity_id());
            assert_eq!(
                live.update(&mut t.cx, |p, c| p.poll_depth_color(c)),
                [220; 3]
            );
            let poll = |t: &mut Terminal| panel.update(&mut t.cx, |p, c| p.poll_depth_color(c));
            let _ = poll(t);
            t.settle();
            // The first measured scene can resize the grid. Drain its signature
            // before counting notifications from subsequent unchanged samples.
            assert_eq!(poll(t), [13, 14, 15]);
            let count = std::rc::Rc::new(std::cell::Cell::new(0));
            let seen = count.clone();
            let _watch =
                t.cx.update(|c| c.observe(&panel, move |_, _| seen.set(seen.get() + 1)));
            let colour = poll(t);
            assert_eq!(poll(t), colour);
            assert_eq!(count.get(), 0, "unchanged poll woke the panel");
            assert_eq!(colour, [13, 14, 15]);
            act(t, cancel);
            assert_eq!(
                live.update(&mut t.cx, |p, c| p.poll_depth_color(c)),
                [220; 3]
            );
        },
    );
}

/// A profile edit applies only after the writer acknowledges it. Re-entering AUTO joins it again.
#[test]
fn preset_look_auto_peers_switch_and_restart() {
    run_with_groups(
        concat!(
            module_path!(),
            "::preset_look_auto_peers_switch_and_restart"
        ),
        true,
        |t| {
            t.open_peer(PEER, SIZE);
            let peer = t.peer.as_ref().unwrap().1;
            let flip = |t: &mut Terminal, group: &str, mode| {
                t.backend.update(&mut t.cx, |b, c| {
                    assert!(b.set_workspace_mode(group, mode, c))
                });
                t.settle();
            };
            flip(t, GROUP, WorkspaceMode::AutoTrading);
            flip(t, PEER, WorkspaceMode::AutoTrading);
            let source = copies::choose(
                t,
                PresetMode::Auto,
                &copies::row(&["Orders", "Log"]),
                BlocksSection::default(),
            );
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            take_sent_core_commands();
            edit(
                t,
                EditOp::Look(LookSection::new(Some(UiThemeMode::Obsidian), Some(125))),
            );
            visible(t, t.window, UiThemeMode::Obsidian, 1.25);
            visible(t, peer, UiThemeMode::Light, 1.);
            assert!(take_sent_core_commands().is_empty());
            t.with_shell(|s, w, c| save_as(s, "Other".into(), w, c));
            let saved = load(t);
            let copy = saved.active_auto.clone();
            assert_ne!(copy, source);
            assert_eq!(
                saved.users.iter().find(|p| p.id == copy).unwrap().sections["auto_look"],
                json!({"theme":"obsidian","scale":125})
            );
            visible(t, peer, UiThemeMode::Obsidian, 1.25);
            flip(t, PEER, WorkspaceMode::Classic);
            visible(t, peer, UiThemeMode::Light, 1.);
            flip(t, PEER, WorkspaceMode::AutoTrading);
            visible(t, peer, UiThemeMode::Obsidian, 1.25);
            t.choose(&source);
            visible(t, t.window, UiThemeMode::Light, 1.);
            visible(t, peer, UiThemeMode::Light, 1.);
            t.choose(&copy);
            visible(t, t.window, UiThemeMode::Obsidian, 1.25);
            visible(t, peer, UiThemeMode::Obsidian, 1.25);
            restart(saved, WorkspaceMode::AutoTrading, 1.25);
        },
    );
}
