//! Two live strips let the pointer, mark, last chart and group core disagree.

use std::{cell::RefCell, rc::Rc};

use gpui::{Modifiers, VisualTestContext, point};
use moon_core::config::{
    KeySlot as K,
    presets::{PresetMode, actions::WindowAction as W},
};

use super::*;
use crate::{
    chart_tabs::{ScaleStep, TabStep},
    panels::shot::CAPTURES,
    test_support::HOVERED,
};

const OTHER: &str = "ChartTabs~copy";
const B_MARKET: &str = "XBETAUSDT";

/// Install a real two-strip preset. Find the plot, away from the order book, using live hits.
fn pair(t: &mut Terminal) {
    let mode = PresetMode::Manual;
    copies::choose(
        t,
        mode,
        &copies::row(&["ChartTabs", OTHER, "Orders"]),
        copies::charts(mode),
    );
    t.backend.update(&mut t.cx, |b, _| {
        b.set_active_trade_core(GROUP, 3);
        orders(b, 3, A_MARKET, false);
    });
    take_sent_core_commands();
    HOVERED.set(Some(t.window.window_id()));
}

/// Go straight to the painted plot. Scanning across the window starts other rest timers.
pub(super) fn hover(t: &Terminal, market: &str) -> gpui::EntityId {
    let mut view = VisualTestContext::from_window(t.window.into(), &t.cx);
    let (pane, at) = t.backend.read_with(&t.cx, |b, cx| {
        let pane = b.preset_charts[GROUP]
            .visible_panes()
            .find(|pane| pane.market.1 == market)
            .expect("visible market")
            .pane
            .upgrade()
            .unwrap();
        let (bounds, _, _) = pane.read(cx).shot_geometry().expect("painted chart");
        (pane.entity_id(), bounds.center())
    });
    view.simulate_mouse_move(at, None, Modifiers::none());
    t.backend.read_with(&t.cx, |b, cx| {
        let chart = b.hovered_chart.as_ref().unwrap().upgrade().unwrap();
        assert_eq!(chart.entity_id(), pane);
        assert_eq!(chart.read(cx).target_at_cursor().unwrap().1, market);
        assert!(!chart.read(cx).cursor_owns_new_long());
    });
    pane
}

/// Advance the executor through any outstanding move and the new dwell deadline.
pub(super) fn rest(t: &Terminal) {
    for _ in 0..2 {
        t.cx.executor().advance_clock(crate::controls::HOVER_DWELL);
        t.cx.run_until_parked();
    }
}

/// A moving pointer belongs to the key. A button can only use the last settled pane.
#[test]
fn crossing_a_chart_does_not_redirect_entry_split_cancel_or_capture() {
    terminal(
        concat!(
            module_path!(),
            "::crossing_a_chart_does_not_redirect_entry_split_cancel_or_capture"
        ),
        |t| {
            pair(t);
            let cancel = button(K::CancelBuy);
            disabled(face(t, &cancel), "No chart");
            let first = hover(t, A_MARKET);
            rest(t);
            let old = paint(t, &cancel);
            let shot = paint(t, &button(K::ChartShot));
            let other = hover(t, B_MARKET);
            assert_ne!(other, first);
            t.cx.executor()
                .advance_clock(std::time::Duration::from_millis(100));
            t.cx.run_until_parked();
            assert_eq!(face(t, &cancel).reach, "XALPHA");
            take_sent_core_commands();
            for (slot, kind) in [
                (K::NewLong, "PlaceOrder"),
                (K::NewShort, "PlaceOrder"),
                (K::CancelBuy, "CancelMarketBuys"),
                (K::SplitOrderX, "SplitOrderForMarket"),
            ] {
                press(t, slot, true);
                accepted(2, B_MARKET, kind);
                press(t, slot, false);
                accepted(1, A_MARKET, kind);
            }
            CAPTURES.set(Some(Vec::new()));
            press(t, K::ChartShot, true);
            press(t, K::ChartShot, false);
            assert_eq!(CAPTURES.take().unwrap(), [other, first]);
            t.cx.executor()
                .advance_clock(std::time::Duration::from_millis(60));
            t.cx.run_until_parked();
            assert_eq!(face(t, &cancel).reach, "XBETA");
            t.backend.read_with(&t.cx, |b, cx| {
                assert!(!shot.current(b, cx));
            });
            take_sent_core_commands();
            click(t, &cancel, old);
            assert!(take_sent_core_commands().is_empty());
            press(t, K::CancelBuy, false);
            accepted(2, B_MARKET, "CancelMarketBuys");
        },
    );
}

