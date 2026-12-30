//! Dispatch platform events through a painted root, including the header above the dock.

use gpui::{
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PinchEvent, Pixels,
    Point, ScrollDelta, ScrollWheelEvent, point, px,
};

use super::*;

/// A down after uncovering the toolbar locates its own target. No intervening
/// movement may be required for the first market key.
#[test]
fn first_uncovered_press_locates_the_pointer() {
    run(
        concat!(
            module_path!(),
            "::first_uncovered_press_locates_the_pointer"
        ),
        false,
        |t| {
            let own = t.window;
            let mut view = visual(t, own);
            let pending = |t: &Terminal| {
                t.backend
                    .read_with(&t.cx, |b, _| b.chart_pointer_guard.waiting(own.into()))
            };
            hover(t, own);
            edit(t, own, true);
            edit(t, own, false);
            assert!(pending(t).is_some());
            let at = strip(&mut view, "toolbar-size-caption");
            view.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
            assert!(pending(t).is_none());
            view.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
            bind(t, KeySlot::CancelBuy, BINDING);
            assert!(key(t, own, BINDING, false));
            accepted(1, CHART, "CancelMarketBuys");
        },
    );
}

/// The native top resize band overlaps the header. Let Windows see the
/// press but hide the underlying picker, including its release handler.
#[cfg(target_os = "windows")]
#[test]
fn top_resize_press_does_not_open_the_core_picker() {
    run(
        concat!(
            module_path!(),
            "::top_resize_press_does_not_open_the_core_picker"
        ),
        false,
        |t| {
            let own = t.window;
            let mut view = visual(t, own);
            edit(t, own, true);
            let core = view.debug_bounds("core").unwrap();
            let at = point(core.center().x, core.top() + px(0.5));
            inert(t, |_| {
                view.update(|w, cx| {
                    let result = w.dispatch_event(
                        PlatformInput::MouseDown(MouseDownEvent {
                            position: at,
                            button: MouseButton::Left,
                            click_count: 1,
                            ..Default::default()
                        }),
                        cx,
                    );
                    assert!(result.propagate && !result.default_prevented, "{at:?}");
                });
                view.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
            });
            t.with_shell(|s, _, _| assert!(!s.header_core_selector_open));
            edit(t, own, false);
            view.simulate_click(at, Modifiers::none());
            t.settle();
            t.with_shell(|s, _, _| assert!(s.header_core_selector_open));
        },
    );
}

/// A command may run on down, on release, on the second click or in a capture listener.
/// Verify the events themselves are spent even where a synthetic account cannot trade.
pub(super) fn gestures(view: &mut VisualTestContext, position: Point<Pixels>, label: &str) {
    view.update(|w, cx| {
        let mut send = |event| {
            let result = w.dispatch_event(event, cx);
            assert!(
                !result.propagate && result.default_prevented,
                "unblocked {label} at {position:?}"
            );
        };
        for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
            for (click_count, drag) in [(1, false), (2, false), (1, true)] {
                send(PlatformInput::MouseDown(MouseDownEvent {
                    position,
                    button,
                    click_count,
                    ..Default::default()
                }));
                let mut end = position;
                if drag {
                    end.y += px(14.);
                    send(PlatformInput::MouseMove(MouseMoveEvent {
                        position: end,
                        pressed_button: Some(button),
                        ..Default::default()
                    }));
                }
                send(PlatformInput::MouseUp(MouseUpEvent {
                    position: end,
                    button,
                    click_count,
                    ..Default::default()
                }));
            }
        }
        for modifiers in [Modifiers::none(), Modifiers::control()] {
            send(PlatformInput::ScrollWheel(ScrollWheelEvent {
                position,
                modifiers,
                delta: ScrollDelta::Lines(point(0., 1.)),
                ..Default::default()
            }));
        }
        send(PlatformInput::Pinch(PinchEvent {
            position,
            delta: 0.1,
            ..Default::default()
        }));
    });
}

/// Probe the controls at their current painted positions.
pub(super) fn frame(view: &mut VisualTestContext) -> Vec<(bool, bool)> {
    let positions = frame_controls(view);
    probe_frame(view, positions)
}

/// Read geometry before replay. GPUI retains hitboxes during a cache hit but
/// debug selectors are available only on a fresh paint.
fn frame_controls(view: &mut VisualTestContext) -> Vec<Point<Pixels>> {
    let title = view
        .debug_bounds("edit-title")
        .expect("visible drag handle");
    assert!(!title.is_empty());
    let mut positions = vec![title.center()];
    if crate::design::show_custom_window_controls() {
        let buttons = view
            .debug_bounds("window-controls")
            .expect("window controls");
        assert!(!buttons.is_empty());
        positions.push(buttons.center());
    }
    positions
}

