//! A chosen size can replace only the last cell of a short strip.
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
    crate::test_support::HOVERED.set(Some(t.window.window_id()));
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
    let (slots, items) = ToolbarProbe::sizes();
    let cell = slots
        .iter()
        .position(|&i| i == index)
        .unwrap_or_else(|| panic!("{index} absent from {slots:?}"));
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
    sent_order()
}

/// Activate the actual header command without moving the test pointer off the size strip.
/// Moving to New Long here would hide an incorrect hover reset after every gesture.
fn next_order(t: &mut Terminal, v: &mut VisualTestContext, long: &PlaceId) -> String {
    use crate::shell::own_button;
    use moon_core::config::presets::library::OwnBlock;

    let (button, activation) = t.backend.read_with(&t.cx, |b, _| {
        let link = b.bars(GROUP).link(&BarId::Header, long.as_str()).unwrap();
        let Some(OwnBlock::Button(button)) = b.presets.library.get(link) else {
            panic!("missing New Long");
        };
        let face = own_button::ButtonState::at(button, GROUP, long.as_str(), b);
        (button.clone(), face.activation.expect("active New Long"))
    });
    take_sent_core_commands();
    v.update(|w, cx| own_button::run(&button, activation, &t.backend, w, cx));
    t.settle();
    sent_order()
}

/// Enforce the destination and the exact number of orders for both pointer and callback input.
fn sent_order() -> String {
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
        let (slots, items) = ToolbarProbe::sizes();
        let state = t
            .backend
            .read_with(&t.cx, |b, _| b.write_aligned_order_sizes(GROUP));
        let sent = next_order(t, v, long);
        assert!(
            sent.contains(&format!("size: {:?},", amounts[selected])),
            "tick={tick} {sent}"
        );
        assert_eq!(state, (amounts, selected), "tick={tick}");
        assert_eq!(slots.len(), 3);
        assert!(slots.contains(&selected), "{slots:?} selected={selected}");
        assert_eq!(items.len(), 3);
        // MoonUI exposes fitted width, but the label and selected flag are private.
        for (index, item) in slots.into_iter().zip(items) {
            let item = format!("{item:?}");
            assert!(
                item.contains(&format!("selected: {}", selected == index)),
                "{item}"
            );
            // The seeded walk crosses 1,000. The cell abbreviates it while
            // the order above must still contain the full numeric amount.
            let label = match amounts[index] {
                amount @ (1_000. | 2_000.) => {
                    let thousands = amount / 1_000.;
                    match moon_core::util::fmt::notation() {
                        moon_core::util::fmt::Notation::MoonBot => format!("{thousands} k"),
                        moon_core::util::fmt::Notation::Compact => format!("{thousands}K"),
                    }
                }
                amount => amount.to_string(),
            };
            assert!(item.contains(&format!("label: {label:?}")), "{item}");
        }
    }
}

