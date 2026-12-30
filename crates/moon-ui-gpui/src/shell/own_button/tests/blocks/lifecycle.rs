//! A retained panel must follow the live command address without accepting old pointer hits.

use std::{cell::Cell, rc::Rc};

use gpui::MouseButton;

use super::super::destinations;
use super::*;
use crate::test_support::HOVERED;

const CHANGED: &str = "The target or settings changed. Nothing was sent.";

/// A pending click must not survive a change of authority, with or without a repaint.
fn interrupted(t: &mut Terminal, change: impl FnOnce(&mut Terminal)) {
    let (mut v, at) = aim(t, BUTTON);
    take_sent_core_commands();
    hotkeys::WARNED.take();
    v.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    change(t);
    v.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    t.cx.run_until_parked();
    let sent = take_sent_core_commands();
    assert!(sent.is_empty(), "a stale hit sent {sent:?}");
}

/// A focused card used to turn the release of the Live shortcut into a second order.
#[test]
fn space_after_a_pointer_order_only_toggles_live() {
    terminal(
        concat!(
            module_path!(),
            "::space_after_a_pointer_order_only_toggles_live"
        ),
        |t| {
            install(t, ButtonAction::Key(K::NewLong), false);
            HOVERED.set(Some(t.window.window_id()));
            tap(t, BUTTON);
            t.settle();
            destinations::hover(t, A_MARKET);
            let before = t.backend.read_with(&t.cx, |b, _| b.follow);
            event(t, |w, c| {
                w.dispatch_event(
                    PlatformInput::KeyDown(KeyDownEvent {
                        keystroke: Keystroke::parse("space").unwrap(),
                        is_held: false,
                        prefer_character_input: false,
                    }),
                    c,
                );
                for key in ["space", "enter"] {
                    w.dispatch_event(
                        PlatformInput::KeyUp(gpui::KeyUpEvent {
                            keystroke: Keystroke::parse(key).unwrap(),
                        }),
                        c,
                    );
                }
            });
            assert_ne!(before, t.backend.read_with(&t.cx, |b, _| b.follow));
            assert!(accepted(1, A_MARKET, "PlaceOrder").contains("short: false"));
        },
    );
}

/// Force a real command through a row. A repaint, a focus transfer or a second market
/// cannot reinterpret the activation captured on mouse-down.
#[test]
fn own_row_keeps_its_press_and_the_half_second_panic_guard() {
    use moon_core::config::presets::{
        edit::bars::{self as edit, BarOp, Source},
        sections::bars::{self, BarId},
    };
    terminal(
        concat!(
            module_path!(),
            "::own_row_keeps_its_press_and_the_half_second_panic_guard"
        ),
        |t| {
            let link = install(t, ButtonAction::Key(K::NewLong), true);
            let mut rows = bars::derive(&|_| false, 2, 0);
            edit::apply(
                &mut rows,
                &BarOp::Place {
                    source: Source::Button(link),
                    row: BarId::Trading,
                    index: 0,
                },
                52,
            )
            .unwrap();
            t.backend.update(&mut t.cx, |b, cx| {
                assert!(b.install_bars(GROUP, PresetMode::Manual, Some(rows), cx));
            });
            t.settle();
            let row = "own-row-own.button";
            HOVERED.set(Some(t.window.window_id()));
            destinations::hover(t, A_MARKET);
            destinations::rest(t);
            t.settle();
            let (mut v, at) = aim(t, row);
            take_sent_core_commands();
            v.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
            assign(t, link, ButtonAction::Key(K::NewShort));
            v.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
            t.settle();
            assert!(take_sent_core_commands().is_empty());
            assign(t, link, ButtonAction::Key(K::NewLong));
            tap(t, row);
            t.settle();
            destinations::hover(t, A_MARKET);
            let before = t.backend.read_with(&t.cx, |b, _| b.follow);
            v.simulate_keystrokes("space");
            t.settle();
            assert_ne!(before, t.backend.read_with(&t.cx, |b, _| b.follow));
            assert!(accepted(1, A_MARKET, "PlaceOrder").contains("short: false"));
            t.backend
                .update(&mut t.cx, |b, _| orders(b, 1, A_MARKET, true));
            assign(t, link, ButtonAction::Key(K::PanicSell));
            destinations::hover(t, A_MARKET);
            destinations::rest(t);
            t.settle();
            tap(t, row);
            assert!(accepted(1, A_MARKET, "PanicSellMarket").contains("on: false"));
            destinations::hover(t, B_MARKET);
            destinations::rest(t);
            t.settle();
            assert_eq!(shown(t, "Button").reach, "XBETA");
            tap(t, row);
            assert!(take_sent_core_commands().is_empty());
            assert!(
                !t.backend
                    .read_with(&t.cx, |b, _| b.is_panic_armed(2, B_MARKET))
            );
            // Panic presses use std::time::Instant across the button and key paths.
            std::thread::sleep(std::time::Duration::from_millis(510));
            tap(t, row);
            assert!(accepted(2, B_MARKET, "PanicSellMarket").contains("on: true"));
            assert!(
                t.backend
                    .read_with(&t.cx, |b, _| b.is_panic_armed(2, B_MARKET))
            );
        },
    );
}