/// Native Windows drag and button clicks depend on GPUI propagation. The test
/// platform has no window manager, so on platforms with an explicit OS move
/// callback use a secondary press on the title to probe the same capture path.
fn probe_frame(
    view: &mut VisualTestContext,
    mut positions: Vec<Point<Pixels>>,
) -> Vec<(bool, bool)> {
    let area = view.update(|w, _| w.viewport_size());
    let outside = px(-1.);
    let right = area.width + px(1.);
    let bottom = area.height + px(1.);
    let controls = positions.len();
    let top = if cfg!(target_os = "windows") {
        px(1.)
    } else {
        outside
    };
    let mid_x = area.width * 0.5;
    let mid_y = area.height * 0.5;
    positions.extend([
        point(outside, top),
        point(mid_x, top),
        point(right, top),
        point(outside, mid_y),
        point(right, mid_y),
        point(outside, bottom),
        point(mid_x, bottom),
        point(right, bottom),
    ]);
    let button = if cfg!(target_os = "windows") {
        MouseButton::Left
    } else {
        MouseButton::Right
    };
    view.update(|w, cx| {
        let mut controls_state = Vec::new();
        for (index, position) in positions.into_iter().enumerate() {
            let press = w.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    position,
                    button,
                    click_count: 1,
                    ..Default::default()
                }),
                cx,
            );
            // Windows hands a non-client press to the OS only on propagation.
            // GPUI's focusable root can prevent a second focus transfer during
            // bubble. Compare that flag to the same controls before entry.
            assert!(press.propagate, "native press blocked at {position:?}");
            let position = point(position.x + px(0.5), position.y);
            let drag = w.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position,
                    pressed_button: Some(button),
                    ..Default::default()
                }),
                cx,
            );
            // MoonUI's window border stops moves during bubble even when
            // unlocked. Our gate would also prevent the default during capture.
            assert!(!drag.default_prevented, "frame drag spent at {position:?}");
            if index < controls {
                controls_state.push((press.default_prevented, drag.propagate));
            }
            let release = w.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    position,
                    button,
                    click_count: 1,
                    ..Default::default()
                }),
                cx,
            );
            assert!(
                release.propagate && !release.default_prevented,
                "frame release spent at {position:?}"
            );
        }
        controls_state
    })
}

/// Drive ordinary draws with no global refresh. Only the last one matters, once
/// the cache has had a chance to record the controls in their current slots.
fn drawn_controls(view: &mut VisualTestContext) -> [bool; 2] {
    view.update(|w, cx| {
        for _ in 0..3 {
            w.draw(cx).clear();
        }
        cx.take_view_render_counts();
        w.draw(cx).clear();
        let draws = cx.take_view_render_counts();
        ["regions::Header", "ToolbarInputs"]
            .map(|part| draws.iter().any(|(name, n)| name.contains(part) && *n != 0))
    })
}

/// Replaying a cached title skips the paint callbacks that grant native frame access.
/// A lock must affect this window alone and release its regions when editing ends.
#[test]
fn cached_title_keeps_its_pointer_marks_only_in_the_locked_window() {
    run(
        concat!(
            module_path!(),
            "::cached_title_keeps_its_pointer_marks_only_in_the_locked_window"
        ),
        true,
        |t| {
            moon_core::util::time::pin_clock(fixtures::EPOCH_MS);
            let own = t.window;
            let mut view = visual(t, own);
            let mut peer = visual(t, t.peer.as_ref().unwrap().1);
            let positions = frame_controls(&mut view);
            let free = probe_frame(&mut view, positions.clone());
            view.update(|_, cx| cx.set_view_render_tracking(true));
            assert_eq!(drawn_controls(&mut view), [false; 2]);
            edit(t, own, true);
            let drawn = drawn_controls(&mut view);
            assert_eq!(probe_frame(&mut view, positions), free);
            assert_eq!(drawn, [true; 2]);
            assert_eq!(drawn_controls(&mut peer), [false; 2]);
            edit(t, own, false);
            assert_eq!(drawn_controls(&mut view), [false; 2]);
        },
    );
}

/// Pick the last segment, beyond the optional caption and far enough from the divider.
fn strip(view: &mut VisualTestContext, name: &'static str) -> Point<Pixels> {
    let bounds = view
        .debug_bounds(name)
        .unwrap_or_else(|| panic!("missing {name}"));
    point(bounds.right() - px(12.), bounds.center().y)
}

