//! Exercise the interceptor, secondary dispatchers and root actions independently.

use std::{rc::Rc, time::Instant};

use gpui::{
    AppContext as _, Context, Entity, IntoElement, Modifiers, ModifiersChangedEvent, Render,
    Window, px, size,
};
use moon_ui::{MoonInput, MoonInputState};

use super::*;
use crate::hotkeys::{self, Step, cancel_hold::HoldKey, resolve_binding};

/// Exercise exactly the same raw keys on every kind of host. Only Shell exposes
/// an additional public dispatcher for delayed gesture callbacks.
pub(super) fn bindings(t: &mut Terminal, own: WindowHandle<Root>, deferred: bool) {
    for slot in KeySlot::all() {
        bind(t, slot, BINDING);
        let action = t.backend.read_with(&t.cx, |b, _| {
            let keys = &b.config.hotkeys;
            let action = hotkeys::action_of(slot, keys);
            assert_eq!(
                resolve_binding(&Keystroke::parse(BINDING).unwrap(), keys),
                Some(action)
            );
            action
        });
        assert!(key(t, own, BINDING, false), "{slot:?}");
        assert!(key(t, own, BINDING, true), "{slot:?} repeat");
        if deferred {
            assert!(route(t, action), "{slot:?} deferred");
        }
    }
    for step in hotkeys::DISPATCH {
        if let Step::Builtin(builtin) = step {
            for stroke in builtin.strokes {
                assert!(key(t, own, stroke, false), "{stroke}");
            }
            if deferred {
                assert!(route(t, builtin.action), "{:?}", builtin.action);
            }
        }
    }
    for stroke in ["escape", "ctrl-z", "delete", "tab", "shift-tab", "x"] {
        assert!(key(t, own, stroke, false), "{stroke}");
    }
}

/// A retired chart must not keep an edit listener alive until some later edit.
#[test]
fn retiring_a_view_drops_its_listener_even_without_a_new_edit() {
    run(
        concat!(
            module_path!(),
            "::retiring_a_view_drops_its_listener_even_without_a_new_edit"
        ),
        false,
        |t| {
            let token = Rc::new(());
            let held = token.clone();
            let owner = t.cx.new(|cx| {
                gate::on_begin_in(
                    &t.backend,
                    cx,
                    |_| None,
                    move |_, _| {
                        let _ = &held;
                    },
                );
            });
            t.settle();
            assert_eq!(Rc::strong_count(&token), 2);
            drop(owner);
            t.settle();
            assert_eq!(Rc::strong_count(&token), 1);
        },
    );
}

/// Cover unassigned and future slots too. A stale action callback skips the interceptor.
#[test]
fn every_binding_and_builtin_stops_before_dispatch() {
    run(
        concat!(
            module_path!(),
            "::every_binding_and_builtin_stops_before_dispatch"
        ),
        false,
        |t| {
            let own = t.window;
            edit(t, own, true);
            inert(t, |t| {
                bindings(t, own, true);
                assert!(!t.backend.read_with(&t.cx, |b, _| b.cancel_hold.is_armed()));
            });
        },
    );
}

/// Moving onto a chart after leaving the editor must not turn a repeat into a trade.
#[test]
fn held_editor_keys_require_independent_fresh_presses() {
    run(
        concat!(
            module_path!(),
            "::held_editor_keys_require_independent_fresh_presses"
        ),
        true,
        |t| {
            let own = t.window;
            let peer = t.peer.as_ref().unwrap().1;
            bind(t, KeySlot::CancelBuy, BINDING);
            bind(t, KeySlot::SplitOrder, "f9");
            edit(t, own, true);
            for stroke in ["tab", "shift-f9", BINDING, "delete"] {
                assert!(key(t, own, stroke, false));
            }
            edit(t, own, false);
            hover(t, own);
            inert(t, |t| {
                for stroke in ["tab", "f9", BINDING, "delete"] {
                    assert!(key(t, own, stroke, true));
                    assert!(!t.backend.read_with(&t.cx, |b, _| b.cancel_hold.is_armed()));
                }
                hover(t, peer);
                assert!(key(t, peer, BINDING, true));
            });
            assert!(key(t, peer, BINDING, false));
            accepted(11, CHART, "CancelMarketBuys");
            hover(t, own);
            assert!(key(t, own, "tab", true));
            assert!(!t.backend.read_with(&t.cx, |b, _| b.cancel_hold.is_armed()));
            let _ = key(t, own, "tab", false);
            assert!(t.backend.read_with(&t.cx, |b, _| b.cancel_hold.is_armed()));
        },
    );
}

