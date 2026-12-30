//! Ownership changes, independent root actions and live chart lifetime.

use std::{cell::Cell, rc::Rc};

use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, Modifiers, MouseButton,
    Render, Styled as _, Window, div, point, px, size,
};
use moon_core::feed::FeedMsg;

use super::*;

/// The editor blocks its own shortcut but continues to show an unchanged live Main.
#[test]
fn shift_escape_from_a_peer_closes_the_edited_main_without_replay() {
    use crate::shell::editor::session;
    run(
        concat!(
            module_path!(),
            "::shift_escape_from_a_peer_closes_the_edited_main_without_replay"
        ),
        true,
        |t| {
            let own = t.window;
            let peer = t.peer.as_ref().unwrap().1;
            let opened = |t: &Terminal, group: &str| {
                t.backend.read_with(&t.cx, |b, _| {
                    b.preset_charts[group]
                        .live()
                        .flat_map(|(_, s)| s.open.clone())
                        .collect::<Vec<_>>()
                })
            };
            let main = opened(t, GROUP);
            assert!(main.contains(&(1, CHART.into())));
            assert!(opened(t, PEER).contains(&(11, CHART.into())));
            t.backend.update(&mut t.cx, |b, _| b.persist_allowed = true);
            let mut view = visual(t, own);
            view.update(|w, c| {
                t.shell
                    .update(c, |s, c| session::open(s, session::Entry::Current, w, c))
            });
            t.settle();
            assert!(t.shell.read_with(&t.cx, |s, _| s.editing.is_some()));
            assert!(key(t, own, "shift-escape", false));
            t.settle();
            assert_eq!(opened(t, GROUP), main);
            assert!(opened(t, PEER).contains(&(11, CHART.into())));
            hover(t, peer);
            assert!(key(t, peer, "shift-escape", false));
            t.settle();
            assert!(opened(t, GROUP).is_empty());
            assert!(opened(t, PEER).is_empty());
            t.backend.update(&mut t.cx, |b, c| {
                assert!(b.open_on_main_if_authorized(Some(GROUP), (1, CHART.into()), false));
                c.notify();
            });
            t.settle();
            view.update(|w, c| t.shell.update(c, |s, c| session::cancel(s, w, c)));
            t.settle();
            assert_eq!(opened(t, GROUP), main);
            assert!(key(t, own, "shift-escape", false));
            t.settle();
            assert!(opened(t, GROUP).is_empty());
        },
    );
}

/// Reading a chart in a second toolbar cannot transfer its outstanding press.
#[test]
fn foreign_toolbar_cannot_take_a_chart_gesture() {
    run(
        concat!(
            module_path!(),
            "::foreign_toolbar_cannot_take_a_chart_gesture"
        ),
        true,
        |t| {
            let own = t.window;
            let peer = t.peer.as_ref().unwrap().1;
            let at = detached::chart_at(t, own, 1, CHART);
            let mut view = visual(t, own);
            view.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
            let target = t.backend.read_with(&t.cx, |b, _| {
                b.hovered_chart.as_ref().unwrap().upgrade().unwrap()
            });
            let pressed = |t: &Terminal| target.read_with(&t.cx, |p, _| p.last_press_count());
            assert_eq!(pressed(t), Some(1));
            visual(t, peer).update(|w, cx| {
                w.refresh();
                let _ = w.draw(cx);
                let _ = target.read(cx).target_at_cursor();
            });
            edit(t, peer, true);
            assert_eq!(pressed(t), Some(1));
            assert!(
                t.backend
                    .read_with(&t.cx, |b, _| b.hovered_chart.as_ref().unwrap().entity_id()
                        == target.entity_id())
            );
            edit(t, own, true);
            assert_eq!(pressed(t), None);
            view.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
            edit(t, own, false);
            view.simulate_mouse_move(at, None, Modifiers::none());
            assert!(
                t.backend
                    .read_with(&t.cx, |b, _| b.hovered_chart.as_ref().unwrap().entity_id()
                        == target.entity_id())
            );
            bind(t, KeySlot::CancelBuy, BINDING);
            assert!(key(t, own, BINDING, false));
            accepted(1, CHART, "CancelMarketBuys");
        },
    );
}

/// The editor counts as activity even though its moves never reach the dock.
/// A down from the previous frame must not turn into a delayed click or drag.
#[test]
fn captured_release_drops_the_old_press_and_keeps_main_awake() {
    run(
        concat!(
            module_path!(),
            "::captured_release_drops_the_old_press_and_keeps_main_awake"
        ),
        false,
        |t| {
            let own = t.window;
            let mut view = visual(t, own);
            let cell = view.debug_bounds("toolbar-size-caption").unwrap();
            let at = point(cell.right() - px(12.), cell.center().y);
            let time = |t: &Terminal| t.backend.read_with(&t.cx, |b, _| b.main_input_at(GROUP));
            let before = time(t);
            view.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
            edit(t, own, true);
            inert(t, |t| {
                view.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
                view.simulate_mouse_move(point(at.x, at.y + px(42.)), None, Modifiers::none());
                assert!(time(t) > before);
            });
            let during = time(t);
            edit(t, own, false);
            assert!(time(t) > during);
            inert(t, |_| {
                view.simulate_mouse_move(at, None, Modifiers::none());
                view.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
                view.update(|_, cx| assert!(!cx.has_active_drag()));
            });
            let before = t.backend.read_with(&t.cx, |b, _| b.order_size_rev);
            view.simulate_click(at, Modifiers::none());
            assert_ne!(before, t.backend.read_with(&t.cx, |b, _| b.order_size_rev));
        },
    );
}

