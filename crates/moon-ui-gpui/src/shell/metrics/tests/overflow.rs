//! Mouse presses on a nested editor can land outside the overflow surface.

use super::*;
use moon_core::session::take_sent_core_commands;

const MARKET: &str = "XALPHAUSDT";

/// A visiting clock owns its own popover. More must keep its trigger until the city accepts
/// the click even though that city is outside the parent's hitbox.
#[test]
fn a_city_outside_trading_more_updates_the_moved_clock() {
    run(
        concat!(
            module_path!(),
            "::a_city_outside_trading_more_updates_the_moved_clock"
        ),
        |t, v| {
            t.backend.update(&mut t.cx, |b, _| {
                // The non-catalogue zone adds a system row before UTC.
                b.layout.header_clock_zone = Some("Australia/Eucla".into());
            });
            let mut rows = bars::derive(&|key| key == "header.clock", 6, 0);
            place(
                &mut rows,
                Source::Move(PlaceId("header.clock".into())),
                BarId::Trading,
                2,
            );
            v.simulate_resize(size(px(360.), px(900.)));
            install(t, &rows);
            assert!(v.debug_bounds("trade-place:header.clock").is_none());
            for id in [
                "trading-overflow",
                "trade-place:header.clock",
                "header-clock-menu:item:1",
            ] {
                let at = bounds(v, id).center();
                if id == "header-clock-menu:item:1" {
                    assert!(!bounds(v, "trade-overflow:popup").contains(&at));
                    assert!(bounds(v, "header-clock-popover:popup").contains(&at));
                }
                v.simulate_mouse_move(at, None, Modifiers::none());
                v.simulate_click(at, Modifiers::none());
                t.settle();
            }
            t.backend
                .read_with(&t.cx, |b, _| assert_eq!(b.header_clock_zone(), Some("UTC")));
            let outside = point(px(16.), px(828.));
            for id in ["header-clock-popover:popup", "trade-overflow:popup"] {
                if v.debug_bounds(id).is_some() {
                    v.simulate_click(outside, Modifiers::none());
                    t.settle();
                    assert!(
                        v.debug_bounds(id).is_none(),
                        "{id} ignored outside dismissal"
                    );
                }
            }
        },
    );
}

/// Keep the same market through the interaction and force the requested control into More.
fn open(t: &mut Terminal, v: &mut VisualTestContext, trigger: &'static str) -> Bounds<Pixels> {
    t.backend.update(&mut t.cx, |b, _| {
        *b.session.store_mut() = fixtures::core_store(2, 0, 0, 0, 0);
        b.session
            .store_mut()
            .core_mut(1)
            .unwrap()
            .assets
            .leverage
            .insert(MARKET.into(), 7);
        b.initialize_main_chart_target(GROUP, Some((1, MARKET.into())));
    });
    let mut rows = bars::derive(&|k| matches!(k, TP | "toolbar.leverage"), 2, 2);
    for _ in 0..8 {
        place(
            &mut rows,
            Source::Duplicate(PlaceId("trading.stop_loss".into())),
            BarId::Trading,
            1,
        );
    }
    v.simulate_resize(size(px(750.), px(900.)));
    install(t, &rows);
    assert!(v.debug_bounds(trigger).is_none());
    let more = bounds(v, "trading-overflow");
    v.simulate_click(more.center(), Modifiers::none());
    t.settle();
    let button = bounds(v, trigger);
    assert!(bounds(v, "trade-overflow:popup").contains(&button.center()));
    button
}

/// An outside press must not remove the nested button between mouse-down and acceptance.
fn press(t: &mut Terminal, v: &mut VisualTestContext, target: &'static str) {
    let at = bounds(v, target).center();
    assert!(!bounds(v, "trade-overflow:popup").contains(&at));
    v.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    t.settle();
    v.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    t.settle();
}

/// Losing the leverage trigger on mouse-down must fail on the actual command, including its address.
#[test]
fn leverage_apply_reaches_the_seeded_market_from_more() {
    run(
        concat!(
            module_path!(),
            "::leverage_apply_reaches_the_seeded_market_from_more"
        ),
        |t, v| {
            let button = open(t, v, "toolbar-lev");
            v.simulate_click(button.center(), Modifiers::none());
            t.settle();
            take_sent_core_commands();
            press(t, v, "toolbar-lev-apply");
            let sent = take_sent_core_commands();
            assert_eq!(sent.len(), 1, "{sent:?}");
            assert_eq!(sent[0].core, 1);
            assert!(sent[0].command.contains("SetLeverage"));
            assert!(sent[0].command.contains(MARKET));
            assert!(sent[0].command.contains("leverage: 7"));
        },
    );
}