/// Send a release through the root's capture route. The test clock advances only on request.
fn release(t: &mut Terminal, raw: &str) {
    let focus = t.shell.read_with(&t.cx, |s, _| s.focus.clone());
    AnyWindowHandle::from(t.window)
        .update(&mut t.cx, |_, w, c| {
            w.focus(&focus, c);
            w.dispatch_event(
                PlatformInput::KeyUp(gpui::KeyUpEvent {
                    keystroke: Keystroke::parse(raw).unwrap(),
                }),
                c,
            );
        })
        .unwrap();
}

/// A split X11 repeat reports two ordinary events. It must not reach Cancel Buy.
#[test]
fn short_release_and_unflagged_press_keep_the_editor_block() {
    run(
        concat!(
            module_path!(),
            "::short_release_and_unflagged_press_keep_the_editor_block"
        ),
        false,
        |t| {
            use std::time::Duration;
            let own = t.window;
            bind(t, KeySlot::CancelBuy, BINDING);
            edit(t, own, true);
            assert!(key(t, own, BINDING, false));
            edit(t, own, false);
            hover(t, own);
            release(t, BINDING);
            t.cx.executor().advance_clock(Duration::from_millis(29));
            assert!(key(t, own, BINDING, false));
            assert!(take_sent_core_commands().is_empty());
            release(t, BINDING);
            t.cx.executor().advance_clock(Duration::from_millis(31));
            assert!(key(t, own, BINDING, false));
            accepted(1, CHART, "CancelMarketBuys");
        },
    );
}

/// Releasing Shift first changes the key name, but cannot create a fresh trading gesture.
#[test]
fn shifted_punctuation_needs_a_live_initial_press() {
    run(
        concat!(
            module_path!(),
            "::shifted_punctuation_needs_a_live_initial_press"
        ),
        false,
        |t| {
            let own = t.window;
            bind(t, KeySlot::CancelBuy, "ctrl-alt-1");
            edit(t, own, true);
            assert!(key(t, own, "ctrl-alt-!", false));
            edit(t, own, false);
            hover(t, own);
            assert!(key(t, own, "ctrl-alt-1", true));
            assert!(take_sent_core_commands().is_empty());
            assert!(key(t, own, "ctrl-alt-1", false));
            accepted(1, CHART, "CancelMarketBuys");
        },
    );
}

/// The real key-up can go to another application. Returning focus ends the old block.
#[test]
fn returning_focus_releases_only_the_old_window_press() {
    run(
        concat!(
            module_path!(),
            "::returning_focus_releases_only_the_old_window_press"
        ),
        false,
        |t| {
            let own = t.window;
            let mut v = visual(t, own);
            v.update(|w, _| w.activate_window());
            t.settle();
            bind(t, KeySlot::CancelBuy, BINDING);
            edit(t, own, true);
            assert!(key(t, own, BINDING, false));
            edit(t, own, false);
            hover(t, own);
            release(t, BINDING);
            assert!(key(t, own, BINDING, false));
            assert!(take_sent_core_commands().is_empty());
            v.deactivate_window();
            v.update(|w, _| assert!(!w.is_window_active()));
            v.update(|w, _| w.activate_window());
            v.run_until_parked();
            v.update(|w, _| assert!(w.is_window_active()));
            hover(t, own);
            assert!(key(t, own, BINDING, false));
            accepted(1, CHART, "CancelMarketBuys");
        },
    );
}

/// A fast round trip through the editor can end before the first OS repeat arrives.
#[test]
fn entering_editor_retires_the_live_cancel_repeat() {
    run(
        concat!(
            module_path!(),
            "::entering_editor_retires_the_live_cancel_repeat"
        ),
        false,
        |t| {
            let own = t.window;
            hover(t, own);
            let _ = key(t, own, "tab", false);
            assert!(t.backend.read_with(&t.cx, |b, _| b.cancel_hold.is_armed()));
            edit(t, own, true);
            edit(t, own, false);
            hover(t, own);
            let _ = key(t, own, "tab", true);
            assert!(!t.backend.read_with(&t.cx, |b, _| b.cancel_hold.is_armed()));
            assert!(take_sent_core_commands().is_empty());
        },
    );
}

/// Dispatch every assigned combination in the actual second window. Some actions
/// act only on a selected figure or an existing order, so also observe their
/// accepted destination before the individual command checks its prerequisites.
#[test]
fn every_slot_reaches_the_other_shell() {
    use crate::test_support::ROUTED_KEY;
    run(
        concat!(module_path!(), "::every_slot_reaches_the_other_shell"),
        true,
        |t| {
            crate::problem_report::front::tests::keep_report_open(&mut t.cx);
            let own = t.window;
            let peer = t.peer.as_ref().unwrap().1;
            edit(t, own, true);
            hover(t, peer);
            for slot in KeySlot::all() {
                bind(t, slot, BINDING);
                let expected = t
                    .backend
                    .read_with(&t.cx, |b, _| hotkeys::action_of(slot, &b.config.hotkeys));
                ROUTED_KEY.set(None);
                assert!(key(t, own, BINDING, false));
                assert_eq!(ROUTED_KEY.take(), None, "covered {slot:?}");
                let _ = key(t, peer, BINDING, false);
                assert_eq!(
                    ROUTED_KEY.take(),
                    Some((AnyWindowHandle::from(peer).window_id(), expected)),
                    "peer {slot:?}"
                );
            }
        },
    );
}

