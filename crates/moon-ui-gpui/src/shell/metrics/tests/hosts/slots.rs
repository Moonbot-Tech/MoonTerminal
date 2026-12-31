//! A short strip can reveal a hidden neighbour of an explicitly granted slot.
//! Check the mounted MoonUI items and the real order command on both sides of the tick.

use super::*;
use crate::{controls::toolbar::ToolbarProbe, shell::own_button::rows as actions};
use moon_core::{config::KeySlot, session::take_sent_core_commands};

const AMOUNTS: [f64; 6] = [100., 200., 300., 400., 500., 600.];

/// The original row must go through native fit, the reordered one through placement fit.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Host {
    Native,
    Ordered,
    Header,
}

/// Both the granting buttons and the order sender have real group-local placements.
struct Commands {
    size: PlaceId,
    sell: PlaceId,
    long: PlaceId,
    rows: BarsSection,
}

/// Seed an isolated quote and three built-in slots. The only other grants are B5 and S5.
fn mount(t: &mut Terminal, v: &mut VisualTestContext, host: Host) -> Commands {
    seed(t);
    v.simulate_resize(size(px(2600.), px(1000.)));
    v.update(|w, _| w.activate_window());
    t.cx.update(|app| crate::startup::boot::install_key_interceptor(&t.backend, app));
    dock(t, PresetMode::Manual, 500.);
    actions::seed(t);
    let mut rows = bars::derive(&|k| k == TP, 3, 3);
    if host == Host::Header {
        place(
            &mut rows,
            Source::Move(PlaceId("trading.size_buttons".into())),
            BarId::Header,
            3,
        );
    } else if host == Host::Ordered {
        place(
            &mut rows,
            Source::Move(PlaceId("trading.stop_loss".into())),
            BarId::Trading,
            0,
        );
    }
    let mut add = |slot| {
        let link = own::insert(t, slot);
        let index = rows.row(&BarId::Header).unwrap().len() - 1;
        place(&mut rows, Source::Button(link), BarId::Header, index)
    };
    let size = add(KeySlot::OrderSize(4));
    let sell = add(KeySlot::SellPreset(4));
    let long = add(KeySlot::NewLong);
    t.backend.update(&mut t.cx, |b, _| {
        b.layout.lite_silence_by_group.insert(GROUP.into(), true);
        b.set_active_trade_core(GROUP, 1);
        let trade = &mut b.config.group_mut(GROUP).trade;
        trade.order_sizes_usd = AMOUNTS;
        trade.order_size_sel = 0;
        trade.exit.fixed_sell_pcts = [1., 2., 3., 4., 5., 6.];
        trade.exit.fixed_sell_slot = None;
    });
    let _ = ToolbarProbe::sizes();
    install(t, &rows);
    t.backend
        .update(&mut t.cx, crate::panels::instance::own::slots::republish);
    t.settle();
    t.backend.read_with(&t.cx, |b, _| {
        assert_eq!(
            b.bars(GROUP).is_native(&BarId::Trading),
            host == Host::Native
        );
        assert!(b.layout.lite_silences(GROUP));
        assert_eq!(b.bars(GROUP).slots, (3, 3));
        assert!(
            b.own_button_slots
                .for_group(GROUP, WorkspaceMode::Classic)
                .is_some()
        );
    });
    Commands {
        size,
        sell,
        long,
        rows,
    }
}

/// Deliver the press to the placement, including when a neighbouring cell has moved.
fn press(t: &mut Terminal, v: &mut VisualTestContext, id: &PlaceId) {
    let at = painted(t, v, &BarId::Header, id)
        .expect("header command")
        .center();
    v.simulate_mouse_move(at, None, Modifiers::none());
    v.simulate_click(at, Modifiers::none());
    t.settle();
}

/// Measure from the end of the actual control so the caption never enters the hit test.
fn size_at(v: &mut VisualTestContext, index: usize) -> Point<Pixels> {
    let strip = bounds(v, "toolbar-size-caption");
    let (range, items) = ToolbarProbe::sizes();
    assert!(range.contains(&index), "{index} absent from {range:?}");
    let cell = index - range.start;
    let offset = items[cell].resolved_width() / 2.
        + items[cell + 1..]
            .iter()
            .map(moon_ui::MoonSegmentItem::resolved_width)
            .sum::<f32>();
    let at = point(strip.right() - px(offset), strip.center().y);
    assert!(strip.contains(&at));
    at
}

