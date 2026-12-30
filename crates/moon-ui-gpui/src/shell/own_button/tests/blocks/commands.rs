//! Pointer-only control cases for each command in the preset editor.

use moon_core::config::{LiteCfg, presets::actions::WindowAction};
use moon_core::feed::ConnStatus;

use super::super::{commands::MARKET_COMMANDS, destinations};
use super::*;
use crate::{panels::shot::CAPTURES, test_support::HOVERED};

/// Use a chart and a different group core. A misdirected cancel can otherwise
/// pass a market-only assertion even if it would touch the wrong account.
#[test]
fn dock_commands_send_to_the_coin_core_or_fleet_named_by_the_painted_face() {
    terminal(
        concat!(
            module_path!(),
            "::dock_commands_send_to_the_coin_core_or_fleet_named_by_the_painted_face"
        ),
        |t| {
            let id = install(t, ButtonAction::Key(K::CancelBuy), false);
            t.backend.update(&mut t.cx, |b, cx| {
                b.config.hotkeys.split_parts = 7;
                b.set_active_trade_core(GROUP, 2);
                orders(b, 1, A_MARKET, false);
                orders(b, 2, B_MARKET, false);
                orders(b, 3, B_MARKET, false);
                b.session.store_mut().core_mut(3).unwrap().status = ConnStatus::Connecting;
                cx.notify();
            });
            for (slot, kind, fragment) in MARKET_COMMANDS.iter().copied().chain([(
                K::PanicSell,
                "PanicSellMarket",
                "on: true",
            )]) {
                let state = assign(t, id, ButtonAction::Key(slot));
                assert_eq!(state.reach, "XALPHA", "{slot:?}");
                assert!(state.tooltip.contains("CORE_A"), "{slot:?}: {state:?}");
                tap(t, BUTTON);
                let wire = accepted(1, A_MARKET, kind);
                assert!(wire.contains(fragment), "{slot:?}: {wire}");
            }
            let whole = assign(t, id, ButtonAction::Key(K::CancelAllBuys));
            assert_eq!(whole.reach, "CORE_B");
            tap(t, BUTTON);
            accepted(2, B_MARKET, "CancelMarketBuys");

            let fleet = assign(t, id, ButtonAction::Key(K::CancelAllBuysAllCores));
            assert_eq!(fleet.reach, "All cores");
            tap(t, BUTTON);
            let sent = take_sent_core_commands();
            assert_eq!(sent.len(), 2, "{sent:?}");
            for (command, (core, market)) in sent.iter().zip([(1, A_MARKET), (2, B_MARKET)]) {
                assert_eq!(command.core, core, "{command:?}");
                assert!(
                    command.command.starts_with("CancelMarketBuys")
                        && command.command.contains(market),
                    "{command:?}"
                );
            }
        },
    );
}

/// A local button must update its actual selection or drawing mode without fabricating a send.
#[test]
fn dock_size_sell_and_drawing_buttons_update_their_live_owners() {
    terminal(
        concat!(
            module_path!(),
            "::dock_size_sell_and_drawing_buttons_update_their_live_owners"
        ),
        |t| {
            let id = install(t, ButtonAction::Key(K::OrderSize(0)), false);
            t.backend.update(&mut t.cx, |b, cx| {
                b.bar_cache.invalidate(GROUP);
                b.layout.lite_by_group.insert(
                    GROUP.into(),
                    LiteCfg {
                        on: false,
                        ..Default::default()
                    },
                );
                assert!(b.fig_draw_mode);
                cx.notify();
            });
            for i in 0..6 {
                for slot in [K::OrderSize(i), K::SellPreset(i)] {
                    let state = assign(t, id, ButtonAction::Key(slot));
                    assert_eq!(state.reach, "group");
                    tap(t, BUTTON);
                    assert!(take_sent_core_commands().is_empty(), "{slot:?}");
                    t.backend.read_with(&t.cx, |b, _| {
                        let trade = &b.config.group_ref(GROUP).unwrap().trade;
                        match slot {
                            K::OrderSize(_) => assert_eq!(trade.order_size_sel, i),
                            K::SellPreset(_) => assert_eq!(trade.exit.fixed_sell_slot, Some(i + 1)),
                            _ => unreachable!(),
                        }
                    });
                }
            }
            // The picker is visible. A switch is a cycle on the first click and every later click.
            let face = assign(t, id, ButtonAction::Key(K::SwitchFigure));
            assert!(!face.pressed && face.reach.is_empty());
            for _ in 0..2 {
                let next = t.backend.read_with(&t.cx, |b, _| b.next_fig_tool());
                tap(t, BUTTON);
                t.settle();
                t.backend.read_with(&t.cx, |b, _| {
                    assert!(b.fig_draw_mode);
                    assert_eq!(b.fig_tool, next);
                });
                assert!(!shown(t, "Button").pressed);
            }
            // Switching tools leaves the temporary sell zone and advances from the user's tool.
            let next = t.backend.read_with(&t.cx, |b, _| b.next_fig_tool());
            assign(t, id, ButtonAction::Key(K::SellsToRect));
            tap(t, BUTTON);
            assert!(take_sent_core_commands().is_empty());
            t.backend
                .read_with(&t.cx, |b, _| assert!(b.sells_zone_armed()));
            assign(t, id, ButtonAction::Key(K::SwitchFigure));
            tap(t, BUTTON);
            assert!(take_sent_core_commands().is_empty());
            t.backend.read_with(&t.cx, |b, _| {
                assert!(b.fig_draw_mode);
                assert_eq!(b.fig_tool, next);
                assert!(!b.sells_zone_armed());
            });
        },
    );
}