/// A tap has no key-down event. The modifier watch must not remember an interrupted tap.
fn modifier(t: &mut Terminal, handle: WindowHandle<Root>, modifiers: Modifiers) {
    AnyWindowHandle::from(handle)
        .update(&mut t.cx, |_, w, cx| {
            w.dispatch_event(
                PlatformInput::ModifiersChanged(ModifiersChangedEvent {
                    modifiers,
                    ..Default::default()
                }),
                cx,
            );
        })
        .unwrap();
}

/// Only the owner holds back the modifier. The first unlocked tap must work.
#[test]
fn lone_modifier_never_leaks_across_the_boundary() {
    run(
        concat!(
            module_path!(),
            "::lone_modifier_never_leaks_across_the_boundary"
        ),
        true,
        |t| {
            let own = t.window;
            let peer = t.peer.as_ref().unwrap().1;
            bind(t, KeySlot::CancelBuy, "alt");
            modifier(t, own, Modifiers::none());
            modifier(t, own, Modifiers::alt());
            edit(t, own, true);
            inert(t, |t| {
                modifier(t, own, Modifiers::none());
                modifier(t, own, Modifiers::alt());
                modifier(t, own, Modifiers::none());
                modifier(t, own, Modifiers::alt());
            });
            modifier(t, peer, Modifiers::none());
            modifier(t, peer, Modifiers::alt());
            modifier(t, peer, Modifiers::none());
            accepted(11, CHART, "CancelMarketBuys");
            edit(t, own, false);
            modifier(t, own, Modifiers::none());
            assert!(take_sent_core_commands().is_empty());
            modifier(t, own, Modifiers::alt());
            modifier(t, own, Modifiers::none());
            accepted(1, CHART, "CancelMarketBuys");
        },
    );
}

/// A focused host cannot trade on a covered pane, nor fall back to its own market.
#[test]
fn focus_and_pointer_each_have_a_veto() {
    run(
        concat!(module_path!(), "::focus_and_pointer_each_have_a_veto"),
        true,
        |t| {
            let own = t.window;
            let peer = t.peer.as_ref().unwrap().1;
            edit(t, own, true);
            for (focus, pointer) in [(own, peer), (peer, own)] {
                hover(t, pointer);
                inert(t, |t| {
                    for slot in [
                        KeySlot::CancelBuy,
                        KeySlot::PanicSell,
                        KeySlot::JoinSells,
                        KeySlot::SplitOrder,
                        KeySlot::ShiftBuyUp,
                        KeySlot::NewLong,
                        KeySlot::NewShort,
                    ] {
                        bind(t, slot, BINDING);
                        assert!(key(t, focus, BINDING, false), "{slot:?}");
                    }
                    assert!(key(t, focus, "tab", false));
                    assert!(!t.backend.read_with(&t.cx, |b, _| b.cancel_hold.is_armed()));
                });
            }
            bind(t, KeySlot::CancelBuy, BINDING);
            hover(t, peer);
            assert!(key(t, peer, BINDING, false));
            accepted(11, CHART, "CancelMarketBuys");
            edit(t, peer, true);
            inert(t, |t| assert!(key(t, peer, BINDING, false)));
            hover(t, own);
            edit(t, own, false);
            inert(t, |t| assert!(key(t, own, BINDING, false)));
            hover(t, own);
            assert!(key(t, own, BINDING, false));
            accepted(1, CHART, "CancelMarketBuys");
            inert(t, |t| assert!(key(t, peer, BINDING, false)));
            edit(t, peer, false);
            hover(t, peer);
            assert!(key(t, peer, BINDING, false));
            accepted(11, CHART, "CancelMarketBuys");
        },
    );
}