/// The button receives Tab focus in the live dock. Space belongs exclusively to
/// that button through repeats and release, even over a chart that accepts Live.
#[test]
fn tab_then_held_space_places_one_order_without_toggling_live() {
    terminal(
        concat!(
            module_path!(),
            "::tab_then_held_space_places_one_order_without_toggling_live"
        ),
        |t| {
            install(t, ButtonAction::Key(K::NewLong), false);
            HOVERED.set(Some(t.window.window_id()));
            destinations::hover(t, A_MARKET);
            let panel_focus = panel(t, "Button").read_with(&t.cx, gpui::Focusable::focus_handle);
            event(t, |w, c| {
                w.dispatch_event(
                    PlatformInput::KeyDown(KeyDownEvent {
                        keystroke: Keystroke::parse("tab").unwrap(),
                        is_held: false,
                        prefer_character_input: false,
                    }),
                    c,
                );
                let mut seen = Vec::new();
                while !panel_focus.contains_focused(w, c) || panel_focus.is_focused(w) {
                    w.focus_next(c);
                    let focus = w.focused(c).expect("a tab stop");
                    assert!(
                        !seen.contains(&focus),
                        "the button is absent from the tab order"
                    );
                    seen.push(focus);
                }
            });
            t.settle();
            let before = t.backend.read_with(&t.cx, |b, _| b.follow);
            take_sent_core_commands();
            event(t, |w, c| {
                for is_held in [false, true, true] {
                    w.dispatch_event(
                        PlatformInput::KeyDown(KeyDownEvent {
                            keystroke: Keystroke::parse("space").unwrap(),
                            is_held,
                            prefer_character_input: false,
                        }),
                        c,
                    );
                }
                w.dispatch_event(
                    PlatformInput::KeyUp(gpui::KeyUpEvent {
                        keystroke: Keystroke::parse("space").unwrap(),
                    }),
                    c,
                );
            });
            t.cx.run_until_parked();
            assert!(accepted(1, A_MARKET, "PlaceOrder").contains("short: false"));
            assert_eq!(before, t.backend.read_with(&t.cx, |b, _| b.follow));
        },
    );
}

/// A stationary pointer keeps GPUI's visible tooltip view across changing order snapshots.
#[test]
fn an_open_panic_tooltip_tracks_the_next_direction_without_pointer_motion() {
    terminal(
        concat!(
            module_path!(),
            "::an_open_panic_tooltip_tracks_the_next_direction_without_pointer_motion"
        ),
        |t| {
            t.backend
                .update(&mut t.cx, |b, _| orders(b, 1, A_MARKET, true));
            install(t, ButtonAction::Key(K::PanicSell), false);
            HOVERED.set(Some(t.window.window_id()));
            let (mut v, _) = aim(t, BUTTON);
            let draw = |v: &mut VisualTestContext| {
                v.update(|w, c| {
                    w.refresh();
                    let _ = w.draw(c);
                })
            };
            draw(&mut v);
            t.cx.executor()
                .advance_clock(std::time::Duration::from_millis(900));
            draw(&mut v);
            let old = "value-tooltip:Stop Panic · XALPHA · CORE_A";
            assert!(v.debug_bounds(old).is_some());
            t.backend.update(&mut t.cx, |b, cx| {
                orders(b, 1, A_MARKET, false);
                cx.notify();
            });
            t.settle();
            draw(&mut v);
            assert!(!shown(t, "Button").pressed);
            assert!(v.debug_bounds(old).is_none());
            assert!(
                v.debug_bounds("value-tooltip:Panic Sell · XALPHA · CORE_A")
                    .is_some()
            );
        },
    );
}