/// The two resting cells stay reachable, while a refused neighbour has no hitbox at all.
fn refused_size(t: &mut Terminal, v: &mut VisualTestContext, host: Host) {
    let _locale = crate::test_locale::force("en");
    let commands = mount(t, v, host);
    let first = size_at(v, 0);
    let middle = size_at(v, 1);
    let end = size_at(v, 2);
    press(t, v, &commands.size);
    assert_eq!(ToolbarProbe::sizes().0, [0, 1, 4]);
    assert_eq!([first, middle, end], [0, 1, 4].map(|i| size_at(v, i)));
    v.simulate_keystrokes("f4");
    t.settle();
    verify(t, v, &commands.long, AMOUNTS, 4);
    for (index, at) in [(0, first), (1, middle)] {
        v.simulate_mouse_move(at, None, Modifiers::none());
        v.simulate_click(at, Modifiers::none());
        t.settle();
        assert_eq!(ToolbarProbe::sizes().0, [0, 1, 4]);
        verify(t, v, &commands.long, AMOUNTS, index);
        v.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::none());
        t.cx.run_until_parked();
        v.simulate_frame();
        assert_eq!(ToolbarProbe::sizes().0, [0, 1, 2], "pointer left {host:?}");
        verify(t, v, &commands.long, AMOUNTS, index);
        v.simulate_keystrokes("f5");
        t.settle();
        verify(t, v, &commands.long, AMOUNTS, 4);
    }
    v.simulate_mouse_move(middle, None, Modifiers::none());
    v.simulate_keystrokes("f1");
    t.settle();
    assert_eq!(ToolbarProbe::sizes().0, [0, 1, 4]);
    v.simulate_keystrokes("f3");
    t.settle();
    assert_eq!(ToolbarProbe::sizes().0, [0, 1, 2]);
    verify(t, v, &commands.long, AMOUNTS, 2);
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
            v.simulate_keystrokes("f4");
            t.settle();
            let at = size_at(v, 3);
            // Keep the old frame while the selected slot loses its grant.
            silence(t, true);
            step(v, at);
            t.settle();
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.write_aligned_order_sizes(GROUP).0),
                AMOUNTS
            );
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
fn folded_size_keeps_the_prefix_and_the_real_last_slot() {
    run(
        concat!(
            module_path!(),
            "::folded_size_keeps_the_prefix_and_the_real_last_slot"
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
            assert_eq!(ToolbarProbe::sizes().0, [0, 1, 4]);
            v.simulate_mouse_move(at, None, Modifiers::none());
            step(v, at);
            t.settle();
            let mut changed = AMOUNTS;
            changed[1] += 100.;
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.write_aligned_order_sizes(GROUP)),
                (changed, 4)
            );
            double_click(t, v, at);
            t.with_shell(|s, _, _| {
                let edit = &s.size_edit.as_ref().unwrap().1;
                assert_eq!(edit.place.as_ref().unwrap().id(), &original);
                assert_eq!(edit.index, 1);
            });
            v.simulate_keystrokes("escape");
            t.settle();
            let at = point(strip.right() - px(2.5 * cell), strip.center().y);
            v.simulate_click(at, Modifiers::none());
            t.settle();
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.write_aligned_order_sizes(GROUP).1),
                0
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

/// B1 must remain available when a single configured size has more than one explicit grant.
/// The last cell already fits the wider grant before the first press, even if keys are unrestricted.
#[test]
fn a_grant_reserves_two_cells_without_moving_a_neighbour() {
    run(
        concat!(
            module_path!(),
            "::a_grant_reserves_two_cells_without_moving_a_neighbour"
        ),
        |t, v| {
            let mut commands = mount(t, v, Host::Header);
            let id = own::insert(t, KeySlot::OrderSize(5));
            place(&mut commands.rows, Source::Button(id), BarId::Header, 3);
            edit::apply(
                &mut commands.rows,
                &BarOp::SetCount {
                    place: PlaceId("trading.size_buttons".into()),
                    count: 1,
                },
                0,
            )
            .unwrap();
            t.backend
                .update(&mut t.cx, |b, _| b.set_order_size_value(GROUP, 5, 1234567.));
            install(t, &commands.rows);
            for silence in [true, false] {
                t.backend.update(&mut t.cx, |b, cx| {
                    b.layout.lite_silence_by_group.insert(GROUP.into(), silence);
                    cx.notify();
                });
                t.settle();
                let geometry = |t: &Terminal, v: &mut VisualTestContext| {
                    (
                        bounds(v, "toolbar-size-caption"),
                        size_at(v, 0),
                        painted(t, v, &BarId::Header, &commands.long).unwrap(),
                    )
                };
                let initial = geometry(t, v);
                assert_eq!(ToolbarProbe::sizes().0, [0, 4]);
                v.simulate_keystrokes("f6");
                t.settle();
                assert_eq!(ToolbarProbe::sizes().0, [0, 5]);
                assert_eq!(geometry(t, v), initial);
                let at = size_at(v, 0);
                v.simulate_mouse_move(at, None, Modifiers::none());
                v.simulate_click(at, Modifiers::none());
                t.settle();
                assert_eq!(ToolbarProbe::sizes().0, [0, 5]);
                v.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::none());
                t.settle();
                assert_eq!(ToolbarProbe::sizes().0, [0, 4]);
                assert_eq!(geometry(t, v), initial);
                assert!(next_order(t, v, &commands.long).contains("size: 100.0,"));
            }
        },
    );
}

