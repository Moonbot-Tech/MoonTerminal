//! Real cross-window dwell, retained faces and commands captured by synthetic sessions.

use std::time::Duration;

use super::*;
use crate::{
    chart_tabs::active::marked,
    panels::ChartPanel,
    shell::presets::tests::windows::{save, secondary, separate},
    test_support::HOVERED,
};
use gpui::{EntityId, MouseButton};

mod fallback;
mod rows;

const COPY: &str = "Button~copy";
const CHILD_BUTTON: &str = "own-block-Button~copy";

/// A linked cancel on each side lets us inspect the surviving face after a close.
fn pair(t: &mut Terminal) -> (AnyWindowHandle, LibraryId) {
    let id = t.backend.update(&mut t.cx, |b, _| {
        orders(b, 1, A_MARKET, false);
        orders(b, 2, B_MARKET, false);
        Arc::make_mut(&mut b.presets.library)
            .add(definition(ButtonAction::Key(K::CancelBuy)))
            .unwrap()
    });
    let mode = PresetMode::Manual;
    let mut blocks = copies::charts(mode);
    for name in ["Button", COPY] {
        blocks.entries.insert(name.into(), link(id));
    }
    let desktop = save(
        t,
        mode,
        &["ChartTabs", "Button"],
        blocks,
        Some(vec![separate(12, &[OTHER, COPY])]),
    );
    t.choose(&desktop);
    let child = secondary(t)[0];
    let mut v = VisualTestContext::from_window(child, &t.cx);
    v.update(|w, _| w.refresh());
    v.simulate_frame();
    t.settle();
    (child, id)
}

/// Use the physical dock's most recent render, not a reconstruction from the backend.
fn child_face(t: &Terminal, child: AnyWindowHandle) -> ButtonState {
    t.backend.read_with(&t.cx, |b, c| {
        let handle = b.preset_windows.live[&child.window_id()].handle;
        let area = crate::window::preset_window::tests::area(handle, c);
        let button = live::active_view(area.entity_id(), COPY, c)
            .and_then(|view| view.downcast::<OwnPanel>().ok())
            .expect("visible button");
        button.read(c).painted_button().clone()
    })
}

/// The independent stack may share a name with the original dock so resolve it by handle.
fn plot(t: &Terminal, handle: AnyWindowHandle) -> Entity<ChartPanel> {
    t.backend.read_with(&t.cx, |b, c| {
        let id = handle.window_id();
        if let Some(chart) = b.preset_windows.charts.get(&id) {
            let stack = chart.panel.upgrade().unwrap();
            return stack.read(c).chart_panels().next().unwrap().clone();
        }
        b.preset_charts[GROUP]
            .panes_in(Some(id))
            .next()
            .expect("visible chart")
            .pane
            .upgrade()
            .unwrap()
    })
}

/// Drive the chart input layer rather than publishing a synthetic rest event.
fn hover(t: &Terminal, handle: AnyWindowHandle) -> EntityId {
    let pane = plot(t, handle);
    let at = pane.read_with(&t.cx, |p, _| p.shot_geometry().unwrap().0.center());
    HOVERED.set(Some(handle.window_id()));
    let mut view = VisualTestContext::from_window(handle, &t.cx);
    // The test platform does not deliver a leave to the previous native surface.
    // Enter from its title bar so a return to the same chart center is a fresh hit.
    view.simulate_mouse_move(
        gpui::point(gpui::px(4.), gpui::px(20.)),
        None,
        Modifiers::none(),
    );
    view.simulate_mouse_move(at, None, Modifiers::none());
    t.backend.read_with(&t.cx, |b, _| {
        assert_eq!(
            b.hovered_chart.as_ref().unwrap().entity_id(),
            pane.entity_id()
        );
    });
    pane.entity_id()
}

/// Let the dwell expire and deliver requested frames without forcing either face to render.
fn rest(t: &Terminal, handle: AnyWindowHandle) -> EntityId {
    let id = hover(t, handle);
    super::super::destinations::rest(t);
    VisualTestContext::from_window(handle, &t.cx).simulate_frame();
    VisualTestContext::from_window(t.window.into(), &t.cx).simulate_frame();
    id
}

/// Press the actual secondary card, with no keyboard fallback.
fn tap_child(t: &Terminal, handle: AnyWindowHandle) {
    HOVERED.set(Some(handle.window_id()));
    let mut v = VisualTestContext::from_window(handle, &t.cx);
    let zoom = v.update(|w, _| w.content_zoom());
    let at = v
        .debug_bounds(CHILD_BUTTON)
        .unwrap()
        .center()
        .map(|x| x * zoom);
    v.simulate_mouse_move(at, None, Modifiers::none());
    take_sent_core_commands();
    v.simulate_click(at, Modifiers::none());
}