/// GPUI keeps the pending down by element id. Rebuilding the listener must never reprice it.
#[test]
fn repainted_size_and_side_cannot_replace_the_mouse_down_command() {
    terminal(
        concat!(
            module_path!(),
            "::repainted_size_and_side_cannot_replace_the_mouse_down_command"
        ),
        |t| {
            let id = install(t, ButtonAction::Key(K::NewLong), false);
            let old = shown(t, "Button");
            interrupted(t, |t| {
                t.backend.update(&mut t.cx, |b, cx| {
                    b.set_order_size_value(GROUP, b.write_aligned_order_sizes(GROUP).1, 142.5);
                    cx.notify();
                });
                t.settle();
                assert_ne!(shown(t, "Button"), old);
            });
            assert_eq!(hotkeys::WARNED.take(), [CHANGED]);
            interrupted(t, |t| {
                assign(t, id, ButtonAction::Key(K::NewShort));
            });
            assert_eq!(hotkeys::WARNED.take(), [CHANGED]);
            tap(t, BUTTON);
            let order = accepted(1, A_MARKET, "PlaceOrder");
            assert!(
                order.contains("short: true") && order.contains("size: 142.5,"),
                "{order}"
            );
        },
    );
}

/// A newly disabled face must explain the refusal, but a toggle applied elsewhere is satisfied.
#[test]
fn release_on_a_disabled_face_warns_and_an_applied_toggle_is_quiet() {
    terminal(
        concat!(
            module_path!(),
            "::release_on_a_disabled_face_warns_and_an_applied_toggle_is_quiet"
        ),
        |t| {
            let id = install(t, ButtonAction::Key(K::SellsToRect), false);
            interrupted(t, |t| {
                press(t, K::SellsToRect, false);
                t.settle();
                assert!(shown(t, "Button").pressed);
            });
            assert!(hotkeys::WARNED.take().is_empty());
            assert!(t.backend.read_with(&t.cx, |b, _| b.sells_zone_armed()));
            assign(t, id, ButtonAction::Key(K::NewLong));
            interrupted(t, |t| {
                t.backend.update(&mut t.cx, |b, cx| {
                    Arc::make_mut(&mut b.presets.library)
                        .change(id, OwnBlock::Button(Button::default()))
                        .unwrap();
                    cx.notify();
                });
                t.settle();
                assert!(!shown(t, "Button").enabled());
            });
            assert_eq!(hotkeys::WARNED.take(), [CHANGED]);
            tap(t, BUTTON);
            assert!(hotkeys::WARNED.take().is_empty());
            assert!(take_sent_core_commands().is_empty());
        },
    );
}

/// Changing the marked chart between two rapid clicks must not turn Stop into an arm elsewhere.
#[test]
fn panic_burst_stays_with_the_button_when_the_mark_moves() {
    terminal(
        concat!(
            module_path!(),
            "::panic_burst_stays_with_the_button_when_the_mark_moves"
        ),
        |t| {
            t.backend
                .update(&mut t.cx, |b, _| orders(b, 1, A_MARKET, true));
            install(t, ButtonAction::Key(K::PanicSell), true);
            HOVERED.set(Some(t.window.window_id()));
            let first = repaint(t, |t| {
                destinations::hover(t, A_MARKET);
                destinations::rest(t);
            });
            assert!(first.pressed);
            tap(t, BUTTON);
            assert!(accepted(1, A_MARKET, "PanicSellMarket").contains("on: false"));
            let second = repaint(t, |t| {
                destinations::hover(t, B_MARKET);
                destinations::rest(t);
            });
            assert_eq!(second.reach, "XBETA");
            hotkeys::WARNED.take();
            tap(t, BUTTON);
            assert!(take_sent_core_commands().is_empty());
            assert!(hotkeys::WARNED.take().is_empty());
            t.backend.read_with(&t.cx, |b, _| {
                assert!(!b.is_panic_armed(1, A_MARKET));
                assert!(!b.is_panic_armed(2, B_MARKET));
            });
            // The blocked second click did not start a key burst in the other market.
            let result = t
                .backend
                .update(&mut t.cx, |b, _| b.panic_sell_hotkey(2, B_MARKET.into()));
            assert_eq!(result, moon_app::manual_trading::PanicPress::Accepted);
            assert!(accepted(2, B_MARKET, "PanicSellMarket").contains("on: true"));
        },
    );
}