/// A blur closes the editor before the mouse comes up. B1 never changed address.
#[test]
fn a_first_cell_press_survives_the_last_edit_losing_focus() {
    run(
        concat!(
            module_path!(),
            "::a_first_cell_press_survives_the_last_edit_losing_focus"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            let commands = mount(t, v, Host::Native);
            let third = size_at(v, 2);
            v.simulate_mouse_move(third, None, Modifiers::none());
            double_click(t, v, third);
            t.with_shell(|s, w, cx| {
                assert_eq!(s.size_edit.as_ref().unwrap().1.index, 2);
                assert!(s.size_input.read(cx).focus_handle(cx).is_focused(w));
            });
            v.simulate_keystrokes("f5");
            t.settle();
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.write_aligned_order_sizes(GROUP).1),
                4
            );
            t.with_shell(|s, _, _| assert_eq!(s.size_edit.as_ref().unwrap().1.index, 2));
            assert_eq!(ToolbarProbe::sizes().0, [0, 1, 2]);
            let first = size_at(v, 0);
            v.simulate_mouse_move(first, None, Modifiers::none());
            v.simulate_mouse_down(first, MouseButton::Left, Modifiers::none());
            t.settle();
            t.with_shell(|s, _, _| assert!(s.size_edit.is_none()));
            assert_eq!(ToolbarProbe::sizes().0, [0, 1, 4]);
            assert_eq!(size_at(v, 0), first);
            v.simulate_mouse_up(first, MouseButton::Left, Modifiers::none());
            t.settle();
            verify(t, v, &commands.long, AMOUNTS, 0);
        },
    );
}

/// GPUI suppresses hit testing after a keyboard event until a pointer move or
/// down. Move one pixel within the same cell so the actual click reaches MoonUI.
fn release_after_key(v: &mut VisualTestContext, at: Point<Pixels>, clicks: usize) {
    let position = point(at.x + px(1.), at.y);
    v.simulate_mouse_move(position, Some(MouseButton::Left), Modifiers::none());
    v.simulate_event(MouseUpEvent {
        position,
        button: MouseButton::Left,
        click_count: clicks,
        ..Default::default()
    });
}

/// Feed the same Main projection that publishes a chart switch after a repaint.
fn publish_main(b: &mut crate::Backend, core: u64, market: &str) {
    let hosts = b.preset_charts.get_mut(GROUP).expect("group charts");
    let chart = hosts.by_name.get_mut(CHART).expect("Main chart");
    chart.target = Some((core, market.into()));
    chart.tab = None;
    b.refresh_chart_window(GROUP, false);
    assert_eq!(b.active_trade_core(GROUP), Some(core));
}

/// A change of Main can replace the last column without any keyboard or pointer motion.
/// The press belongs to B1 of the visible core and leaves the previous private sizes alone.
#[test]
fn a_stationary_press_on_b1_survives_a_core_change() {
    run(
        concat!(
            module_path!(),
            "::a_stationary_press_on_b1_survives_a_core_change"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            let commands = mount(t, v, Host::Native);
            t.backend.update(&mut t.cx, |b, cx| {
                b.set_order_size_sel(GROUP, 4);
                b.set_core_own_trade(2, true);
                b.manual_mut().set_order_size_sel(GROUP, Some(2), 2);
                publish_main(b, 2, "XBETAUSDT");
                cx.notify();
            });
            t.settle();
            assert_eq!(
                t.backend.read_with(&t.cx, |b, _| b.size_owner(GROUP)),
                Some(2)
            );
            assert_eq!(ToolbarProbe::sizes().0, [0, 1, 2]);
            let at = size_at(v, 0);
            v.simulate_mouse_move(at, None, Modifiers::none());
            v.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
            t.backend.update(&mut t.cx, |b, cx| {
                publish_main(b, 1, SYMBOL);
                cx.notify();
            });
            t.settle();
            assert_eq!(ToolbarProbe::sizes().0, [0, 1, 4]);
            assert_eq!(size_at(v, 0), at);
            v.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
            t.settle();
            verify(t, v, &commands.long, AMOUNTS, 0);
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.effective_order_size_state(GROUP, Some(2)).1),
                2
            );
        },
    );
}

