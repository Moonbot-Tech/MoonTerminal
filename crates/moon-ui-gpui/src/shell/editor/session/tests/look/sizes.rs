//! Exercise the real segments and inline editor against a synthetic order-size resolver.

use super::*;
use crate::{
    design::window_look::Look,
    hotkeys::{self, HotkeyAction},
};
use gpui::{
    Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, ScrollDelta, ScrollWheelEvent, point, px,
    size,
};
use moon_core::config::{KeySlot, LiteCfg};

/// The amount a click would submit, resolved by the order path without sending an order.
fn next(t: &Terminal) -> f64 {
    t.backend.read_with(&t.cx, |b, _| {
        b.manual()
            .manual_order_size_base(1, MARKET, 100.)
            .expect("priced fixture")
            .1
    })
}

/// The last visible cell sits against the right edge, independently of any optional caption.
fn last_cell(v: &mut VisualTestContext) -> gpui::Point<gpui::Pixels> {
    let strip = v
        .debug_bounds("toolbar-size-caption")
        .expect("visible size");
    let zoom = v.update(|w, _| w.content_zoom());
    point(strip.right() - px(12.), strip.center().y).map(|p| p * zoom)
}

/// Measure one equal-width cell by showing a second identical digit count. The
/// caption is outside the segments, so dividing the whole section would miss.
fn substituted_double_click(t: &mut Terminal, cell: usize, scale: Option<f32>) {
    t.cx.update(|app| crate::startup::boot::install_key_interceptor(&t.backend, app));
    let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
    v.simulate_resize(size(px(3800.), px(1600.)));
    let values = [100., 200., 300., 400., 500., 600.];
    t.backend.update(&mut t.cx, |b, c| {
        b.window_looks
            .entry(GROUP.into())
            .or_default()
            .set(WorkspaceMode::Classic, Look::new(None, scale));
        b.bar_cache.invalidate(GROUP);
        b.layout.lite_by_group.insert(
            GROUP.into(),
            LiteCfg {
                on: true,
                size_buttons: 2,
                sell_buttons: 0,
                ..Default::default()
            },
        );
        b.layout.lite_silence_by_group.insert(GROUP.into(), false);
        for (slot, amount) in values.into_iter().enumerate() {
            b.set_order_size_value(GROUP, slot, amount);
        }
        b.set_order_size_sel(GROUP, 0);
        c.notify();
    });
    t.settle();
    let pair = v.debug_bounds("toolbar-size-caption").expect("two sizes");
    t.backend.update(&mut t.cx, |b, c| {
        b.bar_cache.invalidate(GROUP);
        b.layout
            .lite_by_group
            .get_mut(GROUP)
            .expect("Lite")
            .size_buttons = 3;
        c.notify();
    });
    t.settle();
    v.simulate_keystrokes("f6");
    v.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("f6").expect("F6"),
    });
    t.settle();
    assert_eq!(next(t), 600., "F6 at {scale:?}");
    let strip = v.debug_bounds("toolbar-size-caption").expect("three sizes");
    let width = strip.size.width - pair.size.width;
    assert!(width > px(0.));
    let zoom = v.update(|w, _| w.content_zoom());
    assert_eq!(zoom, scale.unwrap_or(1.));
    let position = point(
        strip.right() - width * (2.5 - cell as f32),
        strip.center().y,
    )
    .map(|p| p * zoom);
    let slot = cell;
    v.simulate_mouse_move(position, None, Modifiers::none());
    for click_count in [1, 2] {
        v.simulate_event(MouseDownEvent {
            position,
            button: MouseButton::Left,
            click_count,
            ..Default::default()
        });
        v.simulate_event(MouseUpEvent {
            position,
            button: MouseButton::Left,
            click_count,
            ..Default::default()
        });
        t.settle();
        assert_eq!(next(t), values[slot], "cell {cell} at {zoom}x");
    }
    let target = t.with_shell(|s, _, _| s.size_edit.as_ref().map(|(_, cell)| cell.index));
    assert!(v.update(|w, _| w.is_text_input_active()));
    v.simulate_keystrokes("ctrl-a");
    v.simulate_input("725");
    v.simulate_keystrokes("enter");
    t.settle();
    let mut expected = values;
    expected[slot] = 725.;
    let written = t
        .backend
        .read_with(&t.cx, |b, _| b.write_aligned_order_sizes(GROUP));
    assert_eq!(
        (target, written),
        (Some(slot), (expected, slot)),
        "cell {cell} at {zoom}x"
    );
    t.with_shell(|s, _, _| assert!(s.size_edit.is_none()));
    assert_eq!(next(t), 725.);
}