/// The cut tool stands over the drawing state, so a button is lit by what its press will end.
///
/// Mutation: leave the cut tool out of `Toggle::Drawing`, and with the picker hidden the button
/// stays lit under it and its press turns drawing off instead of taking a figure tool.
#[test]
fn dock_drawing_buttons_answer_for_the_cut_tool() {
    terminal(
        concat!(
            module_path!(),
            "::dock_drawing_buttons_answer_for_the_cut_tool"
        ),
        |t| {
            let id = install(t, ButtonAction::Key(K::SwitchFigure), false);
            for hidden in [false, true] {
                t.backend.update(&mut t.cx, |b, cx| {
                    let mut lite = LiteCfg {
                        on: hidden,
                        ..Default::default()
                    };
                    lite.controls.insert("chart.fig_tools".into(), !hidden);
                    b.layout.lite_by_group.insert(GROUP.into(), lite);
                    b.bar_cache.invalidate(GROUP);
                    cx.notify();
                });
                t.settle();
                let cut = |t: &mut Terminal| {
                    t.backend.update(&mut t.cx, |b, cx| {
                        b.toggle_cut();
                        assert!(b.cut_armed() && b.fig_draw_mode && !b.sells_zone_armed());
                        cx.notify();
                    });
                    t.settle();
                };

                // Lit over drawing where the picker is hidden, and repainted as the tool is taken.
                assert_eq!(
                    assign(t, id, ButtonAction::Key(K::SwitchFigure)).pressed,
                    hidden
                );
                let next = t.backend.read_with(&t.cx, |b, _| b.next_fig_tool());
                cut(t);
                assert!(!shown(t, "Button").pressed, "hidden: {hidden}");
                tap(t, BUTTON);
                t.settle();
                t.backend.read_with(&t.cx, |b, _| {
                    assert!(!b.cut_armed() && b.fig_draw_mode);
                    assert_eq!(b.fig_tool, next);
                });
                assert_eq!(shown(t, "Button").pressed, hidden);

                // The sell zone takes the place of the cut tool, and gives way to it.
                assign(t, id, ButtonAction::Key(K::SellsToRect));
                cut(t);
                assert!(!shown(t, "Button").pressed);
                tap(t, BUTTON);
                t.settle();
                assert!(shown(t, "Button").pressed);
                (t.backend).read_with(&t.cx, |b, _| {
                    assert!(b.sells_zone_armed() && !b.cut_armed())
                });
                cut(t);
                assert!(!shown(t, "Button").pressed);
                assert!(take_sent_core_commands().is_empty());
                t.backend.update(&mut t.cx, |b, cx| {
                    assert!(b.end_tool_modes());
                    cx.notify();
                });
            }
        },
    );
}

/// Navigation and screenshot actions target the marked strip even when its peer is first.
#[test]
fn dock_navigation_and_capture_use_the_second_marked_chart() {
    terminal(
        concat!(
            module_path!(),
            "::dock_navigation_and_capture_use_the_second_marked_chart"
        ),
        |t| {
            let id = install(t, ButtonAction::Key(K::ScalePlus), true);
            HOVERED.set(Some(t.window.window_id()));
            let target = destinations::hover(t, B_MARKET);
            destinations::rest(t);
            assign(t, id, ButtonAction::Key(K::ChartShot));
            CAPTURES.set(Some(Vec::new()));
            tap(t, BUTTON);
            assert_eq!(CAPTURES.take().unwrap(), [target]);
            destinations::check_navigation(t, "dock", |t, slot| {
                let state = assign(t, id, ButtonAction::Key(slot));
                if slot != K::SwitchCharts {
                    assert_eq!(state.activation.unwrap().mark().unwrap().pane, target);
                }
                tap(t, BUTTON);
            });
        },
    );
}

/// Open the five real singleton destinations by pointer, including the deferred launcher.
#[test]
fn dock_launchers_open_the_named_windows() {
    terminal(
        concat!(module_path!(), "::dock_launchers_open_the_named_windows"),
        |t| {
            let id = install(t, ButtonAction::Window(WindowAction::Settings), false);
            for action in WindowAction::ALL {
                let handle = |t: &Terminal| destinations::opened(t, action);
                assert!(handle(t).is_none());
                assign(t, id, ButtonAction::Window(action));
                tap(t, BUTTON);
                t.settle();
                let target = handle(t).unwrap_or_else(|| panic!("missing {action:?}"));
                target
                    .update(&mut t.cx, |_, window, _| window.remove_window())
                    .unwrap();
                t.cx.run_until_parked();
            }
            t.cx.quit();
        },
    );
}
