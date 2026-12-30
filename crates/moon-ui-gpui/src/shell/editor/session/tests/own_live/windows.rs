//! Cross-window placements through the real editor, native docks and the owning Shell.

use super::*;
use crate::{panels::tile::tests::take_samples, shell::presets::tests::windows::separate};
use gpui::WindowHandle;
use moon_core::config::{
    UiThemeMode,
    presets::{
        WindowsSection,
        edit::WindowOp,
        sections::{look::LookSection, windows::DockId},
    },
};
use moon_ui::Root;

const SECONDARY: KeySlot = KeySlot::OrderSize(4);
const PRIMARY: KeySlot = KeySlot::OrderSize(2);

/// Give the main window and a floating placement different size keys. A separate
/// tile supplies a clock that must survive a simple edit and stop at retirement.
fn desktop(t: &mut Terminal) -> (String, LibraryId) {
    t.backend.update(&mut t.cx, |b, _| {
        if !b.config.groups.iter().any(|g| g.name == GROUP) {
            b.config.groups.push(GroupConfig::new(GROUP));
        }
        b.set_order_size_sel(GROUP, 0);
    });
    act(t, |s, w, c| open(s, Entry::New { empty: true }, w, c));
    edit(t, EditOp::Add(BlockKind::Button));
    configure(t, "Button", ButtonAction::Key(PRIMARY));
    let mut first = separate(510, &[]);
    first.rect.w = 620;
    first.rect.h = 410;
    let second = separate(520, &[]);
    let (a, b) = (first.id, second.id);
    act(t, |s, _, c| {
        s.editing.as_ref().unwrap().update(c, |e, c| {
            e.record
                .draft
                .apply_window(
                    WindowOp::Enable {
                        windows: WindowsSection {
                            main: None,
                            windows: vec![first, second],
                        },
                        blocks: BlocksSection::default(),
                    },
                    e.area.gap,
                    1.,
                )
                .unwrap();
            e.changed(c);
        })
    });
    // The following frame reselects the main surface if the floating scene
    // is not open. Keep selection and the edit in one command, as a drop does.
    let place = |t: &mut Terminal, id, kind| {
        act(t, |s, _, c| {
            s.editing.as_ref().unwrap().update(c, |e, c| {
                e.record.draft.open_window(DockId::Window(id)).unwrap();
                let landing = e.apply(EditOp::Add(kind), c).unwrap();
                assert_eq!(
                    e.record.draft.active_dock().panel_names(),
                    [landing.name.as_str()]
                );
                landing.name
            })
        })
    };
    let name = place(t, a, BlockKind::Button);
    let link = configure(t, &name, ButtonAction::Key(SECONDARY));
    assert_eq!(place(t, b, BlockKind::Tile), "Tile");
    edit(
        t,
        EditOp::Look(LookSection::new(Some(UiThemeMode::Obsidian), Some(150))),
    );
    type_name(t, "Satellite");
    act(t, save);
    drain(t);
    assert!(t.with_shell(|s, _, _| s.editing.is_none()));
    (name, link)
}

/// Resolve the real host, independently of platform allocation order.
fn host(t: &Terminal, name: &str) -> WindowHandle<Root> {
    t.backend.read_with(&t.cx, |b, _| {
        let id = b
            .preset_windows
            .panel_window(GROUP, name)
            .expect("secondary panel");
        b.preset_windows.live[&id].handle
    })
}

/// Click the button at the actual scale and check the owner's selected size.
fn press(t: &mut Terminal, name: &str, want: usize) {
    let handle = host(t, name);
    let mut view = VisualTestContext::from_window(handle.into(), &t.cx);
    // Terminal::settle drives only the primary and peer windows.
    view.update(|w, c| {
        w.refresh();
        let _ = w.draw(c);
    });
    view.simulate_frame();
    t.backend.read_with(&t.cx, |b, c| {
        let host = &b.preset_windows.live[&handle.window_id()];
        assert_eq!(host.item.window.dock.panel_names(), [name]);
        assert_eq!(
            crate::window::preset_window::tests::active_button(handle, name, c),
            want == 4
        );
    });
    // The sole block fills this dock. The inner face changes its selector
    // when pressed, disabled or rendered inside the editing shield.
    let at = view
        .debug_bounds("preset-window-dock")
        .expect("visible dock")
        .center();
    let zoom = view.update(|w, _| w.content_zoom());
    let at = at.map(|x| x * zoom);
    view.simulate_mouse_move(at, None, Modifiers::none());
    view.simulate_click(at, Modifiers::none());
    t.settle();
    t.backend.read_with(&t.cx, |b, _| {
        let trade = &b
            .config
            .groups
            .iter()
            .find(|g| g.name == GROUP)
            .unwrap()
            .trade;
        assert_eq!(trade.order_size_sel, want);
    });
}