/// A first click on F1 must keep F1 at the left edge for the second click.
#[test]
fn substituted_first_cell_keeps_its_address_through_both_clicks() {
    run(
        concat!(
            module_path!(),
            "::substituted_first_cell_keeps_its_address_through_both_clicks"
        ),
        |t| substituted_double_click(t, 0, None),
    );
}

/// A middle click has a neighbour on either side that must not receive the edit.
#[test]
fn substituted_middle_cell_keeps_its_address_through_both_clicks() {
    run(
        concat!(
            module_path!(),
            "::substituted_middle_cell_keeps_its_address_through_both_clicks"
        ),
        |t| substituted_double_click(t, 1, None),
    );
}

/// Start a fresh window at double zoom so a prior input cannot own its F6 press.
#[test]
fn scaled_first_cell_keeps_its_address_through_both_clicks() {
    run(
        concat!(
            module_path!(),
            "::scaled_first_cell_keeps_its_address_through_both_clicks"
        ),
        |t| substituted_double_click(t, 0, Some(2.)),
    );
}

/// Exercise the middle cell under the same device-to-window conversion as the first.
#[test]
fn scaled_middle_cell_keeps_its_address_through_both_clicks() {
    run(
        concat!(
            module_path!(),
            "::scaled_middle_cell_keeps_its_address_through_both_clicks"
        ),
        |t| substituted_double_click(t, 1, Some(2.)),
    );
}

/// Function keys are available even during typing. Changing the selected amount must
/// leave the one-cell input on its original slot until Blur or Enter ends that edit.
#[test]
fn preset_look_size_hotkey_during_input_keeps_the_edited_slot() {
    run(
        concat!(
            module_path!(),
            "::preset_look_size_hotkey_during_input_keeps_the_edited_slot"
        ),
        |t| {
            t.cx.update(|app| crate::startup::boot::install_key_interceptor(&t.backend, app));
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            v.simulate_resize(size(px(2300.), px(1300.)));
            t.backend.update(&mut t.cx, |b, c| {
                b.window_looks
                    .entry(GROUP.into())
                    .or_default()
                    .set(WorkspaceMode::Classic, Look::new(None, Some(1.25)));
                b.bar_cache.invalidate(GROUP);
                b.layout.lite_by_group.insert(
                    GROUP.into(),
                    LiteCfg {
                        on: true,
                        size_buttons: 1,
                        ..Default::default()
                    },
                );
                b.layout.lite_silence_by_group.insert(GROUP.into(), false);
                b.set_order_size_value(GROUP, 2, 300.);
                b.set_order_size_value(GROUP, 4, 500.);
                b.set_order_size_sel(GROUP, 2);
                c.notify();
            });
            t.settle();
            let position = last_cell(&mut v);
            v.simulate_mouse_move(position, None, Modifiers::none());
            v.simulate_event(MouseDownEvent {
                position,
                button: MouseButton::Left,
                click_count: 2,
                ..Default::default()
            });
            v.simulate_event(MouseUpEvent {
                position,
                button: MouseButton::Left,
                click_count: 2,
                ..Default::default()
            });
            t.settle();
            assert!(v.update(|w, _| w.is_text_input_active()));
            v.simulate_keystrokes("f5");
            t.settle();
            assert_eq!(next(t), 500.);
            assert!(
                v.update(|w, _| w.is_text_input_active()),
                "F5 unmounted the slot 3 input"
            );
            v.simulate_keystrokes("ctrl-a");
            v.simulate_input("725");
            v.simulate_keystrokes("enter");
            t.settle();
            let (values, selected) = t
                .backend
                .read_with(&t.cx, |b, _| b.write_aligned_order_sizes(GROUP));
            assert_eq!((values[2], values[4], selected), (725., 500., 4));
            assert_eq!(next(t), 500.);
            t.with_shell(|s, _, _| assert!(s.size_edit.is_none()));
        },
    );
}

