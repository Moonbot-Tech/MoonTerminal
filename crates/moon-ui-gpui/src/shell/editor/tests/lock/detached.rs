//! Detached windows must obey the same lock as the group under their original dock.

use gpui::{Modifiers, Pixels, Point, point, px, size};
use moon_core::config::presets::{PresetMode, sections::blocks::BlocksSection};

use super::*;

/// Find the actual pane, including in a split stack with a different default market.
pub(super) fn chart_at(
    t: &Terminal,
    handle: WindowHandle<Root>,
    core: u64,
    market: &str,
) -> Point<Pixels> {
    let mut view = visual(t, handle);
    let extent = view.update(|window, _| window.viewport_size());
    for row in [4., 8., 12., 16., 20., 2., 6., 10., 14., 18., 22.] {
        for col in 1..16 {
            let at = point(
                extent.width * (col as f32 / 16.),
                extent.height * (row / 24.),
            );
            view.simulate_mouse_move(at, None, Modifiers::none());
            let found = t.backend.read_with(&t.cx, |b, cx| {
                let chart = b.hovered_chart.as_ref()?.upgrade()?;
                let panel = chart.read(cx);
                let target = panel.target_at_cursor()?;
                Some(target.0 == core && target.1 == market && !panel.cursor_owns_new_long())
            });
            if found == Some(true) {
                return at;
            }
        }
    }
    panic!("no visible pane for {core}/{market}");
}

/// A move to the same chart must repair the lost hover, without an exit and re-entry.
/// Until then neither a fresh market entry nor an exit may use the other tile.
#[test]
fn detached_chart_needs_a_fresh_hit_before_any_fallback() {
    run(
        concat!(
            module_path!(),
            "::detached_chart_needs_a_fresh_hit_before_any_fallback"
        ),
        true,
        |t| {
            let handle = crate::chart_tabs::tests::pointer_target::detached_root(
                &mut t.cx,
                t.backend.clone(),
                &[(1, CHART), (3, FIXED)],
            );
            let peer = t.peer.as_ref().unwrap().1;
            let mut view = visual(t, handle);
            let free = pointer::frame(&mut view);
            let at = chart_at(t, handle, 3, FIXED);
            // Opening the tiles requests chart text and order lines independently of input.
            let startup = take_sent_core_commands();
            assert!(
                startup
                    .iter()
                    .all(|sent| sent.command.starts_with("SetChartText")
                        || sent.command.starts_with("RequestOrderLines")),
                "{startup:?}"
            );
            bind(t, KeySlot::CancelBuy, BINDING);
            assert!(key(t, handle, BINDING, false));
            accepted(3, FIXED, "CancelMarketBuys");
            edit(t, handle, true);
            inert(t, |t| {
                keys::bindings(t, handle, false);
                assert_eq!(pointer::frame(&mut view), free);
                pointer::gestures(&mut view, at, "detached chart");
                bind(t, KeySlot::CancelBuy, BINDING);
                assert!(key(t, peer, BINDING, false));
            });
            bind(t, KeySlot::CancelBuy, BINDING);
            edit(t, handle, false);
            assert!(t.backend.read_with(&t.cx, |b, _| {
                b.chart_pointer_guard.waiting(handle.into()).is_some()
            }));
            inert(t, |t| {
                for slot in [KeySlot::NewLong, KeySlot::CancelBuy, KeySlot::PanicSell] {
                    bind(t, slot, BINDING);
                    assert!(key(t, handle, BINDING, false));
                    assert!(key(t, peer, BINDING, false));
                }
            });
            view.simulate_mouse_move(at, None, Modifiers::none());
            t.backend.read_with(&t.cx, |b, cx| {
                assert!(b.chart_pointer_guard.waiting(handle.into()).is_none());
                let chart = b.hovered_chart.as_ref().unwrap().upgrade().unwrap();
                assert_eq!(chart.read(cx).target_at_cursor(), Some((3, FIXED.into())));
            });
            bind(t, KeySlot::CancelBuy, BINDING);
            assert!(key(t, handle, BINDING, false));
            accepted(3, FIXED, "CancelMarketBuys");
            hover(t, peer);
            assert!(key(t, peer, BINDING, false));
            accepted(11, CHART, "CancelMarketBuys");
        },
    );
}

/// Detach through the live dock so the panel's independent key listener and title are mounted.
#[test]
fn detached_panel_blocks_real_book_and_releases_it_again() {
    run(
        concat!(
            module_path!(),
            "::detached_panel_blocks_real_book_and_releases_it_again"
        ),
        true,
        |t| {
            let own = t.window;
            let name = "ExchangeBooks";
            let mut tree = copies::row(&["ChartTabs", name]);
            tree.engine = None;
            copies::choose(t, PresetMode::Manual, &tree, BlocksSection::default());
            t.backend.update(&mut t.cx, |b, cx| {
                b.open_on_main((1, CHART.into()), false);
                cx.notify();
            });
            t.settle();
            let docked = copies::books(t).remove(0);
            t.act(|s, _, cx| s.defer_detach_panel(name.into(), false, cx));
            let (handle, book) = t.backend.read_with(&t.cx, |b, _| {
                let handle = b.detached_panel_windows[&(GROUP.into(), name.into())];
                let book = b
                    .book_panels
                    .iter()
                    .filter_map(|p| p.upgrade())
                    .find(|p| p != &docked)
                    .unwrap();
                (handle, book)
            });
            t.cx.simulate_window_resize(handle.into(), size(px(1200.), px(750.)));
            let mut view = visual(t, handle);
            for _ in 0..3 {
                book.update(&mut t.cx, |b, cx| {
                    b.probe_book(cx);
                    cx.notify();
                });
                view.update(|window, cx| {
                    window.refresh();
                    let _ = window.draw(cx);
                });
                view.simulate_frame();
            }
            let [bid, head] =
                view.update(|w, cx| book.read(cx).bid_and_header(3, w.scale_factor()));
            let free = pointer::frame(&mut view);
            hover(t, handle);
            view.simulate_mouse_move(bid, None, Modifiers::none());
            bind(t, KeySlot::NewLong, BINDING);
            take_sent_core_commands();
            assert!(key(t, handle, BINDING, false));
            accepted(3, CHART, "PlaceOrder");
            edit(t, handle, true);
            inert(t, |t| {
                keys::bindings(t, handle, false);
                assert_eq!(pointer::frame(&mut view), free);
                for at in [head, bid] {
                    pointer::gestures(&mut view, at, "detached book");
                    bind(t, KeySlot::NewLong, BINDING);
                    assert!(key(t, handle, BINDING, false));
                    assert!(key(t, own, BINDING, false));
                }
            });
            edit(t, handle, false);
            view.simulate_mouse_move(bid, None, Modifiers::none());
            assert!(key(t, handle, BINDING, false));
            accepted(3, CHART, "PlaceOrder");
        },
    );
}
