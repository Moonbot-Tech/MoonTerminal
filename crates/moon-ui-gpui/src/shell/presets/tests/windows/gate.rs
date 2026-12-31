//! Pointer and key capture at both ends of a physical owner handoff.

use super::*;
use crate::shell::editor::gate as input;
use gpui::{Modifiers, MouseButton, MouseDownEvent, point, px};

/// Drive the same entry and exit as a shell editor with no active text field.
pub(super) fn editing(t: &mut Terminal, root: AnyWindowHandle, start: bool) {
    root.update(&mut t.cx, |_, w, c| {
        if start {
            input::begin(&t.backend, w, c, None)
        } else {
            input::end(&t.backend, w, c)
        }
    })
    .unwrap();
    t.settle();
}

/// An editor owns its whole desktop. Reject an already armed hold, a late pointer control,
/// a key and the native close, then require a fresh pointer hit and a fresh key.
#[test]
fn owner_edit_shields_each_child_until_a_new_press() {
    run(
        concat!(
            module_path!(),
            "::owner_edit_shields_each_child_until_a_new_press"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let id = save(
                t,
                mode,
                &[FIRST],
                copies::charts(mode),
                Some(vec![separate(1, &[OTHER]), separate(2, &["Orders"])]),
            );
            t.choose(&id);
            let children = secondary(t);
            assert_eq!(children.len(), 2);
            let mut chart = None;
            for &child in &children {
                let mut view = VisualTestContext::from_window(child, &t.cx);
                view.update(|w, _| w.refresh());
                view.simulate_frame();
                if t.backend.read_with(&t.cx, |b, c| {
                    crate::chart_tabs::active::active_chart(b, child.window_id(), c).is_some()
                }) {
                    chart = Some(child);
                }
            }
            let chart = chart.expect("visible chart");
            take_sent_core_commands();
            press(t, chart, BINDING, false);
            accepted(2, "XBETAUSDT");
            t.backend.update(&mut t.cx, |b, _| {
                b.cancel_hold.press(
                    Some(crate::hotkeys::cancel_hold::HoldKey::Tab),
                    chart,
                    false,
                    std::time::Instant::now(),
                );
            });
            let owner = t.window.into();
            editing(t, owner, true);
            t.backend.read_with(&t.cx, |b, _| {
                assert!(b.cancel_hold.armed_window().is_none());
                assert!(children.iter().all(|w| input::is_edited(b, *w)));
            });
            let at = point(px(230.), px(190.));
            for &child in &children {
                let mut view = VisualTestContext::from_window(child, &t.cx);
                view.update(|w, _| w.refresh());
                view.simulate_frame();
                assert!(!view.simulate_close());
                view.update(|w, c| {
                    let sent = w.dispatch_event(
                        PlatformInput::MouseDown(MouseDownEvent {
                            position: at,
                            button: MouseButton::Left,
                            click_count: 1,
                            ..Default::default()
                        }),
                        c,
                    );
                    assert!(sent.default_prevented && !sent.propagate);
                });
                press(t, child, BINDING, false);
            }
            let mut view = VisualTestContext::from_window(chart, &t.cx);
            view.simulate_mouse_move(at, None, Modifiers::none());
            chart
                .update(&mut t.cx, |_, w, c| {
                    assert!(crate::hotkeys::dispatch_from_chart(
                        crate::hotkeys::HotkeyAction::CancelBuy,
                        None,
                        &t.backend,
                        w,
                        c
                    ));
                })
                .unwrap();
            editing(t, owner, false);
            press(t, chart, BINDING, true);
            assert!(take_sent_core_commands().is_empty());
            view.simulate_mouse_move(point(px(4.), px(24.)), None, Modifiers::none());
            press(t, chart, BINDING, false);
            accepted(2, "XBETAUSDT");
        },
    );
}

/// Editing a waiting terminal leaves the old owner's child alone, then locks its replacement.
#[test]
fn inherited_windows_join_an_edit_that_is_already_open() {
    run(
        concat!(
            module_path!(),
            "::inherited_windows_join_an_edit_that_is_already_open"
        ),
        |t| {
            let before = t
                .backend
                .read_with(&t.cx, |b, _| b.presets.active(GROUP, PresetMode::Manual));
            let (_, first) = owners::both(t, PresetMode::Manual);
            let peer = t.peer.as_ref().unwrap().1.into();
            editing(t, peer, true);
            press(t, first, BINDING, false);
            accepted(1, "XBETAUSDT");
            t.choose(&before);
            let child = secondary(t);
            assert_eq!(child.len(), 1);
            assert_ne!(child[0], first);
            take_sent_core_commands();
            press(t, child[0], BINDING, false);
            assert!(take_sent_core_commands().is_empty());
            assert!(!VisualTestContext::from_window(child[0], &t.cx).simulate_close());
            editing(t, peer, false);
            press(t, child[0], BINDING, false);
            accepted(11, "XBETAUSDT");
        },
    );
}