/// The earlier local A remains valid while the pointer crosses it on the way to B's button.
#[test]
fn the_latest_rest_aims_both_buttons_and_marks_only_its_own_window() {
    terminal(
        concat!(
            module_path!(),
            "::the_latest_rest_aims_both_buttons_and_marks_only_its_own_window"
        ),
        |t| {
            let (child, link) = pair(t);
            let main = t.window.into();
            let a = rest(t, main);
            let b = rest(t, child);
            assert_eq!(child_face(t, child).reach, "XBETA");
            assert_eq!(shown(t, "Button").reach, "XBETA");
            t.backend.read_with(&t.cx, |state, _| {
                assert!(marked(state, child.window_id(), b));
                assert!(!marked(state, main.window_id(), a));
            });
            tap_child(t, child);
            accepted(2, B_MARKET, "CancelMarketBuys");
            hover(t, main);
            t.cx.executor().advance_clock(Duration::from_millis(100));
            t.cx.run_until_parked();
            let _ = aim(t, BUTTON);
            tap_child(t, child);
            accepted(2, B_MARKET, "CancelMarketBuys");
            super::super::destinations::rest(t);
            assert_eq!(shown(t, "Button").reach, "XBETA");
            // Even when the click originates in the main window capture must use B's surface.
            assign(t, link, ButtonAction::Key(K::ChartShot));
            crate::panels::shot::CAPTURES.set(Some(Vec::new()));
            tap(t, BUTTON);
            assert_eq!(crate::panels::shot::CAPTURES.take().unwrap(), [b]);
            rest(t, main);
            t.backend.read_with(&t.cx, |state, _| {
                assert!(marked(state, main.window_id(), a));
                assert!(!marked(state, child.window_id(), b));
            });
            rest(t, child);
            assert_eq!(
                shown(t, "Button").activation.unwrap().mark().unwrap().pane,
                b
            );
        },
    );
}

/// A close between down and up must repaint the fallback without spending the old press on it.
#[test]
fn closing_the_rested_window_redirects_only_the_next_fresh_press() {
    terminal(
        concat!(
            module_path!(),
            "::closing_the_rested_window_redirects_only_the_next_fresh_press"
        ),
        |t| {
            let (child, _) = pair(t);
            rest(t, t.window.into());
            rest(t, child);
            assert_eq!(shown(t, "Button").reach, "XBETA");
            HOVERED.set(Some(t.window.window_id()));
            let (mut view, at) = aim(t, BUTTON);
            take_sent_core_commands();
            view.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
            assert!(take_sent_core_commands().is_empty());
            child
                .update(&mut t.cx, |_, w, _| w.remove_window())
                .unwrap();
            t.cx.run_until_parked();
            view.simulate_frame();
            assert_eq!(shown(t, "Button").reach, "XALPHA");
            // Releasing B's last strategy-filter reader can clear its ChartText relay.
            let closed = take_sent_core_commands();
            assert!(
                closed.iter().all(|cmd| cmd.core == 2
                    && cmd.action == "set chart text"
                    && cmd.command.contains("need_filters: false")),
                "{closed:?}"
            );
            view.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
            t.cx.run_until_parked();
            let sent = take_sent_core_commands();
            assert!(sent.is_empty(), "release sent {sent:?}");
            tap(t, BUTTON);
            accepted(1, A_MARKET, "CancelMarketBuys");
        },
    );
}

