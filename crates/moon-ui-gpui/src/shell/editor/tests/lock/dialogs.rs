//! Open and dismiss the real command surfaces, including their free-standing Root layers.

use gpui::{Modifiers, point, px, size};

use super::*;

/// A dialog moves during its opening animation. Dispatch both halves of a real
/// click in the same measured frame so that the button cannot slide away mid-press.
fn click_answer(view: &mut VisualTestContext, action: &'static str) {
    use gpui::{MouseButton, MouseDownEvent, MouseUpEvent};
    let target = view.debug_bounds(action).expect("dialog answer");
    view.simulate_mouse_move(target.center(), None, Modifiers::none());
    let target = view.debug_bounds(action).expect("hovered answer");
    let position = target.center();
    let modifiers = Modifiers::none();
    let button = MouseButton::Left;
    view.update(|window, cx| {
        let press = window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                position,
                button,
                modifiers,
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        assert!(press.default_prevented, "missed {action} at {target:?}");
        window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                position,
                button,
                modifiers,
                click_count: 1,
            }),
            cx,
        );
    });
}

/// Escape and both answers of each prompt must not select the block under the dialog.
#[test]
fn program_questions_take_input_above_the_editor() {
    use crate::{shell::editor::session, window::quit_confirm};
    run(
        concat!(
            module_path!(),
            "::program_questions_take_input_above_the_editor"
        ),
        false,
        |t| {
            let own = t.window;
            t.backend.update(&mut t.cx, |b, _| {
                b.config.confirm_quit = true;
                b.persist_allowed = true;
            });
            let mut view = visual(t, own);
            view.update(|w, cx| {
                quit_confirm::install(w, t.backend.clone(), cx);
                t.shell
                    .update(cx, |s, cx| session::open(s, session::Entry::Current, w, cx));
            });
            t.settle();
            let editor = t
                .shell
                .read_with(&t.cx, |s, _| s.editing.clone().expect("editing"));
            let count = |t: &Terminal| {
                own.read_with(&t.cx, |r, _| r.active_dialog_count())
                    .unwrap()
            };
            view.update(|w, cx| quit_confirm::warn_move(w, cx, |_, _| panic!("unconfirmed move")));
            t.settle();
            assert_eq!(count(t), 1);
            assert!(key(t, own, "escape", false));
            t.settle();
            assert_eq!(count(t), 0);
            let moves = std::rc::Rc::new(std::cell::Cell::new(0));
            for (action, calls) in [("settings-confirm-0", 0), ("settings-confirm-1", 1)] {
                let accepted = moves.clone();
                view.update(|w, cx| {
                    quit_confirm::warn_move(w, cx, move |_, _| {
                        accepted.set(accepted.get() + 1);
                    })
                });
                t.settle();
                assert_eq!(count(t), 1);
                click_answer(&mut view, action);
                t.settle();
                assert_eq!(count(t), 0, "{action}");
                assert_eq!(moves.get(), calls, "{action}");
                assert!(editor.read_with(&t.cx, |e, _| e.selected.is_none()));
                assert!(t.shell.read_with(&t.cx, |s, _| s.editing.is_some()));
                assert!(take_sent_core_commands().is_empty());
            }
            for quit in [false, true] {
                view.update(|w, cx| w.request_close(cx));
                t.settle();
                assert_eq!(count(t), 1);
                let stay = view.debug_bounds("quit-confirm-stay").unwrap();
                let close = view.debug_bounds("quit-confirm-quit").unwrap();
                assert!(stay.right() < close.left(), "overlapping quit actions");
                click_answer(
                    &mut view,
                    if quit {
                        "quit-confirm-quit"
                    } else {
                        "quit-confirm-stay"
                    },
                );
                t.cx.run_until_parked();
                assert!(editor.read_with(&t.cx, |e, _| e.selected.is_none()));
                if !quit {
                    assert_eq!(count(t), 0);
                    assert!(t.shell.read_with(&t.cx, |s, _| s.editing.is_some()));
                }
            }
            assert!(own.read_with(&t.cx, |_, _| ()).is_err());
            assert!(take_sent_core_commands().is_empty());
            t.backend
                .update(&mut t.cx, |b, _| b.finish_pending_persistence());
        },
    );
}

/// A new core cannot switch the mode under a MANUAL draft or lose its invitation.
#[test]
fn second_core_question_waits_for_editor_exit() {
    run(
        concat!(
            module_path!(),
            "::second_core_question_waits_for_editor_exit"
        ),
        false,
        |t| {
            let own = t.window;
            let count = |t: &Terminal| {
                own.read_with(&t.cx, |r, _| r.active_dialog_count())
                    .unwrap()
            };
            edit(t, own, true);
            t.backend.update(&mut t.cx, |b, cx| {
                let before = b.config.servers[..1].to_vec();
                b.offer_auto_for_second_core(&before, cx);
            });
            t.settle();
            assert_eq!(count(t), 0);
            edit(t, own, false);
            assert_eq!(count(t), 1);
            assert_eq!(
                t.backend.read_with(&t.cx, |b, _| b.workspace_mode(GROUP)),
                WorkspaceMode::Classic
            );
        },
    );
}