/// Capture the actual command before checking the result so the pre-fix failure also
/// shows which amount the trader would have sent.
#[track_caller]
fn order(t: &mut Terminal, v: &mut VisualTestContext, long: &PlaceId) -> String {
    take_sent_core_commands();
    press(t, v, long);
    let sent = take_sent_core_commands();
    assert_eq!(
        sent.len(),
        1,
        "{sent:?}, warnings: {:?}",
        crate::hotkeys::WARNED.take()
    );
    assert_eq!(sent[0].core, 1);
    let wire = &sent[0].command;
    assert!(
        wire.starts_with("PlaceOrder") && wire.contains(SYMBOL),
        "{wire}"
    );
    wire.clone()
}

/// The next command must carry the amount marked on the screen even between coordination ticks.
fn verify(
    t: &mut Terminal,
    v: &mut VisualTestContext,
    long: &PlaceId,
    amounts: [f64; 6],
    selected: usize,
) {
    for tick in [false, true] {
        if tick {
            t.backend.update(&mut t.cx, |b, cx| {
                if b.bound_lite_selection() {
                    cx.notify();
                }
            });
            t.settle();
        }
        let (range, items) = ToolbarProbe::sizes();
        let state = t
            .backend
            .read_with(&t.cx, |b, _| b.write_aligned_order_sizes(GROUP));
        let sent = order(t, v, long);
        assert!(
            sent.contains(&format!("size: {:?},", amounts[selected])),
            "tick={tick} {sent}"
        );
        assert_eq!(state, (amounts, selected), "tick={tick}");
        assert_eq!(range.len(), 3);
        assert!(range.contains(&selected), "{range:?} selected={selected}");
        assert_eq!(items.len(), 3);
        // MoonUI exposes fitted width, but the label and selected flag are private.
        for (index, item) in range.zip(items) {
            let item = format!("{item:?}");
            assert!(
                item.contains(&format!("selected: {}", selected == index)),
                "{item}"
            );
            // The seeded walk crosses 1,000. The cell abbreviates it while
            // the order above must still contain the full numeric amount.
            let label = match amounts[index] {
                1_000. => match moon_core::util::fmt::notation() {
                    moon_core::util::fmt::Notation::MoonBot => "1 k".to_owned(),
                    moon_core::util::fmt::Notation::Compact => "1K".to_owned(),
                },
                amount => amount.to_string(),
            };
            assert!(item.contains(&format!("label: {label:?}")), "{item}");
        }
    }
}

/// A click on a neighbour of B5 used to send B4 immediately and B3 after 100 ms.
fn refused_size(t: &mut Terminal, v: &mut VisualTestContext, host: Host) {
    let _locale = crate::test_locale::force("en");
    let commands = mount(t, v, host);
    press(t, v, &commands.size);
    assert_eq!(ToolbarProbe::sizes().0, 2..5);
    let at = size_at(v, 3);
    v.simulate_click(at, Modifiers::none());
    t.settle();
    t.backend.update(&mut t.cx, |b, cx| {
        if b.bound_lite_selection() {
            cx.notify();
        }
    });
    t.settle();
    verify(t, v, &commands.long, AMOUNTS, 4);
    for gesture in 0..3 {
        let at = size_at(v, 3);
        match gesture {
            0 => double_click(t, v, at),
            1 => step(v, at),
            _ => v.simulate_keystrokes("f4"),
        }
        t.settle();
        t.with_shell(|s, _, _| assert!(s.size_edit.is_none()));
        verify(t, v, &commands.long, AMOUNTS, 4);
    }
    let items = ToolbarProbe::sizes().1;
    assert!(format!("{:?}", items[1]).contains("disabled: true"));
    assert!(format!("{:?}", items[2]).contains("disabled: false"));
    let at = size_at(v, 3);
    panel::assert_tip(t, v, at);
    bounds(
        v,
        "value-tooltip:B4 is unavailable because this preset disables hidden shortcuts.",
    );
    let at = size_at(v, 2);
    v.simulate_click(at, Modifiers::none());
    t.settle();
    verify(t, v, &commands.long, AMOUNTS, 2);
    v.simulate_keystrokes("f5");
    t.settle();
    verify(t, v, &commands.long, AMOUNTS, 4);
}