/// Reusing a just-consumed toggle snapshot must neither reverse it nor report an error.
#[test]
fn another_click_before_the_toggle_repaints_is_quiet() {
    terminal(
        concat!(
            module_path!(),
            "::another_click_before_the_toggle_repaints_is_quiet"
        ),
        |t| {
            for slot in [K::SellsToRect, K::PanicSell] {
                let entry = button(slot);
                let activation = paint(t, &entry);
                hotkeys::WARNED.take();
                click(t, &entry, activation.clone());
                click(t, &entry, activation);
                assert!(face(t, &entry).pressed);
                assert!(hotkeys::WARNED.take().is_empty(), "{slot:?}");
            }
            assert!(accepted(1, A_MARKET, "PanicSellMarket").contains("on: true"));
        },
    );
}

/// A covered tab still advertises a market. The label must repaint when its owner changes.
#[test]
fn covered_button_invalidates_its_tab_when_the_mark_changes() {
    terminal(
        concat!(
            module_path!(),
            "::covered_button_invalidates_its_tab_when_the_mark_changes"
        ),
        |t| {
            use moon_core::config::presets::PresetNode;
            let id = t.backend.update(&mut t.cx, |b, _| {
                Arc::make_mut(&mut b.presets.library)
                    .add(definition(ButtonAction::Key(K::NewLong)))
                    .unwrap()
            });
            let mut blocks = copies::charts(PresetMode::Manual);
            blocks.entries.insert("Button".into(), link(id));
            let mut layout = copies::row(&["ChartTabs", OTHER, "Button"]);
            let PresetNode::Split { children, .. } = &mut layout.center else {
                unreachable!()
            };
            children[2].0 = PresetNode::Tabs {
                panels: vec!["Button".into(), "Log".into()],
                active: Some("Button".into()),
            };
            copies::choose(t, PresetMode::Manual, &layout, blocks);
            HOVERED.set(Some(t.window.window_id()));
            destinations::hover(t, A_MARKET);
            destinations::rest(t);
            t.settle();
            assert_eq!(shown(t, "Button").reach, "XALPHA");
            t.act(|shell, w, cx| {
                shell.dock.update(cx, |dock, app| {
                    assert!(dock.activate_panel_by_name("Log", w, app))
                })
            });
            let owner = panel(t, "Button");
            let notified = Rc::new(Cell::new(false));
            let seen = notified.clone();
            let _watch =
                t.cx.update(|cx| cx.observe(&owner, move |_, _| seen.set(true)));
            destinations::hover(t, B_MARKET);
            destinations::rest(t);
            assert!(notified.get());
            owner.read_with(&t.cx, |p, cx| {
                assert!(!crate::panels::instance::own::slots::visible(
                    owner.entity_id(),
                    cx
                ));
                assert!(moon_ui::Panel::tab_name(p, cx).unwrap().ends_with("XBETA"));
            });
        },
    );
}

/// Editing prevents dispatch, but a missing order must remain visible as the actual refusal.
#[test]
fn preview_explains_the_missing_orders_before_the_editor_lock() {
    terminal(
        concat!(
            module_path!(),
            "::preview_explains_the_missing_orders_before_the_editor_lock"
        ),
        |t| {
            let entry = button(K::JoinSells);
            let absent = face(t, &entry);
            assert!(!absent.enabled());
            let backend = t.backend.clone();
            event(t, |w, c| gate::begin(&backend, w, c, None));
            assert_eq!(face(t, &entry).reason, absent.reason);
            t.backend
                .update(&mut t.cx, |b, _| orders(b, 1, A_MARKET, false));
            disabled(face(t, &entry), "Finish editing the preset first");
            event(t, |w, c| gate::end(&backend, w, c));
        },
    );
}