/// Drive both strips in both windows. The peer and the very first click after release
/// must reach the production selection handlers.
#[test]
fn header_strips_are_inert_in_exactly_one_window() {
    run(
        concat!(
            module_path!(),
            "::header_strips_are_inert_in_exactly_one_window"
        ),
        true,
        |t| {
            let own = t.window;
            let peer = t.peer.as_ref().unwrap().1;
            let mut covered = visual(t, own);
            let mut other = visual(t, peer);
            edit(t, own, true);
            let revision = |t: &Terminal| t.backend.read_with(&t.cx, |b, _| b.order_size_rev);
            for name in ["toolbar-size-caption", "toolbar-sell-caption"] {
                let at = strip(&mut covered, name);
                inert(t, |_| gestures(&mut covered, at, name));
                let before = revision(t);
                let at = strip(&mut other, name);
                other.simulate_click(at, Modifiers::none());
                t.settle();
                assert_ne!(before, revision(t), "peer {name}");
            }

            edit(t, own, false);
            for name in ["toolbar-size-caption", "toolbar-sell-caption"] {
                let before = revision(t);
                let at = strip(&mut covered, name);
                covered.simulate_click(at, Modifiers::none());
                t.settle();
                assert_ne!(before, revision(t), "released {name}");
            }
        },
    );
}

/// The same click that is spent in one header must open the corresponding
/// picker in its neighbour. Start an edit on that popup too to verify cleanup.
#[test]
fn metric_selectors_and_coin_field_have_live_targets() {
    use crate::controls::TradeMetric;
    use moon_core::feed::ClientSettingsEdit;
    run(
        concat!(
            module_path!(),
            "::metric_selectors_and_coin_field_have_live_targets"
        ),
        true,
        |t| {
            let own = t.window;
            let (shell, peer) = t.peer.clone().unwrap();
            t.backend.update(&mut t.cx, |b, cx| {
                for (group, id) in [(GROUP, 1), (PEER, 11)] {
                    b.set_active_trade_core(group, id);
                    b.session
                        .store_mut()
                        .core_mut(id)
                        .unwrap()
                        .assets
                        .leverage
                        .insert(CHART.into(), 7);
                    b.edit_group_exit(group, ClientSettingsEdit::PanicIfPriceDrop(true));
                }
                cx.notify();
            });
            t.settle();
            let mut covered = visual(t, own);
            let mut other = visual(t, peer);
            edit(t, own, true);
            for (name, metric) in [
                ("toolbar-lev", Some(TradeMetric::Lev)),
                ("toolbar-tp", Some(TradeMetric::Tp)),
                ("toolbar-sl", Some(TradeMetric::Sl)),
                ("core", None),
                ("coin-field", None),
            ] {
                let at = covered.debug_bounds(name).expect(name).center();
                inert(t, |_| gestures(&mut covered, at, name));
                t.with_shell(|s, w, _| {
                    assert!(
                        s.open_metric_popup.is_none()
                            && !s.header_core_selector_open
                            && !w.is_text_input_active(),
                        "{name}"
                    );
                });
                let at = other.debug_bounds(name).expect(name).center();
                hover(t, peer);
                other.simulate_click(at, Modifiers::none());
                t.settle();
                if let Some(metric) = metric {
                    assert_eq!(
                        shell.read_with(&t.cx, |s, _| s
                            .open_metric_popup
                            .as_ref()
                            .map(|p| p.metric)),
                        Some(metric),
                        "{name}"
                    );
                    if metric == TradeMetric::Lev {
                        take_sent_core_commands();
                        let apply = other.debug_bounds("toolbar-lev-apply").unwrap().center();
                        other.simulate_click(apply, Modifiers::none());
                        accepted(11, CHART, "SetLeverage");
                    }
                } else if name == "core" {
                    assert!(shell.read_with(&t.cx, |s, _| s.header_core_selector_open));
                } else {
                    assert!(other.update(|w, _| w.is_text_input_active()), "{name}");
                }
                edit(t, peer, true);
                assert!(shell.read_with(&t.cx, |s, _| s.open_metric_popup.is_none()
                    && !s.header_core_selector_open));
                edit(t, peer, false);
            }
        },
    );
}