/// A notification callback held by a previous frame must not consume a reversal
/// or navigate a workspace during the edit. The same callback works after it.
#[test]
fn notification_callbacks_wait_for_their_host() {
    run(
        concat!(
            module_path!(),
            "::notification_callbacks_wait_for_their_host"
        ),
        false,
        |t| {
            let own = t.window;
            let mut view = visual(t, own);
            let undo = crate::controls::coin_menu::pending_undo(t.backend.clone(), GROUP);
            edit(t, own, true);
            inert(t, |_| view.update(|w, cx| undo(w, cx)));
            edit(t, own, false);
            view.update(|w, cx| undo(w, cx));
            accepted(1, CHART, "CancelMarketBuys");
            t.backend.update(&mut t.cx, |b, cx| {
                b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, cx);
                b.select_auto_workspace_core(GROUP, Some(1), cx);
                assert!(b.trade_sound_target_available(GROUP, 2));
            });
            t.settle();
            let jump = crate::shell::actions::trade_toast_action(
                t.backend.clone(),
                GROUP.into(),
                GROUP.into(),
                2,
                FIXED.into(),
            );
            edit(t, own, true);
            inert(t, |_| view.update(|w, cx| jump(w, cx)));
            edit(t, own, false);
            view.update(|w, cx| jump(w, cx));
            t.settle();
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.layout.auto_workspace_core_by_group[GROUP]),
                2
            );
        },
    );
}

/// No competing shell may steal the queued offer while this active one is editing.
#[test]
fn compact_restart_stays_queued() {
    run(
        concat!(module_path!(), "::compact_restart_stays_queued"),
        false,
        |t| {
            let own = t.window;
            let queue = |t: &mut Terminal| {
                t.backend.update(&mut t.cx, |b, _| {
                    b.session
                        .store_mut()
                        .core_mut(1)
                        .unwrap()
                        .apply(FeedMsg::CompactRestartOffer(vec!["XALPHA".into()]));
                })
            };
            let drain = |t: &mut Terminal| {
                t.with_shell(|s, _, cx| {
                    s.window_active = true;
                    s.drain_restart_offers(cx);
                })
            };
            edit(t, own, true);
            queue(t);
            drain(t);
            let remaining = t
                .backend
                .update(&mut t.cx, |b, _| b.session.take_restart_offers());
            assert_eq!(remaining.len(), 1);
            assert_eq!(remaining[0].0, 1);
            queue(t);
            edit(t, own, false);
            drain(t);
            assert!(
                t.backend
                    .update(&mut t.cx, |b, _| b.session.take_restart_offers())
                    .is_empty()
            );
        },
    );
}

/// A tool window mounting the real independent coin-list Escape interceptor.
struct List {
    backend: Entity<Backend>,
    closed: Rc<Cell<bool>>,
}

impl Render for List {
    /// Keep a mounted listener even if the group window is in another frame.
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::controls::coin_search::{self, ClosingPress, FieldSpot};
        let closed = self.closed.clone();
        coin_search::dismissible(
            div().id("test-list").size_full(),
            &FieldSpot::default(),
            ClosingPress::Swallowed,
            &self.backend,
            w,
            cx,
            move |_, _| closed.set(true),
        )
    }
}

/// A cursor over an edited terminal cannot swallow a different window's own keys.
#[test]
fn escape_and_local_shortcuts_work_over_another_editor() {
    run(
        concat!(
            module_path!(),
            "::escape_and_local_shortcuts_work_over_another_editor"
        ),
        true,
        |t| {
            let own = t.window;
            let peer = t.peer.as_ref().unwrap().1;
            let closed = Rc::new(Cell::new(false));
            let list = t.cx.open_window(size(px(400.), px(300.)), |w, cx| {
                let view = cx.new(|_| List {
                    backend: t.backend.clone(),
                    closed: closed.clone(),
                });
                Root::new(view, w, cx)
            });
            let mut probe = visual(t, list);
            probe.update(|w, cx| {
                w.refresh();
                let _ = w.draw(cx);
            });
            edit(t, own, true);
            hover(t, own);
            t.backend
                .update(&mut t.cx, |b, _| b.toggle_sells_zone_arm());
            assert!(key(t, peer, "escape", false));
            assert!(!t.backend.read_with(&t.cx, |b, _| b.sells_zone_armed()));
            assert!(key(t, list, "escape", false));
            assert!(closed.replace(false));
            edit(t, list, true);
            assert!(key(t, list, "escape", false));
            assert!(!closed.get());
            edit(t, list, false);
            assert!(key(t, list, "escape", false));
            assert!(closed.get());
        },
    );
}