/// A real pointer can select the secondary button only while its owner accepts commands.
#[test]
fn window_buttons_keep_the_owner_slots_and_lock_during_edit() {
    run(
        concat!(
            module_path!(),
            "::window_buttons_keep_the_owner_slots_and_lock_during_edit"
        ),
        |t| {
            let (name, _) = desktop(t);
            assert_eq!(slots(t), [PRIMARY, SECONDARY].into());
            press(t, &name, 4);
            t.backend.update(&mut t.cx, |b, c| {
                b.set_order_size_sel(GROUP, 2);
                c.notify();
            });
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            press(t, &name, 2);
            assert_eq!(slots(t), [PRIMARY, SECONDARY].into());
            act(t, cancel);
            press(t, &name, 4);
            let id = host(t, &name);
            assert!(VisualTestContext::from_window(id.into(), &t.cx).simulate_close());
            id.update(&mut t.cx, |_, w, _| w.remove_window()).unwrap();
            t.settle();
            assert_eq!(slots(t), [PRIMARY].into());
        },
    );
}

/// The editor paints a draft projection. The live child remains locked at its
/// old scale until Done, even when the owner previews a different choice.
#[test]
fn window_projections_inherit_the_draft_but_the_live_host_follows_done() {
    use super::super::look::visible;
    run(
        concat!(
            module_path!(),
            "::window_projections_inherit_the_draft_but_the_live_host_follows_done"
        ),
        |t| {
            let (name, _) = desktop(t);
            let child = host(t, &name);
            visible(t, child, UiThemeMode::Obsidian, 1.5);
            visible(t, host(t, "Tile"), UiThemeMode::Obsidian, 1.5);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            let mut view = VisualTestContext::from_window(t.window.into(), &t.cx);
            for id in ["moon-tab:1", "editor-win-open-1"] {
                let center = view
                    .debug_bounds(id)
                    .unwrap_or_else(|| panic!("missing {id}"))
                    .center();
                let zoom = view.update(|w, _| w.content_zoom());
                let at = center.map(|p| p * zoom);
                view.simulate_mouse_move(at, None, Modifiers::none());
                view.simulate_click(at, Modifiers::none());
                view.simulate_frame();
                t.settle();
            }
            let projection = |view: &mut VisualTestContext, zoom: f32| {
                view.simulate_frame();
                let body = view
                    .debug_bounds("editor-float-body")
                    .expect("visible secondary preview");
                assert!(
                    ((body.size.width.as_f32() + 2.) * zoom - 620.).abs() < 2.,
                    "{body:?} at {zoom}"
                );
                assert!(
                    ((body.size.height.as_f32() + 36.) * zoom - 410.).abs() < 2.,
                    "{body:?} at {zoom}"
                );
            };
            projection(&mut view, 1.5);
            edit(
                t,
                EditOp::Look(LookSection::new(Some(UiThemeMode::Light), Some(125))),
            );
            visible(t, t.window, UiThemeMode::Light, 1.25);
            projection(&mut view, 1.25);
            visible(t, child, UiThemeMode::Obsidian, 1.5);
            act(t, |s, _, c| {
                s.editing.as_ref().unwrap().update(c, |e, c| e.undo(c))
            });
            visible(t, t.window, UiThemeMode::Obsidian, 1.5);
            projection(&mut view, 1.5);
            act(t, |s, _, c| {
                s.editing.as_ref().unwrap().update(c, |e, c| e.redo(c))
            });
            act(t, save);
            drain(t);
            assert_eq!(host(t, &name).window_id(), child.window_id());
            visible(t, child, UiThemeMode::Light, 1.25);
            visible(t, host(t, "Tile"), UiThemeMode::Light, 1.25);
        },
    );
}

