//! Owner order, authority transfer and group-local changes with two real GPUI Shells.

use super::*;
use moon_core::config::presets::sections::blocks::{BlockSettings, CoreRef};

/// Link the extra chart to the owner rather than a hard-coded core in the file.
pub(super) fn both(t: &mut Terminal, mode: PresetMode) -> (PresetId, AnyWindowHandle) {
    t.open_peer(PEER, [1450., 800.]);
    t.backend.update(&mut t.cx, |b, c| {
        for (group, core) in [(GROUP, 1), (PEER, 11)] {
            if mode == PresetMode::Auto {
                b.set_workspace_mode(group, WorkspaceMode::AutoTrading, c);
                assert!(b.select_auto_workspace_core(group, Some(core), c));
            } else {
                b.set_active_trade_core(group, core);
            }
        }
        c.notify();
    });
    t.settle();
    let mut blocks = copies::charts(mode);
    blocks.entries.remove(FIRST);
    let Some(BlockSettings::Chart(chart)) = &mut blocks.entries.get_mut(OTHER).unwrap().settings
    else {
        unreachable!()
    };
    chart.tabs[0].core = CoreRef::Active;
    let id = save(
        t,
        mode,
        &["Orders"],
        blocks,
        Some(vec![separate(1, &[OTHER])]),
    );
    t.choose(&id);
    let first = secondary(t);
    assert_eq!(first.len(), 1);
    if mode == PresetMode::Manual {
        let (shell, peer) = t.peer.clone().unwrap();
        peer.update(&mut t.cx, |_, w, app| {
            assert!(shell.update(app, |s, c| s.switch_preset(mode, &id, w, c)));
        })
        .unwrap();
        t.settle();
    }
    assert_eq!(secondary(t), first);
    take_sent_core_commands();
    press(t, first[0], BINDING, false);
    accepted(1, "XBETAUSDT");
    (id, first[0])
}

/// An already queued click on the old host cannot reach either core after the handoff.
fn handed_off(t: &mut Terminal, first: AnyWindowHandle) {
    let second = secondary(t);
    assert_eq!(second.len(), 1);
    assert_ne!(second[0], first);
    assert!(first.update(&mut t.cx, |_, _, _| ()).is_err());
    take_sent_core_commands();
    press(t, second[0], BINDING, false);
    accepted(11, "XBETAUSDT");
}

/// The first MANUAL owner leaves but keeps its own Shell.
#[test]
fn one_set_changes_owner_on_a_manual_switch() {
    run(
        concat!(module_path!(), "::one_set_changes_owner_on_a_manual_switch"),
        |t| {
            let before = t
                .backend
                .read_with(&t.cx, |b, _| b.presets.active(GROUP, PresetMode::Manual));
            let (_, first) = both(t, PresetMode::Manual);
            t.choose(&before);
            handed_off(t, first);
        },
    );
}

/// Close the owner through the production registry and continue from the surviving Shell.
fn close_owner(t: &mut Terminal) {
    let old = t.window;
    let (shell, window) = t.peer.take().unwrap();
    t.shell = shell;
    t.window = window;
    t.backend.update(&mut t.cx, |b, c| {
        assert_eq!(
            b.close_group_window(old.window_id(), c),
            Some((GROUP.to_owned(), false))
        );
    });
    old.update(&mut t.cx, |_, w, _| w.remove_window()).unwrap();
    t.settle();
}

/// Scope comes from the current AUTO owner, including after a native close.
#[test]
fn auto_uses_the_surviving_terminal_scope() {
    run(
        concat!(module_path!(), "::auto_uses_the_surviving_terminal_scope"),
        |t| {
            let (_, first) = both(t, PresetMode::Auto);
            close_owner(t);
            handed_off(t, first);
        },
    );
}