/// Native fitting must not make an ungranted cell actionable.
#[test]
fn native_sizes_refuse_the_neighbour_of_an_own_grant() {
    run(
        concat!(
            module_path!(),
            "::native_sizes_refuse_the_neighbour_of_an_own_grant"
        ),
        |t, v| refused_size(t, v, Host::Native),
    );
}

/// Reordering the stop control selects custom fitting without changing any size grant.
#[test]
fn ordered_sizes_refuse_the_neighbour_of_an_own_grant() {
    run(
        concat!(
            module_path!(),
            "::ordered_sizes_refuse_the_neighbour_of_an_own_grant"
        ),
        |t, v| refused_size(t, v, Host::Ordered),
    );
}

/// The shell's other size host must honor the same real slots and send the same order.
#[test]
fn header_sizes_refuse_the_neighbour_of_an_own_grant() {
    run(
        concat!(
            module_path!(),
            "::header_sizes_refuse_the_neighbour_of_an_own_grant"
        ),
        |t, v| refused_size(t, v, Host::Header),
    );
}

/// A policy change can precede the next paint. A previously enabled cell must reject
/// Ctrl+wheel immediately and an old input cannot keep writing after its grant is lost.
#[test]
fn revoked_size_rejects_a_stale_wheel_and_an_already_open_input() {
    run(
        concat!(
            module_path!(),
            "::revoked_size_rejects_a_stale_wheel_and_an_already_open_input"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            let commands = mount(t, v, Host::Ordered);
            press(t, v, &commands.size);
            let silence = |t: &mut Terminal, on| {
                t.backend.update(&mut t.cx, |b, _| {
                    b.layout.lite_silence_by_group.insert(GROUP.into(), on);
                })
            };
            silence(t, false);
            t.settle();
            let at = size_at(v, 3);
            silence(t, true);
            step(v, at);
            t.settle();
            verify(t, v, &commands.long, AMOUNTS, 4);
            silence(t, false);
            t.settle();
            double_click(t, v, at);
            t.with_shell(|s, w, cx| {
                assert_eq!(s.size_edit.as_ref().unwrap().1.index, 3);
                assert!(s.size_input.read(cx).focus_handle(cx).is_focused(w));
            });
            silence(t, true);
            v.simulate_input("999");
            t.settle();
            t.with_shell(|s, _, _| assert!(s.size_edit.is_none()));
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.write_aligned_order_sizes(GROUP).0),
                AMOUNTS
            );
        },
    );
}

/// A redundant copy inside More must keep its own hit addresses but share the size grants.
#[test]
fn folded_size_keeps_the_disabled_gap_between_b3_and_b5() {
    run(
        concat!(
            module_path!(),
            "::folded_size_keeps_the_disabled_gap_between_b3_and_b5"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            let mut commands = mount(t, v, Host::Ordered);
            press(t, v, &commands.size);
            let original = PlaceId("trading.size_buttons".into());
            let index = commands.rows.row(&BarId::Trading).unwrap().len();
            place(
                &mut commands.rows,
                Source::Duplicate(original.clone()),
                BarId::Trading,
                index,
            );
            for _ in 0..8 {
                place(
                    &mut commands.rows,
                    Source::Duplicate(PlaceId("trading.stop_loss".into())),
                    BarId::Trading,
                    1,
                );
            }
            v.simulate_resize(size(px(750.), px(900.)));
            install(t, &commands.rows);
            assert!(painted(t, v, &BarId::Trading, &original).is_none());
            let more = bounds(v, "trading-overflow").center();
            v.simulate_click(more, Modifiers::none());
            t.settle();
            let strip = painted(t, v, &BarId::Trading, &original).unwrap();
            let cell = v.update(|_, cx| {
                moon_ui::MoonSegmentItem::new("", "500")
                    .fit_width(cx, 34., 104.)
                    .resolved_width()
            });
            let at = point(strip.right() - px(1.5 * cell), strip.center().y);
            assert!(bounds(v, "trade-overflow:popup").contains(&at));
            step(v, at);
            double_click(t, v, at);
            t.with_shell(|s, _, _| assert!(s.size_edit.is_none()));
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.write_aligned_order_sizes(GROUP)),
                (AMOUNTS, 4)
            );
            let at = point(strip.right() - px(2.5 * cell), strip.center().y);
            v.simulate_click(at, Modifiers::none());
            t.settle();
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.write_aligned_order_sizes(GROUP).1),
                2
            );
        },
    );
}