/// GPUI prepares the chart's text pass even without a GPU. Require every
/// published rectangle and the corresponding real button in both windows.
#[test]
fn chart_caption_commands_are_local_to_their_view() {
    use moon_core_settings::{SharedConfig, core_config_from_proto};
    run(
        concat!(
            module_path!(),
            "::chart_caption_commands_are_local_to_their_view"
        ),
        true,
        |t| {
            let own = t.window;
            let peer = t.peer.as_ref().unwrap().1;
            t.backend.update(&mut t.cx, |b, cx| {
                for id in [1, 11] {
                    b.session.store_mut().core_mut(id).unwrap().core_config =
                        Some(core_config_from_proto(&SharedConfig::default()));
                }
                cx.notify();
            });
            t.settle();
            let chart = |t: &Terminal, handle, core| {
                detached::chart_at(t, handle, core, CHART);
                t.backend.read_with(&t.cx, |b, _| {
                    b.hovered_chart.as_ref().unwrap().upgrade().unwrap()
                })
            };
            let pane = chart(t, own, 1);
            let other_pane = chart(t, peer, 11);
            let mut view = visual(t, own);
            let mut other = visual(t, peer);
            edit(t, own, true);
            let eye = |t: &Terminal| pane.read_with(&t.cx, |p, cx| p.eye_for(1, CHART, cx));
            let peer_eye =
                |t: &Terminal| other_pane.read_with(&t.cx, |p, cx| p.eye_for(11, CHART, cx));
            for (name, sent) in [
                ("chart-action-PanicSell", "PanicSellMarket"),
                ("chart-action-CancelBuy", "CancelMarketBuys"),
                ("chart-action-Favorite", "SetFavMarket"),
                ("chart-action-AutoFigures", ""),
                ("chart-action-TempBan", ""),
            ] {
                let at = view.debug_bounds(name).expect(name).center();
                let shown = eye(t);
                inert(t, |_| gestures(&mut view, at, name));
                assert_eq!(eye(t), shown, "{name}");
                assert!(
                    !own.read_with(&t.cx, |root, _| root.has_active_context_menu())
                        .unwrap()
                );
                let other_shown = peer_eye(t);
                let at = other.debug_bounds(name).expect(name).center();
                other.simulate_mouse_move(at, None, Modifiers::none());
                other.simulate_click(at, Modifiers::none());
                t.settle();
                match name {
                    "chart-action-AutoFigures" => assert_ne!(peer_eye(t), other_shown),
                    "chart-action-TempBan" => assert!(
                        peer.read_with(&t.cx, |root, _| root.has_active_context_menu())
                            .unwrap()
                    ),
                    "chart-action-Favorite" => accepted(11, "XALPHA", sent),
                    _ => accepted(11, CHART, sent),
                }
            }
            edit(t, own, false);
            assert!(
                peer.read_with(&t.cx, |root, _| root.has_active_context_menu())
                    .unwrap()
            );
            edit(t, peer, true);
            assert!(
                !peer
                    .read_with(&t.cx, |root, _| root.has_active_context_menu())
                    .unwrap()
            );
        },
    );
}

/// The covered chart must never reacquire the pointer, even when a drag crosses it.
#[test]
fn chart_and_workspace_stop_pointer_input_but_leave_the_frame_free() {
    run(
        concat!(
            module_path!(),
            "::chart_and_workspace_stop_pointer_input_but_leave_the_frame_free"
        ),
        true,
        |t| {
            let own = t.window;
            let peer = t.peer.as_ref().unwrap().1;
            let mut view = visual(t, own);
            let free = frame(&mut view);
            hover(t, own);
            let chart = detached::chart_at(t, own, 1, CHART);
            t.settle();
            let pane = t.backend.read_with(&t.cx, |b, _| {
                b.hovered_chart.as_ref().unwrap().upgrade().unwrap()
            });
            view.simulate_mouse_down(chart, MouseButton::Left, Modifiers::none());
            assert!(pane.read_with(&t.cx, |p, _| p.last_press_count().is_some()));
            edit(t, own, true);
            inert(t, |t| {
                view.simulate_mouse_up(chart, MouseButton::Left, Modifiers::none());
                for at in [chart, point(px(80.), px(82.)), point(px(1520.), px(630.))] {
                    gestures(&mut view, at, "workspace");
                }
                assert!(t.backend.read_with(&t.cx, |b, _| b.hovered_chart.is_none()));
                assert!(pane.read_with(&t.cx, |p, _| p.last_press_count().is_none()));
            });
            assert_eq!(frame(&mut view), free);
            hover(t, peer);
            let mut other = visual(t, peer);
            let peer_chart = detached::chart_at(t, peer, 11, CHART);
            other.simulate_click(peer_chart, Modifiers::none());
            t.backend.read_with(&t.cx, |b, cx| {
                let peer_pane = b.hovered_chart.as_ref().unwrap().upgrade().unwrap();
                assert_ne!(pane.entity_id(), peer_pane.entity_id());
                assert!(peer_pane.read(cx).last_press_count().is_some());
            });
        },
    );
}