/// Press on a live order button and change or remove its definition before releasing it.
#[test]
fn another_editor_cannot_redirect_a_pressed_button_or_leave_a_deleted_hit_live() {
    terminal(
        concat!(
            module_path!(),
            "::another_editor_cannot_redirect_a_pressed_button_or_leave_a_deleted_hit_live"
        ),
        |t| {
            let id = install(t, ButtonAction::Key(K::NewLong), false);
            tap(t, BUTTON);
            assert!(accepted(1, A_MARKET, "PlaceOrder").contains("short: false"));
            interrupted(t, |t| {
                t.backend.update(&mut t.cx, |b, _| {
                    Arc::make_mut(&mut b.presets.library)
                        .change(id, definition(ButtonAction::Key(K::NewShort)))
                        .unwrap();
                });
            });
            t.backend.update(&mut t.cx, |_, cx| cx.notify());
            t.settle();
            tap(t, BUTTON);
            assert!(accepted(1, A_MARKET, "PlaceOrder").contains("short: true"));
            interrupted(t, |t| {
                t.backend.update(&mut t.cx, |b, _| {
                    Arc::make_mut(&mut b.presets.library).delete(id).unwrap();
                });
            });
            t.backend.update(&mut t.cx, |_, cx| cx.notify());
            t.settle();
            let mut view = VisualTestContext::from_window(t.window.into(), &t.cx);
            assert!(view.debug_bounds("own-unavailable").is_some());
            assert!(view.debug_bounds("own-button-face").is_none());
            tap(t, BUTTON);
            assert!(take_sent_core_commands().is_empty());
        },
    );
}

/// Check the actual owner gate both over the stale press and over a newly drawn disabled card.
#[test]
fn an_edited_window_sends_nothing_from_a_docked_button() {
    terminal(
        concat!(
            module_path!(),
            "::an_edited_window_sends_nothing_from_a_docked_button"
        ),
        |t| {
            install(t, ButtonAction::Key(K::NewLong), false);
            tap(t, BUTTON);
            accepted(1, A_MARKET, "PlaceOrder");
            let backend = t.backend.clone();
            interrupted(t, |t| event(t, |w, c| gate::begin(&backend, w, c, None)));
            t.settle();
            disabled(shown(t, "Button"), "Finish editing the preset first");
            tap(t, BUTTON);
            assert!(take_sent_core_commands().is_empty());
            event(t, |w, c| gate::end(&backend, w, c));
            t.settle();
            tap(t, BUTTON);
            accepted(1, A_MARKET, "PlaceOrder");
        },
    );
}

/// Require the panel itself to request the redraw. A forced whole-window refresh
/// would mask a missing observer even with a correct final caption.
#[track_caller]
fn repaint(t: &mut Terminal, change: impl FnOnce(&mut Terminal)) -> ButtonState {
    let owner = panel(t, "Button");
    let notified = Rc::new(Cell::new(false));
    let observed = notified.clone();
    let _subscription =
        t.cx.update(|app| app.observe(&owner, move |_, _| observed.set(true)));
    change(t);
    t.cx.run_until_parked();
    assert!(
        notified.get(),
        "the button did not invalidate its retained frame"
    );
    let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
    v.simulate_frame();
    assert_eq!(owner.entity_id(), panel(t, "Button").entity_id());
    shown(t, "Button")
}

/// A covered strip stays alive in the dock but cannot authorize a command.
fn show_second_chart(t: &mut Terminal, visible: bool) {
    let host = t.backend.read_with(&t.cx, |b, _| {
        b.preset_charts[GROUP].named(OTHER).expect("second strip")
    });
    event(t, |w, c| {
        host.update(c, |tabs, cx| {
            moon_ui::Panel::set_active(tabs, visible, w, cx)
        })
    });
}