/// Turning a window off on one terminal must not disable the next owner's window.
#[test]
fn a_deliberate_close_is_local_until_reset() {
    run(
        concat!(module_path!(), "::a_deliberate_close_is_local_until_reset"),
        |t| {
            let (id, first) = both(t, PresetMode::Manual);
            assert!(VisualTestContext::from_window(first, &t.cx).simulate_close());
            first
                .update(&mut t.cx, |_, w, _| w.remove_window())
                .unwrap();
            t.settle();
            assert!(secondary(t).is_empty());
            t.backend.read_with(&t.cx, |b, _| {
                let mode = PresetMode::Manual;
                let stored = |group| {
                    let sections = b
                        .presets
                        .resolved(group, &id, |p| crate::shell::presets::factory(mode, p));
                    moon_core::config::presets::sections::windows::effective(&sections, mode)
                        .unwrap()
                        .unwrap()
                        .windows[0]
                        .enabled
                };
                assert!(!stored(GROUP));
                assert!(stored(PEER));
            });
            assert!(t.act(|s, w, c| s.reset_preset(PresetMode::Manual, &id, w, c)));
            let replacement = secondary(t)[0];
            close_owner(t);
            handed_off(t, replacement);
        },
    );
}

/// A terminal that went to AUTO is a new arrival when it later resumes its MANUAL preset.
#[test]
fn returning_from_auto_keeps_the_surviving_manual_owner() {
    run(
        concat!(
            module_path!(),
            "::returning_from_auto_keeps_the_surviving_manual_owner"
        ),
        |t| {
            let (_, first) = both(t, PresetMode::Manual);
            t.backend.update(&mut t.cx, |b, c| {
                assert!(b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, c));
            });
            t.settle();
            handed_off(t, first);
            let remaining = secondary(t);
            t.backend.update(&mut t.cx, |b, c| {
                assert!(b.set_workspace_mode(GROUP, WorkspaceMode::Classic, c));
            });
            t.settle();
            assert_eq!(secondary(t), remaining);
            take_sent_core_commands();
            press(t, remaining[0], BINDING, false);
            accepted(11, "XBETAUSDT");
        },
    );
}

/// Observe MoonUI's own detach request, before any backend veto can silently discard it.
#[test]
fn only_the_current_auto_owner_offers_a_detach_gesture() {
    use gpui::{MouseButton, MouseDownEvent, MouseUpEvent};
    use std::{cell::Cell, rc::Rc};
    run(
        concat!(
            module_path!(),
            "::only_the_current_auto_owner_offers_a_detach_gesture"
        ),
        |t| {
            let _ = both(t, PresetMode::Auto);
            let (shell, peer) = t.peer.clone().unwrap();
            let requests = Rc::new(Cell::new(0));
            let seen = requests.clone();
            peer.update(&mut t.cx, |_, w, c| {
                let dock = shell.read(c).dock.clone();
                w.subscribe(&dock, c, move |_, event: &moon_ui::DockEvent, _, _| {
                    if matches!(event, moon_ui::DockEvent::DetachRequested { .. }) {
                        seen.set(seen.get() + 1);
                    }
                })
                .detach();
            })
            .unwrap();
            let double = |t: &mut Terminal| {
                let mut view = VisualTestContext::from_window(peer.into(), &t.cx);
                view.update(|w, _| w.refresh());
                view.simulate_frame();
                let at = view
                    .debug_bounds("group-dock:center:tab-host:0")
                    .expect("Orders tab")
                    .center();
                view.simulate_event(MouseDownEvent {
                    button: MouseButton::Left,
                    position: at,
                    click_count: 2,
                    ..Default::default()
                });
                view.simulate_event(MouseUpEvent {
                    button: MouseButton::Left,
                    position: at,
                    click_count: 2,
                    ..Default::default()
                });
                t.settle();
            };
            double(t);
            assert_eq!(requests.get(), 0);
            close_owner(t);
            double(t);
            assert_eq!(requests.get(), 1);
        },
    );
}