/// Reuse the main pane for a different market without changing the user or group.
#[test]
fn changing_the_markets_on_one_strip_invalidates_painted_orders() {
    terminal(
        concat!(
            module_path!(),
            "::changing_the_markets_on_one_strip_invalidates_painted_orders"
        ),
        |t| {
            let buy = button(K::NewLong);
            let old = paint(t, &buy);
            t.backend.update(&mut t.cx, |b, c| {
                b.open_on_main((1, B_MARKET.into()), false);
                c.notify();
            });
            t.settle();
            assert_eq!(face(t, &buy).reach, "XBETA");
            take_sent_core_commands();
            click(t, &buy, old);
            assert!(take_sent_core_commands().is_empty());
            press(t, K::NewLong, false);
            accepted(1, B_MARKET, "PlaceOrder");
        },
    );
}

/// Launch a click from the actual detached root, outside the group window's event.
fn detached(t: &mut Terminal, source: AnyWindowHandle, slot: K) {
    let entry = button(slot);
    let activation = paint(t, &entry);
    source
        .update(&mut t.cx, |_, w, c| {
            run(&entry, activation, &t.backend, w, c)
        })
        .unwrap();
}

/// A detached table is neither a shell nor a chart host. It still belongs to the group.
#[test]
fn detached_panel_uses_owner_mark_and_trade_core_and_obeys_both_locks() {
    terminal(
        concat!(
            module_path!(),
            "::detached_panel_uses_owner_mark_and_trade_core_and_obeys_both_locks"
        ),
        |t| {
            pair(t);
            t.act(|s, _, cx| s.defer_detach_panel("Orders".into(), false, cx));
            let backend = t.backend.clone();
            let source: AnyWindowHandle = backend.read_with(&t.cx, |b, _| {
                b.detached_panel_windows[&(GROUP.into(), "Orders".into())].into()
            });
            let marked = hover(t, B_MARKET);
            rest(t);
            hover(t, A_MARKET);
            HOVERED.set(Some(source.window_id()));
            take_sent_core_commands();
            for (slot, kind) in [
                (K::NewLong, "PlaceOrder"),
                (K::NewShort, "PlaceOrder"),
                (K::SplitOrder, "SplitOrderForMarket"),
                (K::CancelBuy, "CancelMarketBuys"),
            ] {
                detached(t, source, slot);
                accepted(2, B_MARKET, kind);
            }
            CAPTURES.set(Some(Vec::new()));
            detached(t, source, K::ChartShot);
            assert_eq!(CAPTURES.take().unwrap(), [marked]);
            assert_eq!(face(t, &button(K::CancelAllBuys)).reach, "CORE_C");
            detached(t, source, K::CancelAllBuys);
            accepted(3, A_MARKET, "CancelMarketBuys");
            let mut view = VisualTestContext::from_window(source, &t.cx);
            for lock in [source, t.window.into()] {
                detached(t, source, K::NewLong);
                accepted(2, B_MARKET, "PlaceOrder");
                let buy = button(K::NewLong);
                let old = paint(t, &buy);
                lock.update(&mut t.cx, |_, w, c| gate::begin(&backend, w, c, None))
                    .unwrap();
                source
                    .update(&mut t.cx, |_, w, c| run(&buy, old, &backend, w, c))
                    .unwrap();
                assert!(take_sent_core_commands().is_empty());
                lock.update(&mut t.cx, |_, w, c| gate::end(&backend, w, c))
                    .unwrap();
                // Ending an edit on the hovered window requires a fresh pointer hit.
                view.simulate_mouse_move(
                    point(gpui::px(30.), gpui::px(15.)),
                    None,
                    Modifiers::none(),
                );
            }
            detached(t, source, K::CancelBuy);
            accepted(2, B_MARKET, "CancelMarketBuys");
            backend.update(&mut t.cx, |b, _| {
                b.detached_panel_windows
                    .remove(&(GROUP.into(), "Orders".into()));
            });
            detached(t, source, K::CancelBuy);
            assert!(take_sent_core_commands().is_empty());
        },
    );
}

/// A shortcut reaches the detached chart's own core. A custom button in the same
/// window reaches the trading core of its registered group.
#[test]
fn detached_chart_shortcut_keeps_its_own_core() {
    terminal(
        concat!(
            module_path!(),
            "::detached_chart_shortcut_keeps_its_own_core"
        ),
        |t| {
            let handle = crate::chart_tabs::tests::pointer_target::detached_root(
                &mut t.cx,
                t.backend.clone(),
                &[(2, B_MARKET)],
            );
            t.backend.update(&mut t.cx, |b, _| {
                b.detached_chart_windows.push((GROUP.into(), handle));
                b.set_active_trade_core(GROUP, 3);
                orders(b, 2, B_MARKET, false);
                orders(b, 3, A_MARKET, false);
            });
            take_sent_core_commands();
            key_in(t, K::CancelAllBuys, handle.into());
            accepted(2, B_MARKET, "CancelMarketBuys");
            detached(t, handle.into(), K::CancelAllBuys);
            accepted(3, A_MARKET, "CancelMarketBuys");
        },
    );
}