/// A second press opens the editor for an unchanged slot and cannot edit a replacement.
#[test]
fn a_double_click_follows_only_the_pressed_size() {
    run(
        concat!(
            module_path!(),
            "::a_double_click_follows_only_the_pressed_size"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            let commands = mount(t, v, Host::Ordered);
            for column in [2, 0] {
                v.simulate_keystrokes("f3");
                t.settle();
                let at = size_at(v, column);
                v.simulate_mouse_move(at, None, Modifiers::none());
                v.simulate_click(at, Modifiers::none());
                t.settle();
                v.simulate_event(MouseDownEvent {
                    position: at,
                    button: MouseButton::Left,
                    click_count: 2,
                    ..Default::default()
                });
                v.simulate_keystrokes("f5");
                t.settle();
                assert_eq!(ToolbarProbe::sizes().0, [0, 1, 4]);
                release_after_key(v, at, 2);
                t.settle();
                t.with_shell(|s, _, _| {
                    let editing = s.size_edit.as_ref().map(|(_, cell)| cell.index);
                    assert_eq!(editing, (column == 0).then_some(0), "column {column}");
                });
                if column == 2 {
                    verify(t, v, &commands.long, AMOUNTS, 4);
                }
            }
        },
    );
}

/// X11 and Wayland can signal an exit without a move off the strip. A direct return
/// must hold the next substitution even if GPUI still considers the strip hovered.
#[test]
fn a_window_exit_releases_the_substituted_size() {
    run(
        concat!(
            module_path!(),
            "::a_window_exit_releases_the_substituted_size"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            let commands = mount(t, v, Host::Header);
            press(t, v, &commands.size);
            let at = size_at(v, 0);
            v.simulate_mouse_move(at, None, Modifiers::none());
            v.simulate_click(at, Modifiers::none());
            t.settle();
            assert_eq!(ToolbarProbe::sizes().0, [0, 1, 4]);
            v.simulate_event(gpui::MouseExitEvent {
                position: at,
                ..Default::default()
            });
            t.settle();
            assert_eq!(
                ToolbarProbe::sizes().0,
                [0, 1, 2],
                "window exit without a move"
            );
            verify(t, v, &commands.long, AMOUNTS, 0);

            v.simulate_mouse_move(at, None, Modifiers::none());
            v.simulate_keystrokes("f5");
            t.settle();
            let last = size_at(v, 4);
            v.simulate_click(at, Modifiers::none());
            t.settle();
            v.simulate_mouse_move(last, None, Modifiers::none());
            v.simulate_click(last, Modifiers::none());
            t.settle();
            verify(t, v, &commands.long, AMOUNTS, 4);
        },
    );
}

/// A key between mouse down and up replaces B3 only. Both fixed columns
/// must still select, and a press on B3 must not transfer to B5.
fn hold_each_cell(t: &mut Terminal, v: &mut VisualTestContext, commands: &Commands) {
    for column in 0..3 {
        v.simulate_keystrokes("f3");
        t.settle();
        assert_eq!(ToolbarProbe::sizes().0, [0, 1, 2]);
        let at = size_at(v, column);
        v.simulate_mouse_move(at, None, Modifiers::none());
        v.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        v.simulate_keystrokes("f5");
        t.settle();
        assert_eq!(ToolbarProbe::sizes().0, [0, 1, 4]);
        let expected = if column == 2 { 4 } else { column };
        assert_eq!(size_at(v, expected), at);
        release_after_key(v, at, 1);
        t.settle();
        verify(t, v, &commands.long, AMOUNTS, expected);
    }
    v.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::none());
    v.simulate_keystrokes("f1");
    t.settle();
}