/// The real S strip is a fixed prefix. A temporary reveal exposes S4 and S5 even
/// when only the first three are configured, and the same grants must still decide.
#[test]
fn a_revealed_sell_strip_allows_only_the_granted_extra_slot() {
    run(
        concat!(
            module_path!(),
            "::a_revealed_sell_strip_allows_only_the_granted_extra_slot"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            let commands = mount(t, v, Host::Native);
            press(t, v, &commands.sell);
            let exit = |t: &Terminal| {
                t.backend
                    .read_with(&t.cx, |b, _| b.write_aligned_group_exit(GROUP))
            };
            let before = exit(t);
            assert_eq!(before.fixed_sell_slot, Some(5));
            v.simulate_keystrokes("shift-f10");
            t.settle();
            assert_eq!(exit(t), before);
            let reveal = |t: &mut Terminal, v: &mut VisualTestContext| {
                v.update(|w, cx| {
                    crate::chrome::lite::start_reveal_mask(
                        crate::chrome::lite::LiteControl::SellButtons.bit(),
                        w.window_handle(),
                        cx,
                    )
                });
                t.settle();
            };
            reveal(t, v);
            let strip = bounds(v, "toolbar-sell-caption");
            let cell = v.update(|_, cx| {
                moon_ui::MoonSegmentItem::new("", "5%")
                    .fit_width(cx, 34., 104.)
                    .resolved_width()
            });
            let at = |n: usize| {
                point(
                    strip.right() - px((6.5 - n as f32) * cell),
                    strip.center().y,
                )
            };
            assert!(strip.contains(&at(1)));
            step(v, at(4));
            double_click(t, v, at(4));
            t.with_shell(|s, _, _| assert!(s.sell_edit.is_none()));
            for tick in [false, true] {
                if tick {
                    t.backend
                        .update(&mut t.cx, |b, _| assert!(!b.bound_lite_selection()));
                }
                assert_eq!(exit(t), before);
                let sent = order(t, v, &commands.long);
                assert!(
                    sent.contains("fixed_sell_slot: Some(5)")
                        && sent.contains(&format!("fixed_sell_pcts: {:?}", before.fixed_sell_pcts)),
                    "{sent}"
                );
            }
            reveal(t, v);
            panel::assert_tip(t, v, at(4));
            bounds(
                v,
                "value-tooltip:S4 is unavailable because this preset disables hidden shortcuts.",
            );
            reveal(t, v);
            step(v, at(5));
            t.settle();
            assert_eq!(exit(t).fixed_sell_pcts[4], 5.5);
            assert_eq!(exit(t).fixed_sell_slot, Some(5));
            v.simulate_click(at(5), Modifiers::none());
            t.settle();
            assert_eq!(exit(t).fixed_sell_slot, None);
            v.simulate_keystrokes("shift-f11");
            t.settle();
            assert_eq!(exit(t).fixed_sell_slot, Some(5));
            verify(t, v, &commands.long, AMOUNTS, 0);
            t.backend.update(&mut t.cx, |b, cx| {
                b.layout.lite_silence_by_group.insert(GROUP.into(), false);
                cx.notify();
            });
            reveal(t, v);
            v.simulate_keystrokes("shift-f10");
            t.settle();
            assert_eq!(exit(t).fixed_sell_slot, Some(4));
            step(v, at(4));
            t.settle();
            assert_eq!(exit(t).fixed_sell_pcts[3], 4.5);
            v.simulate_click(at(4), Modifiers::none());
            t.settle();
            assert_eq!(exit(t).fixed_sell_slot, None);
            double_click(t, v, at(4));
            t.with_shell(|s, w, cx| {
                assert_eq!(s.sell_edit.as_ref().unwrap().1.index, 3);
                assert!(s.sell_input.read(cx).focus_handle(cx).is_focused(w));
            });
            v.simulate_input("25");
            v.simulate_keystrokes("enter");
            t.settle();
            t.with_shell(|s, w, cx| {
                assert!(s.sell_edit.is_none());
                assert!(!s.sell_input.read(cx).focus_handle(cx).is_focused(w));
            });
            assert_eq!(exit(t).fixed_sell_pcts[3], 25.);
            assert_eq!(exit(t).fixed_sell_slot, Some(4));
            let sent = order(t, v, &commands.long);
            assert!(
                sent.contains("fixed_sell_slot: Some(4)")
                    && sent.contains(&format!("fixed_sell_pcts: {:?}", exit(t).fixed_sell_pcts)),
                "{sent}"
            );
        },
    );
}