/// Exercise all 36 last-cell mappings both unrestricted and with only the exact
/// extra slots granted. Check the next order through clicks, wheel and text input.
#[test]
fn preset_look_size_click_wheel_and_inline_use_the_painted_slot() {
    run(
        concat!(
            module_path!(),
            "::preset_look_size_click_wheel_and_inline_use_the_painted_slot"
        ),
        |t| {
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            v.simulate_resize(size(px(3800.), px(1600.)));
            let read = |t: &Terminal| {
                t.backend
                    .read_with(&t.cx, |b, _| b.write_aligned_order_sizes(GROUP))
            };
            let values = [100., 200., 300., 400., 500., 600.];
            t.backend.update(&mut t.cx, |b, c| {
                b.window_looks
                    .entry(GROUP.into())
                    .or_default()
                    .set(WorkspaceMode::Classic, Look::new(None, Some(2.)));
                c.notify();
            });
            t.settle();
            for silence in [false, true] {
                for selected in 0..6 {
                    for count in 1..=6 {
                        // End the previous hover before installing a different count.
                        v.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::none());
                        let slot = selected.max(count - 1);
                        t.backend.update(&mut t.cx, |b, c| {
                            b.layout.lite_silence_by_group.insert(GROUP.into(), silence);
                            b.set_own_button_slots(
                                GROUP,
                                [selected, slot]
                                    .into_iter()
                                    .filter(|&i| silence && i >= count)
                                    .map(KeySlot::OrderSize),
                            );
                            b.bar_cache.invalidate(GROUP);
                            b.layout.lite_by_group.insert(
                                GROUP.into(),
                                LiteCfg {
                                    on: true,
                                    size_buttons: count,
                                    sell_buttons: 0,
                                    ..Default::default()
                                },
                            );
                            for (i, amount) in values.into_iter().enumerate() {
                                b.set_order_size_value(GROUP, i, amount);
                            }
                            b.set_order_size_sel(GROUP, selected);
                            c.notify();
                        });
                        t.settle();
                        t.backend.read_with(&t.cx, |b, _| {
                            for i in 0..6 {
                                assert_eq!(
                                    b.hotkey_silenced(GROUP, HotkeyAction::OrderSize(i)),
                                    silence && i >= count && i != selected && i != slot,
                                    "count={count} selected={selected} slot={slot} key={i}"
                                );
                            }
                        });
                        assert_eq!(next(t), values[selected]);
                        let position = last_cell(&mut v);
                        v.simulate_mouse_move(position, None, Modifiers::none());
                        v.simulate_click(position, Modifiers::none());
                        t.settle();
                        assert_eq!(read(t), (values, slot), "count={count} selected={selected}");
                        assert_eq!(next(t), values[slot]);
                        let position = last_cell(&mut v);
                        v.simulate_event(ScrollWheelEvent {
                            position,
                            modifiers: Modifiers {
                                control: true,
                                ..Default::default()
                            },
                            delta: ScrollDelta::Lines(point(0., 1.)),
                            ..Default::default()
                        });
                        t.settle();
                        let mut stepped = values;
                        stepped[slot] += 100.;
                        assert_eq!(read(t), (stepped, slot));
                        assert_eq!(next(t), stepped[slot]);
                        let position = last_cell(&mut v);
                        v.simulate_event(MouseDownEvent {
                            position,
                            button: MouseButton::Left,
                            click_count: 2,
                            ..Default::default()
                        });
                        v.simulate_event(MouseUpEvent {
                            position,
                            button: MouseButton::Left,
                            click_count: 2,
                            ..Default::default()
                        });
                        t.settle();
                        t.with_shell(|s, _, cx| {
                            assert_eq!(
                                s.size_edit.as_ref().map(|(_, cell)| cell.index),
                                Some(slot)
                            );
                            assert_eq!(
                                s.size_input.read(cx).value().to_string(),
                                stepped[slot].to_string()
                            );
                        });
                        v.simulate_keystrokes("ctrl-a");
                        v.simulate_input("875");
                        v.simulate_keystrokes("enter");
                        t.settle();
                        stepped[slot] = 875.;
                        assert_eq!(read(t), (stepped, slot));
                        assert_eq!(next(t), 875.);
                    }
                }
            }
            t.backend.update(&mut t.cx, |b, _| {
                b.set_own_button_slots(GROUP, std::iter::empty())
            });
            // Full mode has no hidden key bindings. No visual mapping may renumber an F-key.
            for slot in 0..6 {
                t.backend.update(&mut t.cx, |b, c| {
                    b.bar_cache.invalidate(GROUP);
                    b.layout
                        .lite_by_group
                        .insert(GROUP.into(), LiteCfg::default());
                    assert!(hotkeys::apply(
                        HotkeyAction::OrderSize(slot),
                        b,
                        c,
                        GROUP,
                        crate::shell::own_button::Origin::Key(hotkeys::KeyAim {
                            target: None,
                            active_core: Some(1),
                        })
                    ));
                });
                assert_eq!(read(t).1, slot);
                assert_eq!(next(t), read(t).0[slot]);
            }
        },
    );
}