/// A key can replace the last cell between mouse down and up, even before a new frame.
#[test]
fn a_replaced_size_ignores_an_unfinished_press() {
    run(
        concat!(
            module_path!(),
            "::a_replaced_size_ignores_an_unfinished_press"
        ),
        |t, v| {
            let commands = mount(t, v, Host::Ordered);
            t.backend.update(&mut t.cx, |b, cx| {
                b.layout.lite_silence_by_group.insert(GROUP.into(), false);
                cx.notify();
            });
            let revision = |t: &Terminal| t.backend.read_with(&t.cx, |b, _| b.order_size_rev);
            for repaint in [true, false] {
                press(t, v, &commands.size);
                let at = size_at(v, 4);
                v.simulate_mouse_move(at, None, Modifiers::none());
                v.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
                let before = revision(t);
                if repaint {
                    v.simulate_keystrokes("f6");
                    t.settle();
                    assert_eq!(ToolbarProbe::sizes().0, [0, 1, 5]);
                    assert_eq!(size_at(v, 5), at);
                    release_after_key(v, at, 1);
                } else {
                    v.update(|w, cx| {
                        t.backend.update(cx, |b, cx| {
                            b.set_order_size_sel(GROUP, 5);
                            b.order_size_rev = b.order_size_rev.wrapping_add(1);
                            cx.notify();
                        });
                        w.dispatch_event(
                            gpui::PlatformInput::MouseUp(MouseUpEvent {
                                position: at,
                                button: MouseButton::Left,
                                click_count: 1,
                                ..Default::default()
                            }),
                            cx,
                        );
                    });
                }
                t.settle();
                assert_eq!(revision(t), before.wrapping_add(1), "repaint={repaint}");
                t.with_shell(|s, _, _| assert!(s.size_edit.is_none()));
                verify(t, v, &commands.long, AMOUNTS, 5);
            }
        },
    );
}

/// Choose a real preset and change workspace modes with the same grants. A stale
/// placement or a lost grant would replace B5 on the first coordination tick.
fn switch(t: &mut Terminal, commands: &Commands, mode: PresetMode) {
    let workspace = if mode == PresetMode::Auto {
        WorkspaceMode::AutoTrading
    } else {
        WorkspaceMode::Classic
    };
    t.backend.update(&mut t.cx, |b, cx| {
        if b.workspace_mode(GROUP) != workspace {
            b.auto_dock_automatic_persistence_allowed = true;
            assert!(b.set_workspace_mode(GROUP, workspace, cx));
        }
    });
    t.settle();
    dock(t, mode, 500.);
    t.backend.update(&mut t.cx, |b, cx| {
        if mode == PresetMode::Auto {
            b.select_auto_workspace_core(GROUP, Some(1), cx);
        }
        b.install_bars(GROUP, mode, Some(commands.rows.clone()), cx);
        b.set_active_trade_core(GROUP, 1);
        b.layout.lite_silence_by_group.insert(GROUP.into(), true);
        cx.notify();
    });
    t.settle();
    t.backend.read_with(&t.cx, |b, _| {
        assert_eq!(b.workspace_mode(GROUP), workspace);
        assert_eq!(b.bars(GROUP).slots, (3, 3));
    });
}