/// Each random action is followed by two real order submissions. The independent model
/// knows the three built-in slots and B5, never the application's eligibility function.
#[test]
fn the_next_order_matches_the_painted_size_through_mixed_input_and_ticks() {
    run(
        concat!(
            module_path!(),
            "::the_next_order_matches_the_painted_size_through_mixed_input_and_ticks"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            let commands = mount(t, v, Host::Header);
            let mut rng = 67531_u32;
            let mut pick = |limit: usize| {
                rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
                (rng >> 8) as usize % limit
            };
            let mut amounts = AMOUNTS;
            let mut selected = 0;
            for silence in [true, false] {
                t.backend.update(&mut t.cx, |b, cx| {
                    b.layout.lite_silence_by_group.insert(GROUP.into(), silence);
                    cx.notify();
                });
                t.settle();
                let allows = |index: usize| !silence || index < 3 || index == 4;
                let mut covered = [false; 5];
                for turn in 0..30 {
                    let gesture = match turn {
                        0 => 3,
                        1 => 2,
                        2 => 0,
                        _ => pick(5),
                    };
                    covered[gesture] = true;
                    match gesture {
                        0 | 2 => {
                            let range = ToolbarProbe::sizes().0;
                            let index = match turn {
                                1 => 4,
                                2 => 3,
                                _ => range.start + pick(range.len()),
                            };
                            let at = size_at(v, index);
                            if gesture == 0 {
                                v.simulate_click(at, Modifiers::none());
                                if allows(index) {
                                    selected = index;
                                }
                            } else {
                                step(v, at);
                                if allows(index) {
                                    // All seeded and adjusted values are exact multiples of 100.
                                    assert!(amounts[index] < 1000.);
                                    amounts[index] += 100.;
                                }
                            }
                        }
                        1 => {
                            let index = pick(6);
                            v.simulate_keystrokes(&format!("f{}", index + 1));
                            if allows(index) {
                                selected = index;
                            }
                        }
                        3 => {
                            press(t, v, &commands.size);
                            selected = 4;
                        }
                        _ => {
                            t.backend
                                .update(&mut t.cx, |b, _| assert!(!b.bound_lite_selection()));
                        }
                    }
                    t.settle();
                    verify(t, v, &commands.long, amounts, selected);
                }
                assert_eq!(covered, [true; 5]);
                if !silence {
                    for index in 0..6 {
                        v.simulate_keystrokes(&format!("f{}", index + 1));
                        t.settle();
                        let at = size_at(v, index);
                        v.simulate_click(at, Modifiers::none());
                        t.settle();
                        verify(t, v, &commands.long, amounts, index);
                    }
                }
            }
        },
    );
}

/// A native sell cell has no placement id. The interval can change before it gets repainted.
#[test]
fn the_previous_native_sell_interval_cannot_adjust_a_revoked_slot() {
    run(
        concat!(
            module_path!(),
            "::the_previous_native_sell_interval_cannot_adjust_a_revoked_slot"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            let commands = mount(t, v, Host::Native);
            let mut wider = commands.rows.clone();
            edit::apply(
                &mut wider,
                &BarOp::SetCount {
                    place: PlaceId("trading.sell_buttons".into()),
                    count: 5,
                },
                0,
            )
            .unwrap();
            install(t, &wider);
            press(t, v, &commands.sell);
            let rect = bounds(v, "toolbar-sell-caption");
            let cell = v.update(|_, cx| {
                moon_ui::MoonSegmentItem::new("", "5%")
                    .fit_width(cx, 34., 104.)
                    .resolved_width()
            });
            let at = point(rect.right() - px(1.5 * cell), rect.center().y);
            step(v, at);
            t.settle();
            let before = t
                .backend
                .read_with(&t.cx, |b, _| b.write_aligned_group_exit(GROUP));
            assert_eq!(before.fixed_sell_pcts[3], 4.5);
            assert_eq!(before.fixed_sell_slot, Some(5));
            // Deliver to the last painted frame inside the same update. Returning
            // to the event loop here would already have removed the fourth hit box.
            let rect = bounds(v, "toolbar-sell-caption");
            let at = point(rect.right() - px(cell + 9.), rect.center().y);
            v.update(|window, cx| {
                t.backend.update(cx, |b, cx| {
                    assert!(b.install_bars(GROUP, PresetMode::Manual, Some(commands.rows), cx));
                    assert_eq!(b.bars(GROUP).slots, (3, 3));
                    assert!(b.bars(GROUP).is_native(&BarId::Trading));
                });
                window.dispatch_event(
                    gpui::PlatformInput::ScrollWheel(ScrollWheelEvent {
                        position: at,
                        modifiers: Modifiers::control(),
                        delta: ScrollDelta::Lines(point(0., 1.)),
                        ..Default::default()
                    }),
                    cx,
                );
            });
            t.settle();
            t.backend.update(&mut t.cx, |b, _| {
                assert!(!b.bound_lite_selection());
                assert_eq!(b.write_aligned_group_exit(GROUP), before);
            });
        },
    );
}