/// A late shortcut in a common-scale Lite window must reveal its value and keep the input on it.
#[test]
fn common_size_window_follows_the_shortcut_and_keeps_a_late_input() {
    run(
        concat!(
            module_path!(),
            "::common_size_window_follows_the_shortcut_and_keeps_a_late_input"
        ),
        |t| {
            t.cx.update(|app| crate::startup::boot::install_key_interceptor(&t.backend, app));
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            v.simulate_resize(size(px(1900.), px(900.)));
            t.backend.update(&mut t.cx, |b, c| {
                b.bar_cache.invalidate(GROUP);
                b.layout.lite_by_group.insert(
                    GROUP.into(),
                    LiteCfg {
                        on: true,
                        size_buttons: 3,
                        ..Default::default()
                    },
                );
                b.layout.lite_silence_by_group.insert(GROUP.into(), false);
                for (slot, value) in [100., 200., 300., 400., 500., 600.].into_iter().enumerate() {
                    b.set_order_size_value(GROUP, slot, value);
                }
                b.set_order_size_sel(GROUP, 0);
                c.notify();
            });
            t.settle();
            v.simulate_keystrokes("f6");
            t.settle();
            assert_eq!(next(t), 600.);
            let position = last_cell(&mut v);
            v.simulate_mouse_move(position, None, Modifiers::none());
            v.simulate_event(MouseDownEvent {
                position,
                button: MouseButton::Left,
                click_count: 2,
                ..Default::default()
            });
            v.simulate_event(MouseUpEvent {
                position,
                button: MouseButton::Left,
                click_count: 2,
                ..Default::default()
            });
            t.settle();
            t.with_shell(|s, _, cx| {
                assert_eq!(s.size_edit.as_ref().map(|(_, cell)| cell.index), Some(5));
                assert_eq!(s.size_input.read(cx).value().to_string(), "600");
            });
            v.simulate_keystrokes("f1");
            t.settle();
            assert!(v.update(|w, _| w.is_text_input_active()));
            v.simulate_keystrokes("ctrl-a");
            v.simulate_input("750");
            v.simulate_keystrokes("enter");
            t.settle();
            assert_eq!(next(t), 100.);
            v.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::none());
            t.settle();
            let position = last_cell(&mut v);
            v.simulate_click(position, Modifiers::none());
            t.settle();
            assert_eq!(next(t), 300.);
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.write_aligned_order_sizes(GROUP).0[5]),
                750.
            );
        },
    );
}