/// Cancel's polling arm belongs to the window which started it. Drawing mode is shared.
#[test]
fn entry_forgets_the_pointer_and_only_its_own_hold() {
    run(
        concat!(
            module_path!(),
            "::entry_forgets_the_pointer_and_only_its_own_hold"
        ),
        true,
        |t| {
            let own = t.window;
            let peer = t.peer.as_ref().unwrap().1;
            hover(t, own);
            detached::chart_at(t, own, 1, CHART);
            t.settle();
            t.backend.update(&mut t.cx, |b, _| {
                assert!(b.hovered_chart.is_some());
                b.toggle_sells_zone_arm();
                b.cancel_hold
                    .press(Some(HoldKey::Tab), own.into(), false, Instant::now());
            });
            edit(t, peer, true);
            t.backend.read_with(&t.cx, |b, _| {
                assert_eq!(b.cancel_hold.armed_window(), Some(own.into()));
                assert!(b.hovered_chart.is_some());
            });
            edit(t, own, true);
            inert(t, |t| {
                assert!(key(t, own, "escape", false));
                assert!(key(t, own, "tab", false));
                t.cx.executor()
                    .advance_clock(std::time::Duration::from_millis(300));
                t.cx.run_until_parked();
                t.backend.read_with(&t.cx, |b, _| {
                    assert!(!b.cancel_hold.is_armed());
                    assert!(b.hovered_chart.is_none());
                    assert!(!b.last_chart.contains_key(&own.into()));
                    assert!(b.sells_zone_armed());
                });
            });
        },
    );
}

/// Loss of focus must discard the uncommitted sell. A size change already applied stays put.
#[test]
fn entry_discards_pending_preset_writes() {
    run(
        concat!(module_path!(), "::entry_discards_pending_preset_writes"),
        false,
        |t| {
            let own = t.window;
            for sell in [true, false] {
                t.act(|shell, w, cx| shell.open_preset_edit(0, sell, w, cx));
                t.act(|shell, w, cx| {
                    let input = if sell {
                        assert!(shell.sell_edit.is_some());
                        &shell.sell_input
                    } else {
                        assert!(shell.size_edit.is_some());
                        &shell.size_input
                    };
                    input.update(cx, |field, cx| field.set_value("88", w, cx));
                });
                inert(t, |t| edit(t, own, true));
                t.with_shell(|s, _, _| {
                    assert!(s.sell_edit.is_none() && s.size_edit.is_none());
                    assert!(s.pending_preset_selection.is_none());
                });
                edit(t, own, false);
            }
        },
    );
}

/// Exercise the same entry point as the notification's deferred restart action.
fn offer(t: &mut Terminal, handle: WindowHandle<Root>) {
    AnyWindowHandle::from(handle)
        .update(&mut t.cx, |_, w, cx| {
            crate::panels::confirm_core_restart(
                t.backend.clone(),
                Rc::from([1]),
                Rc::from(["CORE_A".to_owned()]),
                w,
                cx,
            );
        })
        .unwrap();
    t.settle();
}

/// An existing modal is gone, a late offer cannot reopen it, and the peer keeps its own.
#[test]
fn late_restart_action_is_inert() {
    run(
        concat!(module_path!(), "::late_restart_action_is_inert"),
        true,
        |t| {
            let own = t.window;
            let peer = t.peer.as_ref().unwrap().1;
            let count = |t: &Terminal, handle: WindowHandle<Root>| {
                handle
                    .read_with(&t.cx, |root, _| root.active_dialog_count())
                    .unwrap()
            };
            offer(t, own);
            offer(t, peer);
            assert_eq!(count(t, own), 1);
            edit(t, own, true);
            assert_eq!(count(t, own), 0);
            inert(t, |t| offer(t, own));
            assert_eq!(count(t, own), 0);
            assert_eq!(count(t, peer), 1);
            edit(t, own, false);
            offer(t, own);
            assert_eq!(count(t, own), 1);
        },
    );
}

/// A real text client, with no terminal listeners of its own.
struct Field(Entity<MoonInputState>);

impl Render for Field {
    /// Mount the same input client the editor can use for a name.
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        MoonInput::new("probe").state(&self.0)
    }
}

/// A hook may admit text to a field. Unclaimed letters and Tab must still stop here.
#[test]
fn only_editor_owned_typing_reaches_a_field() {
    run(
        concat!(module_path!(), "::only_editor_owned_typing_reaches_a_field"),
        false,
        |t| {
            let mut input = None;
            let handle = t.cx.open_window(size(px(400.), px(180.)), |w, cx| {
                let state = cx.new(|cx| MoonInputState::new(w, cx));
                input = Some(state.clone());
                let view = cx.new(|_| Field(state));
                Root::new(view, w, cx)
            });
            let input = input.unwrap();
            AnyWindowHandle::from(handle)
                .update(&mut t.cx, |_, w, cx| {
                    gate::begin(
                        &t.backend,
                        w,
                        cx,
                        Some(Rc::new(|ev, w, _| {
                            w.is_text_input_active() && ev.keystroke.key == "q"
                        })),
                    );
                    input.update(cx, |state, cx| state.focus(w, cx));
                })
                .unwrap();
            let mut probe = visual(t, handle);
            probe.simulate_frame();
            probe.simulate_keystrokes("q x q tab");
            assert_eq!(
                input.read_with(&t.cx, |state, _| state.value().to_string()),
                "qq"
            );
            assert!(take_sent_core_commands().is_empty());
        },
    );
}