/// A still mounted child loses authority as soon as its editor takes input.
#[test]
fn an_edited_chart_cannot_keep_a_button_or_take_a_stale_press() {
    terminal(
        concat!(
            module_path!(),
            "::an_edited_chart_cannot_keep_a_button_or_take_a_stale_press"
        ),
        |t| {
            let (child, _) = pair(t);
            disabled(shown(t, "Button"), "No chart");
            // A parked strip keeps its panes alive. With no older valid rest, main is
            // still ambiguous until the pointer explicitly chooses a chart.
            rest(t, child);
            let cancel = button(K::CancelBuy);
            let held = paint(t, &cancel);
            t.backend.update(&mut t.cx, |b, c| {
                let hosts = b.preset_charts.get_mut(GROUP).unwrap();
                let order = hosts.order.clone();
                let parked = hosts.parked.clone();
                hosts.reorder(&["ChartTabs".into()], &[OTHER.into()]);
                disabled(ButtonState::resolve(&cancel, GROUP, b), "No chart");
                assert!(!held.current(b, c));
                b.preset_charts
                    .get_mut(GROUP)
                    .unwrap()
                    .reorder(&order, &parked);
            });
            rest(t, t.window.into());
            rest(t, child);
            let stale = shown(t, "Button").activation.unwrap();
            HOVERED.set(Some(t.window.window_id()));
            let (mut view, at) = aim(t, BUTTON);
            take_sent_core_commands();
            view.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
            child
                .update(&mut t.cx, |_, w, c| gate::begin(&t.backend, w, c, None))
                .unwrap();
            t.cx.run_until_parked();
            view.simulate_frame();
            assert_eq!(shown(t, "Button").reach, "XALPHA");
            t.backend
                .read_with(&t.cx, |b, cx| assert!(!stale.current(b, cx)));
            view.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
            t.cx.run_until_parked();
            let sent = take_sent_core_commands();
            assert!(sent.is_empty(), "changed face sent {sent:?}");
            tap(t, BUTTON);
            accepted(1, A_MARKET, "CancelMarketBuys");
            child
                .update(&mut t.cx, |_, w, c| gate::end(&t.backend, w, c))
                .unwrap();
            t.settle();
            assert_eq!(shown(t, "Button").reach, "XBETA");
        },
    );
}

/// An independent Add has the lender's name, a distinct native handle and its own market.
#[test]
fn a_detached_add_takes_the_mark_and_gives_it_back_on_close() {
    terminal(
        concat!(
            module_path!(),
            "::a_detached_add_takes_the_mark_and_gives_it_back_on_close"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let mut blocks = copies::charts(mode);
            let second = blocks.entries.remove(OTHER).unwrap();
            blocks.entries.insert("ChartTabs".into(), second);
            let id = t.backend.update(&mut t.cx, |b, _| {
                orders(b, 1, A_MARKET, false);
                Arc::make_mut(&mut b.presets.library)
                    .add(definition(ButtonAction::Key(K::CancelBuy)))
                    .unwrap()
            });
            blocks.entries.insert("Button".into(), link(id));
            copies::choose(t, mode, &copies::row(&["ChartTabs", "Button"]), blocks);
            let first = rest(t, t.window.into());
            assert_eq!(shown(t, "Button").reach, "XBETA");
            crate::chart_tabs::tests::desktop::detach(t, "ChartTabs", 7);
            let handle = t.backend.read_with(&t.cx, |b, _| {
                AnyWindowHandle::from(b.detached_chart_windows[0].1)
            });
            let mut view = VisualTestContext::from_window(handle, &t.cx);
            view.update(|w, _| w.refresh());
            view.simulate_frame();
            rows::twins(t, id);
            let detached = rest(t, handle);
            assert_eq!(shown(t, "Button").reach, "XALPHA");
            rows::same_aim(t);
            rows::day(t);
            t.backend.read_with(&t.cx, |b, cx| {
                let stack = b.preset_windows.charts[&handle.window_id()]
                    .panel
                    .upgrade()
                    .unwrap();
                assert_eq!(stack.read(cx).candle_view().unwrap().tf_min, 1440);
                assert_ne!(
                    b.preset_charts[GROUP]
                        .named("ChartTabs")
                        .unwrap()
                        .read(cx)
                        .preset_view(cx)
                        .main
                        .unwrap()
                        .candle_view
                        .tf_min,
                    1440
                );
            });
            t.backend.read_with(&t.cx, |b, _| {
                assert!(marked(b, handle.window_id(), detached));
                assert!(!marked(b, t.window.window_id(), first));
            });
            tap(t, BUTTON);
            accepted(1, A_MARKET, "CancelMarketBuys");
            disabled(
                face(t, &button(K::SwitchCharts)),
                "This chart window has no tabs",
            );
            let read_scale = |t: &Terminal| {
                t.backend.read_with(&t.cx, |b, cx| {
                    b.preset_windows.charts[&handle.window_id()]
                        .panel
                        .upgrade()
                        .unwrap()
                        .read(cx)
                        .scale()
                })
            };
            assert_eq!(read_scale(t), None);
            assign(t, id, ButtonAction::Key(K::ScaleMinus));
            tap(t, BUTTON);
            t.cx.run_until_parked();
            assert_eq!(read_scale(t), Some(0.50));
            assign(t, id, ButtonAction::Key(K::ScalePlus));
            tap(t, BUTTON);
            t.cx.run_until_parked();
            assert_eq!(read_scale(t), None);
            handle
                .update(&mut t.cx, |_, w, _| w.remove_window())
                .unwrap();
            t.settle();
            assert_eq!(
                assign(t, id, ButtonAction::Key(K::CancelBuy)).reach,
                "XBETA"
            );
        },
    );
}