/// A narrow toolbar folds its launchers behind a Root-owned menu. That button
/// still opens the menu in the other narrowed window during the edit.
#[test]
fn narrow_toolbar_overflow_opens_only_on_the_peer() {
    run(
        concat!(
            module_path!(),
            "::narrow_toolbar_overflow_opens_only_on_the_peer"
        ),
        true,
        |t| {
            let own = t.window;
            let peer = t.peer.as_ref().unwrap().1;
            for handle in [own, peer] {
                t.cx.simulate_window_resize(
                    handle.into(),
                    size(
                        px(crate::window::group_window::GROUP_WINDOW_MIN_W),
                        px(900.),
                    ),
                );
            }
            t.settle();
            let mut view = visual(t, own);
            let mut other = visual(t, peer);
            edit(t, own, true);
            let area = view.debug_bounds("folded-launchers").unwrap();
            inert(t, |_| {
                pointer::gestures(&mut view, area.center(), "toolbar overflow")
            });
            assert!(
                !own.read_with(&t.cx, |r, _| r.has_active_context_menu())
                    .unwrap()
            );
            let area = other.debug_bounds("folded-launchers").unwrap();
            other.simulate_click(area.center(), Modifiers::none());
            t.settle();
            assert!(
                peer.read_with(&t.cx, |r, _| r.has_active_context_menu())
                    .unwrap()
            );
            edit(t, peer, true);
            assert!(
                !peer
                    .read_with(&t.cx, |r, _| r.has_active_context_menu())
                    .unwrap()
            );
        },
    );
}

/// A side cell launches the order editor. The original Apply position cannot
/// activate an old editor or the table underneath after the window is covered.
#[test]
fn order_dialog_has_no_late_apply() {
    run(
        concat!(module_path!(), "::order_dialog_has_no_late_apply"),
        true,
        |t| {
            let own = t.window;
            let peer = t.peer.as_ref().unwrap().1;
            t.backend.update(&mut t.cx, |b, cx| {
                *b.session.store_mut() = fixtures::core_store(11, 1, 44, 44, 0);
                cx.notify();
            });
            rows::mount(t, false, "Orders");
            rows::mount(t, true, "Orders");
            let mut view = visual(t, own);
            let mut other = visual(t, peer);
            let count = |t: &Terminal, handle: WindowHandle<Root>| {
                handle
                    .read_with(&t.cx, |root, _| root.active_dialog_count())
                    .unwrap()
            };
            let apply = |v: &mut VisualTestContext| {
                let area = v.debug_bounds("order-edit-footer").unwrap();
                point(area.right() - px(16.), area.center().y)
            };
            let side = "orders-table:header-title:side";
            let at = rows::cell(&mut view, side);
            view.simulate_click(at, Modifiers::none());
            t.settle();
            assert_eq!(count(t, own), 1);
            let ok = apply(&mut view);
            edit(t, own, true);
            assert_eq!(count(t, own), 0);
            inert(t, |_| {
                pointer::gestures(&mut view, at, "order side");
                pointer::gestures(&mut view, ok, "order apply");
            });
            assert_eq!(count(t, own), 0);
            let at = rows::cell(&mut other, side);
            other.simulate_click(at, Modifiers::none());
            t.settle();
            assert_eq!(count(t, peer), 1);
            let ok = apply(&mut other);
            other.simulate_click(ok, Modifiers::none());
            t.settle();
            assert_eq!(count(t, peer), 0);
        },
    );
}

/// Restart acts on a single click and Cancel All on a second press. Neither
/// action may retain the addressed draft when the editor takes the window.
#[test]
fn core_settings_actions_wait_behind_the_lock() {
    use moon_core_settings::{SharedConfig, core_config_from_proto};
    run(
        concat!(
            module_path!(),
            "::core_settings_actions_wait_behind_the_lock"
        ),
        true,
        |t| {
            let own = t.window;
            let (shell, peer) = t.peer.clone().unwrap();
            t.backend.update(&mut t.cx, |b, cx| {
                for (group, id) in [(GROUP, 1), (PEER, 11)] {
                    b.set_active_trade_core(group, id);
                    let data = b.session.store_mut().core_mut(id).unwrap();
                    data.client_settings = Some(fixtures::client_settings(false, ""));
                    data.core_config = Some(core_config_from_proto(&SharedConfig::default()));
                }
                cx.notify();
            });
            t.act(|s, w, cx| s.set_core_settings_open(true, w, cx));
            peer.update(&mut t.cx, |_, w, cx| {
                shell.update(cx, |s, cx| s.set_core_settings_open(true, w, cx))
            })
            .unwrap();
            t.settle();
            let mut view = visual(t, own);
            let mut other = visual(t, peer);
            let buttons = |v: &mut VisualTestContext| {
                let row = v.debug_bounds("core-command-row").unwrap();
                [
                    point(row.left() + px(16.), row.center().y),
                    point(row.right() - px(16.), row.center().y),
                ]
            };
            let [restart, cancel] = buttons(&mut view);
            view.simulate_click(cancel, Modifiers::none());
            t.settle();
            t.with_shell(|s, _, _| assert!(s.core_settings_armed.is_some()));
            edit(t, own, true);
            t.with_shell(|s, _, _| {
                assert!(
                    !s.core_settings_open
                        && s.core_settings_draft.is_none()
                        && s.core_settings_armed.is_none()
                )
            });
            inert(t, |_| {
                pointer::gestures(&mut view, restart, "core restart");
                pointer::gestures(&mut view, cancel, "cancel all orders");
            });
            let [restart, cancel] = buttons(&mut other);
            other.simulate_click(restart, Modifiers::none());
            accepted(11, "", "RestartNow");
            other.simulate_click(cancel, Modifiers::none());
            t.settle();
            assert!(shell.read_with(&t.cx, |s, _| s.core_settings_armed.is_some()));
            other.simulate_click(cancel, Modifiers::none());
            accepted(11, "", "CancelAllOrders");
        },
    );
}