/// Keep an independent expected cell list and issue two real commands after each step.
/// The first three slots and B5 are the entire grant set when hidden keys are silenced.
fn walk(t: &mut Terminal, v: &mut VisualTestContext, host: Host) {
    let _locale = crate::test_locale::force("en");
    let commands = mount(t, v, host);
    hold_each_cell(t, v, &commands);
    let mut rng = 67531_u32;
    let mut pick = |limit: usize| {
        rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
        (rng >> 8) as usize % limit
    };
    let mut amounts = AMOUNTS;
    let mut selected = 0;
    for mode in [PresetMode::Manual, PresetMode::Auto, PresetMode::Manual] {
        switch(t, &commands, mode);
        verify(t, v, &commands.long, amounts, selected);
        assert_eq!(ToolbarProbe::sizes().0, [0, 1, selected.max(2)]);
        press(t, v, &commands.size);
        selected = 4;
        verify(t, v, &commands.long, amounts, selected);
    }
    // The native leave notification refreshes the window without a mouse move.
    // Re-enter at the same coordinate so no intermediate move can clear the hold.
    let first = size_at(v, 0);
    v.simulate_mouse_move(first, None, Modifiers::none());
    v.simulate_click(first, Modifiers::none());
    t.settle();
    assert_eq!(ToolbarProbe::sizes().0, [0, 1, 4]);
    verify(t, v, &commands.long, amounts, 0);
    for inside in [false, true] {
        crate::test_support::HOVERED.set(inside.then_some(t.window.window_id()));
        v.update(|w, _| w.refresh());
        t.cx.run_until_parked();
        v.simulate_frame();
        assert_eq!(
            ToolbarProbe::sizes().0,
            [0, 1, 2],
            "window hover {inside} without a move on {host:?}"
        );
        assert_eq!(size_at(v, 0), first);
        verify(t, v, &commands.long, amounts, 0);
    }
    press(t, v, &commands.size);
    selected = 4;
    verify(t, v, &commands.long, amounts, selected);
    let leave = point(px(1.), px(1.));
    let mut hovered = false;
    let mut tail = 4;
    for silence in [true, false] {
        t.backend.update(&mut t.cx, |b, cx| {
            b.layout.lite_silence_by_group.insert(GROUP.into(), silence);
            cx.notify();
        });
        t.settle();
        let allows = |index: usize| !silence || index < 3 || index == 4;
        let mut covered = [false; 7];
        for turn in 0..30 {
            let gesture = match turn {
                0..=6 => [3, 5, 2, 0, 4, 6, 1][turn],
                _ => pick(7),
            };
            covered[gesture] = true;
            let previous = [0, 1, tail];
            let anchors = previous.map(|index| size_at(v, index));
            match gesture {
                0 | 2 | 5 => {
                    let column = match turn {
                        2 => 2,
                        3 => 1,
                        _ => pick(3),
                    };
                    let index = previous[column];
                    assert!(allows(index));
                    let at = anchors[column];
                    v.simulate_mouse_move(at, None, Modifiers::none());
                    hovered = true;
                    if gesture == 0 {
                        v.simulate_click(at, Modifiers::none());
                        selected = index;
                    } else if gesture == 2 {
                        step(v, at);
                        amounts[index] = match amounts[index] {
                            1_000. => 2_000.,
                            amount if amount < 1_000. => amount + 100.,
                            amount => panic!("unexpected wheel amount {amount}"),
                        };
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
                    hovered = false;
                    selected = 4;
                }
                4 => t
                    .backend
                    .update(&mut t.cx, |b, _| assert!(!b.bound_lite_selection())),
                6 => {
                    v.simulate_mouse_move(leave, None, Modifiers::none());
                    hovered = false;
                }
                _ => unreachable!(),
            }
            if !hovered || selected >= 2 {
                tail = selected.max(2);
            }
            t.settle();
            let expected = [0, 1, tail];
            assert_eq!(
                ToolbarProbe::sizes().0,
                expected,
                "{host:?} turn={turn} gesture={gesture}"
            );
            if gesture != 2 {
                assert_eq!(
                    expected.map(|i| size_at(v, i)),
                    anchors,
                    "moved {host:?} turn={turn}"
                );
            }
            verify(t, v, &commands.long, amounts, selected);
            assert_eq!(ToolbarProbe::sizes().0, expected);
        }
        assert_eq!(covered, [true; 7]);
    }
    for index in 0..6 {
        v.simulate_keystrokes(&format!("f{}", index + 1));
        t.settle();
        let at = size_at(v, index);
        v.simulate_mouse_move(at, None, Modifiers::none());
        v.simulate_click(at, Modifiers::none());
        t.settle();
        verify(t, v, &commands.long, amounts, index);
    }
}

/// A header strip must display the next order through both selection and layout changes.
#[test]
fn the_next_order_matches_the_painted_size_through_mixed_input_and_ticks() {
    run(
        concat!(
            module_path!(),
            "::the_next_order_matches_the_painted_size_through_mixed_input_and_ticks"
        ),
        |t, v| walk(t, v, Host::Header),
    );
}

/// A native strip must display the next order through both selection and layout changes.
#[test]
fn native_sizes_match_the_next_order_through_preset_and_mode_changes() {
    run(
        concat!(
            module_path!(),
            "::native_sizes_match_the_next_order_through_preset_and_mode_changes"
        ),
        |t, v| walk(t, v, Host::Native),
    );
}

/// A reordered strip must display the next order through both selection and layout changes.
#[test]
fn reordered_sizes_match_the_next_order_through_preset_and_mode_changes() {
    run(
        concat!(
            module_path!(),
            "::reordered_sizes_match_the_next_order_through_preset_and_mode_changes"
        ),
        |t, v| walk(t, v, Host::Ordered),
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
            assert_eq!(ToolbarProbe::sizes().0, [0, 1, 4]);
            v.simulate_keystrokes("f4");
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