/// Dismissing More mid-drag would lose the final slider value or the next checkbox click.
#[test]
fn take_profit_in_more_keeps_the_drag_and_checkbox_live() {
    run(
        concat!(
            module_path!(),
            "::take_profit_in_more_keeps_the_drag_and_checkbox_live"
        ),
        |t, v| {
            let button = open(t, v, "toolbar-tp");
            v.simulate_click(button.center(), Modifiers::none());
            t.settle();
            let exit = |t: &Terminal| {
                t.backend
                    .read_with(&t.cx, |b, _| b.write_aligned_group_exit(GROUP))
            };
            // The fine slider is the last 18-pixel row inside the Moon popup's padded border.
            let popup = bounds(v, "toolbar-tp-popover:popup");
            let track = |fraction: f32| {
                point(
                    popup.left() + popup.size.width * fraction,
                    popup.bottom() - px(16.),
                )
            };
            assert!(!bounds(v, "trade-overflow:popup").contains(&track(0.25)));
            v.simulate_mouse_down(track(0.25), MouseButton::Left, Modifiers::none());
            t.settle();
            let pressed = exit(t).take_profit_pct;
            v.simulate_mouse_move(track(0.45), MouseButton::Left, Modifiers::none());
            t.settle();
            v.simulate_mouse_move(track(0.8), MouseButton::Left, Modifiers::none());
            t.settle();
            v.simulate_mouse_up(track(0.8), MouseButton::Left, Modifiers::none());
            t.settle();
            assert!(pressed > 0. && exit(t).take_profit_pct > pressed);
            let mode = exit(t).take_profit_mode;
            press(t, v, "toolbar-tp-ext:box");
            assert_ne!(exit(t).take_profit_mode, mode);
            let outside = point(px(40.), px(810.));
            v.simulate_click(outside, Modifiers::none());
            t.settle();
            assert!(v.debug_bounds("toolbar-tp-popover:popup").is_none());
            v.simulate_click(outside, Modifiers::none());
            t.settle();
            assert!(v.debug_bounds("trade-overflow:popup").is_none());
        },
    );
}

/// Unmounting before blur would discard the edited S value even though its owner stayed live.
#[test]
fn sell_input_in_more_commits_on_blur() {
    run(
        concat!(module_path!(), "::sell_input_in_more_commits_on_blur"),
        |t, v| {
            let strip = open(t, v, "toolbar-sell-caption");
            double_click(t, v, point(strip.right() - px(12.), strip.center().y));
            v.simulate_input("37");
            t.settle();
            let revision = t.with_shell(|s, w, cx| {
                assert!(s.sell_input.read(cx).focus_handle(cx).is_focused(w));
                assert_eq!(s.sell_input.read(cx).value().as_ref(), "37");
                s.backend.read(cx).order_size_rev
            });
            let outside = point(px(44.), px(810.));
            v.simulate_click(outside, Modifiers::none());
            t.settle();
            t.with_shell(|s, w, cx| {
                assert!(s.sell_edit.is_none());
                assert!(!s.sell_input.read(cx).focus_handle(cx).is_focused(w));
                let exit = s.backend.read(cx).write_aligned_group_exit(GROUP);
                assert_eq!(exit.fixed_sell_slot, Some(2));
                assert_eq!(exit.fixed_sell_pcts[1], 37.);
                assert_eq!(s.backend.read(cx).order_size_rev, revision.wrapping_add(1));
            });
            assert!(v.debug_bounds("trade-overflow:popup").is_none());
        },
    );
}