/// Keep the old native window alive behind a guard. A repaint or clock tick
/// after publication must not sample a block that no longer has a home.
#[test]
fn a_retiring_desk_stops_sampling_its_visible_tile_immediately() {
    run_with_groups(
        concat!(
            module_path!(),
            "::a_retiring_desk_stops_sampling_its_visible_tile_immediately"
        ),
        true,
        |t| {
            t.open_peer(PEER, SIZE);
            let home = copies::choose(
                t,
                PresetMode::Manual,
                &copies::row(&["Orders"]),
                Default::default(),
            );
            desktop(t);
            let child = host(t, "Tile");
            let id = child.window_id();
            let tick = |t: &mut Terminal| {
                t.cx.executor()
                    .advance_clock(std::time::Duration::from_millis(1100));
                t.settle();
                take_samples(id)
            };
            let _ = take_samples(id);
            assert!(tick(t) > 0);
            let guard = t
                .backend
                .update(&mut t.cx, |b, _| b.preset_guards.hold(Some(PEER.into())));
            t.choose(&home);
            t.backend.read_with(&t.cx, |b, _| {
                assert!(crate::window::preset_window::retired(b, child.into()));
                assert!(b.preset_windows.live.contains_key(&id));
            });
            let _ = take_samples(id);
            assert_eq!(tick(t), 0);
            drop(guard);
            t.cx.executor()
                .advance_clock(std::time::Duration::from_millis(110));
            t.settle();
        },
    );
}

/// Delete a genuinely linked entry, undo and redo in the editor, then restore
/// the committed change from the same notice a trader would use.
#[test]
fn deleting_a_link_in_a_window_can_be_undone_before_and_after_done() {
    run(
        concat!(
            module_path!(),
            "::deleting_a_link_in_a_window_can_be_undone_before_and_after_done"
        ),
        |t| {
            let (name, key) = desktop(t);
            // A shared definition is the condition for the post-save Undo notice.
            // The second preset has no windows and must keep its own placement.
            let other = t.backend.update(&mut t.cx, |b, _| {
                let linked = b5_preset(&b.presets.library, key, PresetMode::Manual, "Linked", 2);
                let id = b
                    .presets
                    .add_user(&paths::user_presets_dir(), linked, &[], false)
                    .unwrap();
                assert_eq!(b.presets.library_uses(key, None), 2);
                id
            });
            let before = host(t, &name);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            act(t, |s, _, c| {
                s.editing.as_ref().unwrap().update(c, |e, c| {
                    let present = |d: &Draft| d.view().panel_names().contains(&name);
                    e.delete_own(key, c);
                    assert!(!present(&e.record.draft));
                    e.undo(c);
                    assert!(present(&e.record.draft));
                    e.redo(c);
                    assert!(!present(&e.record.draft));
                })
            });
            assert_eq!(before.window_id(), host(t, &name).window_id());
            act(t, save);
            drain(t);
            assert!(Library::load(&paths::blocks_path()).get(key).is_none());
            assert!(
                t.backend
                    .read_with(&t.cx, |b, _| b.presets.library.get(key).is_none())
            );
            assert_eq!(slots(t), [PRIMARY].into());
            assert!(t.backend.read_with(&t.cx, |b, _| {
                b.preset_windows.panel_window(GROUP, &name).is_none()
            }));
            act(t, |s, w, c| {
                assert!(s.picker.notices.undo.is_some());
                s.undo_picker(w, c)
            });
            drain(t);
            assert!(Library::load(&paths::blocks_path()).get(key).is_some());
            assert!(
                t.backend
                    .read_with(&t.cx, |b, _| b.presets.library.get(key).is_some())
            );
            assert_eq!(slots(t), [PRIMARY, SECONDARY].into());
            press(t, &name, 4);
            t.choose(&other);
            assert_eq!(slots(t), [SECONDARY].into());
        },
    );
}