/// A changed order snapshot can arm Panic without changing the local override revision.
/// The same retained button then follows both a new chart mark and the group core.
#[test]
fn the_dock_repaints_on_an_order_chart_mark_and_active_core_change() {
    terminal(
        concat!(
            module_path!(),
            "::the_dock_repaints_on_an_order_chart_mark_and_active_core_change"
        ),
        |t| {
            let id = install(t, ButtonAction::Key(K::PanicSell), true);
            HOVERED.set(Some(t.window.window_id()));
            disabled(shown(t, "Button"), "No chart");
            let first = repaint(t, |t| {
                destinations::hover(t, A_MARKET);
                destinations::rest(t);
            });
            assert_eq!(first.text(), "Panic Sell · XALPHA");
            assert!(!first.pressed);
            let stop = repaint(t, |t| {
                t.backend.update(&mut t.cx, |b, cx| {
                    let before = b.session.store().core(1).unwrap().order_lines_rev;
                    let local = b.manual.panic_rev();
                    orders(b, 1, A_MARKET, true);
                    assert_ne!(before, b.session.store().core(1).unwrap().order_lines_rev);
                    assert_eq!(b.manual.panic_rev(), local);
                    // The coordination tick publishes when its preceding interval is over.
                    b.last_backend_notify = None;
                    b.mark_backend_dirty(cx);
                });
            });
            assert!(stop.pressed);
            assert_eq!(stop.text(), "Stop Panic · XALPHA");
            let next = repaint(t, |t| {
                destinations::hover(t, B_MARKET);
                destinations::rest(t);
            });
            assert_eq!(next.text(), "Panic Sell · XBETA");
            assert!(!next.pressed);
            assert!(next.tooltip.contains("CORE_B"));
            disabled(repaint(t, |t| show_second_chart(t, false)), "No chart");
            tap(t, BUTTON);
            assert!(take_sent_core_commands().is_empty());
            assert_eq!(repaint(t, |t| show_second_chart(t, true)), next);
            tap(t, BUTTON);
            assert!(accepted(2, B_MARKET, "PanicSellMarket").contains("on: true"));
            t.backend.update(&mut t.cx, |b, cx| {
                orders(b, 3, A_MARKET, false);
                b.set_active_trade_core(GROUP, 1);
                cx.notify();
            });
            assert_eq!(
                assign(t, id, ButtonAction::Key(K::CancelAllBuys)).reach,
                "CORE_A"
            );
            let group = repaint(t, |t| {
                t.backend.update(&mut t.cx, |b, cx| {
                    b.set_active_trade_core(GROUP, 3);
                    cx.notify();
                });
            });
            assert_eq!(group.reach, "CORE_C");
            tap(t, BUTTON);
            accepted(3, A_MARKET, "CancelMarketBuys");
        },
    );
}

/// A held pointer must stay on the same neighbour through a missing target, a coin
/// change and both directions of the Panic command.
#[test]
fn panic_caption_and_recipient_never_displace_the_next_control() {
    use moon_core::config::presets::{
        edit::bars::{self as edit, BarOp, Source},
        sections::bars::{self, BarId},
    };
    terminal(
        concat!(
            module_path!(),
            "::panic_caption_and_recipient_never_displace_the_next_control"
        ),
        |t| {
            let link = install(t, ButtonAction::Key(K::PanicSell), true);
            let mut rows = bars::derive(&|_| false, 2, 0);
            edit::apply(
                &mut rows,
                &BarOp::Place {
                    source: Source::Button(link),
                    row: BarId::Trading,
                    index: 0,
                },
                52,
            )
            .unwrap();
            t.backend.update(&mut t.cx, |b, cx| {
                orders(b, 1, A_MARKET, false);
                orders(b, 2, B_MARKET, true);
                assert!(b.install_bars(GROUP, PresetMode::Manual, Some(rows), cx));
            });
            t.settle();
            let geometry = |t: &Terminal| {
                let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
                ["own-row-own.button", "trade-place:trading.size_buttons"]
                    .map(|name| v.debug_bounds(name).expect(name))
            };
            let initial = geometry(t);
            assert!(initial[0].right() <= initial[1].left());
            HOVERED.set(Some(t.window.window_id()));
            for (coin, caption) in [
                (A_MARKET, "Panic Sell · XALPHA"),
                (B_MARKET, "Stop Panic · XBETA"),
            ] {
                destinations::hover(t, coin);
                destinations::rest(t);
                t.settle();
                assert_eq!(shown(t, "Button").text(), caption);
                assert_eq!(geometry(t), initial, "{caption}");
            }
            let (mut v, at) = aim(t, "own-row-own.button");
            v.simulate_frame();
            assert!(v.debug_bounds("own-row-pressed").unwrap().contains(&at));
            t.backend.update(&mut t.cx, |b, cx| {
                orders(b, 2, B_MARKET, false);
                cx.notify();
            });
            t.settle();
            assert_eq!(shown(t, "Button").text(), "Panic Sell · XBETA");
            assert_eq!(geometry(t), initial);
            assert!(v.debug_bounds("own-row-pressed").is_none());
        },
    );
}