/// Escape in the native field leaves the draft focused. A parent menu must not turn it
/// into a blur that saves a half-typed percentage before the user presses Enter.
#[test]
fn escape_in_more_leaves_the_same_pending_sell_as_the_row() {
    run(
        concat!(
            module_path!(),
            "::escape_in_more_leaves_the_same_pending_sell_as_the_row"
        ),
        |t, v| {
            install(t, &bars::derive(&|_| false, 2, 2));
            for (nested, draft) in [(false, "37"), (true, "48")] {
                let strip = if nested {
                    open(t, v, "toolbar-sell-caption")
                } else {
                    bounds(v, "toolbar-sell-caption")
                };
                double_click(t, v, point(strip.right() - px(12.), strip.center().y));
                let value = |t: &Terminal| {
                    t.backend.read_with(&t.cx, |b, _| {
                        b.write_aligned_group_exit(GROUP).fixed_sell_pcts[1]
                    })
                };
                let before = value(t);
                let expected = draft.parse::<f64>().unwrap();
                assert_ne!(before, expected);
                v.simulate_input(draft);
                t.settle();
                v.simulate_keystrokes("escape");
                t.settle();
                assert_eq!(value(t), before, "Escape saved S2, nested={nested}");
                t.with_shell(|s, w, cx| {
                    assert_eq!(s.sell_edit.as_ref().unwrap().1.index, 1);
                    assert_eq!(s.sell_input.read(cx).value().as_ref(), draft);
                    assert!(s.sell_input.read(cx).focus_handle(cx).is_focused(w));
                });
                v.simulate_keystrokes("enter");
                t.settle();
                assert_eq!(value(t), expected);
            }
        },
    );
}

/// A duplicated size can live in More. Its immediate writes must not cost it focus on Escape.
#[test]
fn escape_in_a_folded_size_keeps_the_input_for_the_next_digit() {
    run(
        concat!(
            module_path!(),
            "::escape_in_a_folded_size_keeps_the_input_for_the_next_digit"
        ),
        |t, v| {
            // The folded strip follows the initial selection too. Start with B2 on the right.
            t.backend
                .update(&mut t.cx, |b, _| b.set_order_size_sel(GROUP, 0));
            let mut rows = bars::derive(&|_| false, 2, 0);
            let copy = place(
                &mut rows,
                Source::Duplicate(PlaceId("trading.size_buttons".into())),
                BarId::Trading,
                2,
            );
            edit::apply(
                &mut rows,
                &BarOp::SetCount {
                    place: copy,
                    count: 6,
                },
                0,
            )
            .unwrap();
            v.simulate_resize(size(px(330.), px(820.)));
            install(t, &rows);
            assert!(v.debug_bounds("trade-place:trading.size_buttons").is_none());
            let more = bounds(v, "trading-overflow");
            v.simulate_click(more.center(), Modifiers::none());
            t.settle();
            let strip = bounds(v, "trade-place:trading.size_buttons");
            double_click(t, v, point(strip.right() - px(12.), strip.center().y));
            v.simulate_input("37");
            t.settle();
            v.simulate_keystrokes("escape");
            t.settle();
            t.with_shell(|s, w, cx| {
                assert_eq!(
                    s.backend.read(cx).write_aligned_order_sizes(GROUP).0[1],
                    37.
                );
                assert!(s.size_input.read(cx).focus_handle(cx).is_focused(w));
            });
            v.simulate_input("5");
            t.settle();
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.write_aligned_order_sizes(GROUP).0[1]),
                375.
            );
        },
    );
}

/// Removing the placement is not a request to commit the contents of its disappearing field.
#[test]
fn removing_the_sell_strip_in_more_discards_its_pending_text() {
    run(
        concat!(
            module_path!(),
            "::removing_the_sell_strip_in_more_discards_its_pending_text"
        ),
        |t, v| {
            let strip = open(t, v, "toolbar-sell-caption");
            double_click(t, v, point(strip.right() - px(12.), strip.center().y));
            v.simulate_input("37");
            t.settle();
            let (mut rows, before) = t.with_shell(|s, w, cx| {
                assert!(s.sell_input.read(cx).focus_handle(cx).is_focused(w));
                assert_eq!(s.sell_input.read(cx).value().as_ref(), "37");
                let b = s.backend.read(cx);
                (
                    b.bars(GROUP).effective.rows.clone(),
                    b.write_aligned_group_exit(GROUP),
                )
            });
            assert_ne!(before.fixed_sell_pcts[1], 37.);
            edit::apply(
                &mut rows,
                &BarOp::Remove(PlaceId("trading.sell_buttons".into())),
                0,
            )
            .unwrap();
            install(t, &rows);
            assert!(v.debug_bounds("toolbar-sell-caption").is_none());
            v.simulate_click(point(px(44.), px(810.)), Modifiers::none());
            t.settle();
            t.with_shell(|s, w, cx| {
                assert!(s.sell_edit.is_none());
                assert!(!s.sell_input.read(cx).focus_handle(cx).is_focused(w));
                assert_eq!(
                    s.backend
                        .read(cx)
                        .write_aligned_group_exit(GROUP)
                        .fixed_sell_pcts,
                    before.fixed_sell_pcts
                );
            });
        },
    );
}