/// Observe actual chart events and the requested switch revision for both input paths.
#[test]
fn navigation_reaches_the_marked_strip_of_the_owner() {
    terminal(
        concat!(
            module_path!(),
            "::navigation_reaches_the_marked_strip_of_the_owner"
        ),
        |t| {
            pair(t);
            hover(t, B_MARKET);
            rest(t);
            assert_eq!(face(t, &button(K::CancelBuy)).reach, "XBETA");
            for key in [true, false] {
                check_navigation(t, if key { "key" } else { "callback" }, |t, slot| {
                    press(t, slot, key)
                });
            }
        },
    );
}

/// Scale and tab events delivered to a particular strip of a particular native window.
pub(super) type Events = Rc<RefCell<Vec<(AnyWindowHandle, String, &'static str, bool)>>>;

/// Listen to both routes so an extra, wrong-kind event is also a failure.
pub(super) fn watch_navigation(
    t: &Terminal,
    events: &Events,
) -> (gpui::Subscription, gpui::Subscription) {
    t.cx.update(|app| {
        let scale = events.clone();
        let tab = events.clone();
        (
            app.subscribe(&t.backend, move |_, step: &ScaleStep, _| {
                scale
                    .borrow_mut()
                    .push((step.window, step.host.clone(), "scale", step.up));
            }),
            app.subscribe(&t.backend, move |_, step: &TabStep, _| {
                tab.borrow_mut()
                    .push((step.window, step.host.clone(), "tab", step.forward));
            }),
        )
    })
}

/// All input paths must emit the same events for the marked strip, once per gesture.
pub(super) fn check_navigation(
    t: &mut Terminal,
    path: &str,
    mut trigger: impl FnMut(&mut Terminal, K),
) {
    let events = Events::default();
    let _watch = watch_navigation(t, &events);
    for (slot, kind, forward) in [
        (K::ScalePlus, "scale", true),
        (K::ScaleMinus, "scale", false),
        (K::NextChartTab, "tab", true),
        (K::PreviousChartTab, "tab", false),
    ] {
        trigger(t, slot);
        assert_eq!(
            events.take(),
            [(t.window.into(), OTHER.into(), kind, forward)],
            "{slot:?} via {path}"
        );
    }
    let rev = t.backend.read_with(&t.cx, |b, _| b.switch_charts_rev);
    trigger(t, K::SwitchCharts);
    t.backend.read_with(&t.cx, |b, _| {
        assert_eq!(b.switch_charts_rev, rev.wrapping_add(1));
        assert_eq!(b.switch_charts_group.as_deref(), Some(GROUP));
        assert_eq!(b.switch_charts_host, OTHER);
    });
}

/// Look up the actual singleton handle for an independent destination assertion.
pub(super) fn opened(t: &Terminal, action: W) -> Option<gpui::WindowHandle<moon_ui::Root>> {
    t.backend.read_with(&t.cx, |b, _| match action {
        W::ProfitMonitor => b.profit_monitor_window,
        W::Screener => b.screener_window,
        W::Strategies => b.strategies_window,
        W::Analytics => b.analytics_window,
        W::Settings => b.settings_window,
    })
}

/// Only the two workspace-scoped windows should move singleton focus. The others are global.
#[test]
fn launchers_open_their_actual_singleton_once() {
    terminal(
        concat!(
            module_path!(),
            "::launchers_open_their_actual_singleton_once"
        ),
        |t| {
            for action in [
                W::Strategies,
                W::Analytics,
                W::Screener,
                W::ProfitMonitor,
                W::Settings,
            ] {
                let entry = Button {
                    action: Some(ButtonAction::Window(action)),
                    ..Default::default()
                };
                let handle = |t: &Terminal| opened(t, action);
                assert!(handle(t).is_none());
                t.backend.update(&mut t.cx, |b, _| b.workspace_focus = None);
                let old = paint(t, &entry);
                click(t, &entry, old);
                // Profit Monitor schedules its first paint after a timer yield.
                t.settle();
                let id = handle(t)
                    .unwrap_or_else(|| panic!("missing {action:?}"))
                    .window_id();
                t.backend.read_with(&t.cx, |b, _| {
                    let expected = matches!(action, W::Strategies | W::Analytics).then_some(GROUP);
                    assert_eq!(b.workspace_focus.as_ref().map(|f| f.group()), expected);
                });
                let next = paint(t, &entry);
                click(t, &entry, next);
                assert_eq!(handle(t).unwrap().window_id(), id);
                // Release each view's input subscriptions while the test app still runs.
                handle(t)
                    .unwrap()
                    .update(&mut t.cx, |_, window, _| window.remove_window())
                    .unwrap();
                t.cx.run_until_parked();
            }
            t.cx.quit();
        },
    );
}
