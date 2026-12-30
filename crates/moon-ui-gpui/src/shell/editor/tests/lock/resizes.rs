//! An in-flight divider owns its press, even if a different window enters edit mode.

use gpui::{Modifiers, MouseButton, Pixels, Point, point, px};

use super::*;

/// Move far enough for both the table's immediate resize and the rail's GPUI drag.
fn drag(view: &mut VisualTestContext, start: Point<Pixels>) -> Point<Pixels> {
    let next = point(start.x + px(12.), start.y);
    view.simulate_mouse_move(start, None, Modifiers::none());
    view.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    view.simulate_mouse_move(next, Some(MouseButton::Left), Modifiers::none());
    view.simulate_frame();
    point(next.x + px(22.), next.y)
}

/// Finish at a different width. A divider which still owns its press will store it.
fn finish(view: &mut VisualTestContext, end: Point<Pixels>) {
    view.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::none());
    view.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    view.simulate_frame();
}

/// MoonUI saves the first move directly on the table. The editor must keep that
/// width, stop later moves in this window and let an already pressed peer continue.
#[test]
fn only_the_column_drag_in_the_edited_host_is_cancelled() {
    run(
        concat!(
            module_path!(),
            "::only_the_column_drag_in_the_edited_host_is_cancelled"
        ),
        true,
        |t| {
            let own = t.window;
            let peer = t.peer.as_ref().unwrap().1;
            rows::mount(t, false, "Orders");
            rows::mount(t, true, "Orders");
            let mut view = visual(t, own);
            let mut other = visual(t, peer);
            let divider = |view: &mut VisualTestContext| {
                view.debug_bounds("orders-table:resize:token")
                    .unwrap()
                    .center()
            };
            let widths = |t: &Terminal| {
                t.backend
                    .read_with(&t.cx, |b, _| b.layout.table_column_widths.clone())
            };
            let at = divider(&mut view);
            let initial = widths(t);
            let end = drag(&mut view, at);
            t.settle();
            let pressed = divider(&mut view);
            assert!(
                pressed.x > at.x,
                "the owner divider did not move from {at:?}"
            );
            let before = widths(t);
            assert_ne!(before, initial, "the initial width was not persisted");
            edit(t, own, true);
            inert(t, |_| finish(&mut view, end));
            edit(t, own, false);
            assert_eq!(widths(t), before);
            assert_eq!(divider(&mut view), pressed);

            let at = divider(&mut other);
            let end = drag(&mut other, at);
            t.settle();
            let pressed = divider(&mut other);
            assert!(
                pressed.x > at.x,
                "the peer divider did not move from {at:?}"
            );
            let in_progress = widths(t);
            edit(t, own, true);
            finish(&mut other, end);
            t.settle();
            assert_ne!(widths(t), before);
            assert_ne!(widths(t), in_progress);
            assert!(divider(&mut other).x > pressed.x);
        },
    );
}

/// The older splitter has separate drag state. A later unpressed move must
/// neither revive the drag nor commit its tentative width.
#[test]
fn rail_splitter_drops_the_held_width_and_accepts_the_next_drag() {
    run(
        concat!(
            module_path!(),
            "::rail_splitter_drops_the_held_width_and_accepts_the_next_drag"
        ),
        true,
        |t| {
            rows::rail(t);
            let own = t.window;
            let mut view = visual(t, own);
            let divider = |view: &mut VisualTestContext| {
                let rail = view.debug_bounds("workspace-rail").unwrap();
                point(rail.right(), rail.center().y)
            };
            let width = |t: &Terminal| {
                t.backend
                    .read_with(&t.cx, |b, _| b.auto_workspace_rail_width())
            };
            let before = width(t);
            let at = divider(&mut view);
            let end = drag(&mut view, at);
            view.update(|_, cx| assert!(cx.has_active_drag(), "no rail drag at {at:?}"));
            view.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::none());
            view.simulate_frame();
            assert!(divider(&mut view).x > at.x);
            assert_eq!(width(t), before);
            edit(t, own, true);
            view.update(|_, cx| assert!(!cx.has_active_drag()));
            inert(t, |_| finish(&mut view, end));
            edit(t, own, false);
            view.simulate_mouse_move(end, None, Modifiers::none());
            view.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
            t.settle();
            assert_eq!(width(t), before);
            assert_eq!(divider(&mut view), at);
            let end = drag(&mut view, at);
            view.update(|_, cx| assert!(cx.has_active_drag(), "no rail drag at {at:?}"));
            finish(&mut view, end);
            t.settle();
            assert!(width(t) > before);
        },
    );
}