/// The detached copy owns its hit targets. Both windows must agree about its extra grants.
#[test]
fn pasted_panel_commands_and_the_detached_sell_strip_share_the_group_slots() {
    run(
        concat!(
            module_path!(),
            "::pasted_panel_commands_and_the_detached_sell_strip_share_the_group_slots"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            let mut commands = mount(t, v, Host::Native);
            let detached = BarId::Panel(panel::COPY.into());
            edit::apply(
                &mut commands.rows,
                &BarOp::CreatePanel {
                    name: PANEL.into(),
                    source: None,
                },
                0,
            )
            .unwrap();
            let shown = BarId::Panel(PANEL.into());
            place(
                &mut commands.rows,
                Source::Move(PlaceId("trading.sell_buttons".into())),
                shown.clone(),
                0,
            );
            edit::apply(
                &mut commands.rows,
                &BarOp::DuplicatePanel {
                    source: PANEL.into(),
                    name: panel::COPY.into(),
                },
                60,
            )
            .unwrap();
            place(
                &mut commands.rows,
                Source::Move(commands.size.clone()),
                detached.clone(),
                1,
            );
            place(
                &mut commands.rows,
                Source::Move(commands.sell.clone()),
                detached.clone(),
                2,
            );
            install(t, &commands.rows);
            let mut other = panel::spawn(t);
            for id in [&commands.size, &commands.sell] {
                let at = painted(t, &mut other, &detached, id)
                    .expect("detached command")
                    .center();
                other.simulate_click(at, Modifiers::none());
                t.settle();
                other.simulate_frame();
            }
            let exit = |t: &Terminal| {
                t.backend
                    .read_with(&t.cx, |b, _| b.write_aligned_group_exit(GROUP))
            };
            assert_eq!(exit(t).fixed_sell_slot, Some(5));
            let at = size_at(v, 3);
            v.simulate_click(at, Modifiers::none());
            t.settle();
            verify(t, v, &commands.long, AMOUNTS, 4);
            for (row, window) in [(&shown, &mut *v), (&detached, &mut other)] {
                window.simulate_frame();
                let id = commands.rows.row(row).unwrap()[0].place();
                let strip = painted(t, window, row, id).expect("sell strip");
                let last = point(strip.right() - px(10.), strip.center().y);
                let before = exit(t).fixed_sell_pcts;
                step(window, last);
                t.settle();
                assert_eq!(exit(t).fixed_sell_pcts[2], before[2] + 0.5);
                assert_eq!(exit(t).fixed_sell_slot, Some(5));
            }
            v.simulate_keystrokes("shift-f10");
            t.settle();
            assert_eq!(exit(t).fixed_sell_slot, Some(5));
            let strip = painted(
                t,
                &mut other,
                &detached,
                commands.rows.row(&detached).unwrap()[0].place(),
            )
            .unwrap();
            other.simulate_click(
                point(strip.right() - px(10.), strip.center().y),
                Modifiers::none(),
            );
            t.settle();
            assert_eq!(exit(t).fixed_sell_slot, Some(3));
            verify(t, v, &commands.long, AMOUNTS, 4);
        },
    );
}
