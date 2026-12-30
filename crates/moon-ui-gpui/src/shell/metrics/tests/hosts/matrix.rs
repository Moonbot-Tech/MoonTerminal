//! Visit every registered key in a real window. Only legal placements reach the hit tests.

use super::*;
use controls::*;
use gpui::{AppContext as _, WindowHandle};
use moon_core::config::presets::sections::blocks::CoinRef;
use moon_ui::Root;

mod popups;

/// Exercise the existing-window path for each launcher without starting any tool's background work.
/// Separate handles make a click routed to a different tool visible.
pub(super) fn tools(t: &mut Terminal, v: &mut VisualTestContext) {
    let [assets, monitor, screener, strategies, analytics, settings] = std::array::from_fn(|_| {
        t.cx.open_window(size(px(400.), px(300.)), |w, cx| {
            let view = cx.new(|_| gpui::Empty);
            Root::new(view, w, cx)
        })
    });
    t.backend.update(&mut t.cx, |b, _| {
        b.assets_window = Some(assets);
        b.profit_monitor_window = Some(monitor);
        b.screener_window = Some(screener);
        b.strategies_window = Some(strategies);
        b.analytics_window = Some(analytics);
        b.settings_window = Some(settings);
    });
    v.update(|w, _| w.activate_window());
    t.settle();
}

/// An independent mapping catches a swapped launcher even if both buttons open a window.
fn destination(t: &Terminal, key: &str) -> Option<WindowHandle<Root>> {
    t.backend.read_with(&t.cx, |b, _| match key {
        BALANCE => b.assets_window,
        "toolbar.profit_monitor" => b.profit_monitor_window,
        "toolbar.screener" => b.screener_window,
        "toolbar.strategies" => b.strategies_window,
        "toolbar.analytics" => b.analytics_window,
        "toolbar.settings" => b.settings_window,
        _ => None,
    })
}

/// Force one requested placement into the suffix without relying on the text's translated width.
/// The two persistent strips must still have a second copy of any mandatory key.
fn list(row: &BarId, key: &'static str, more: bool) -> (BarsSection, PlaceId) {
    let mut rows = empty();
    if *row == BarId::Trading {
        place(
            &mut rows,
            Source::Move(PlaceId("trading.stop_loss".into())),
            BarId::Trading,
            0,
        );
    }
    if more {
        for _ in 0..if matches!(row, BarId::Panel(_)) { 1 } else { 8 } {
            append(&mut rows, row, SELLS);
        }
        if REQUIRED.contains(&key) {
            append(&mut rows, row, key);
        }
    }
    let target = append(&mut rows, row, key);
    if more && REQUIRED.contains(&key) {
        append(&mut rows, row, key);
        if key == SIZES {
            edit::apply(
                &mut rows,
                &BarOp::SetCount {
                    place: target.clone(),
                    count: 2,
                },
                0,
            )
            .unwrap();
        }
    }
    (rows, target)
}

/// Observe the owner independently of the face that supplied the click coordinates.
fn popup(key: &str) -> Option<&'static str> {
    Some(match key {
        CORE => "header-core-selector:popup",
        GEAR => "core-gear-popover:popup",
        "header.ticker" => "header-ticker-frame",
        "header.quiet" => "header-quiet-gear-popover:popup",
        "header.clock" => "header-clock-popover:popup",
        "toolbar.leverage" => "toolbar-lev-popover:popup",
        TP => "toolbar-tp-popover:popup",
        STOP => "toolbar-sl-popover:popup",
        FIGURES => "fig-settings-popover:popup",
        "chart.coin_search" => "chart-coin-list",
        "chart.scale" => "tabs-scale-dropdown:menu:item:1",
        "chart.candles" => "chart-candles-popover:popup",
        "chart.graphics" => "chart-graphics-popover:popup",
        "chart.history" => "chart-history-popover:popup",
        "chart.labels" => "chart-labels-popover:popup",
        "chart.auto_figures" => "chart-auto-figures-popover:popup",
        "chart.volumes" => "chart-volumes-popover:popup",
        "chart.layout" => "chart-layout-popover:popup",
        _ => return None,
    })
}

/// Use the actual field or gear hitbox inside a compound face. Buttons use the measured centre.
fn contact(v: &mut VisualTestContext, key: &str, rect: Bounds<Pixels>) -> Point<Pixels> {
    match key {
        SIZES | SELLS | STOP | TIMEFRAMES | "header.quiet" => {
            point(rect.right() - px(12.), rect.center().y)
        }
        "toolbar.leverage" => bounds(v, "toolbar-lev").center(),
        FIGURES => bounds(v, "chart-style-gear").center(),
        _ => rect.center(),
    }
}

/// Seeded markets provide quotes and recents but have no connected search catalogue.
/// A query must replace the recent row, and clearing it must restore a selectable result.
fn pick_coin(t: &mut Terminal, v: &mut VisualTestContext) {
    let active = |t: &Terminal| {
        t.backend.read_with(&t.cx, |b, _| {
            crate::chart_tabs::blocks::chart(b, GROUP, CHART)
                .unwrap()
                .tabs[0]
                .coin
                .clone()
        })
    };
    let wanted = CoinRef::Fixed("XBETAUSDT".into());
    assert_eq!(active(t), CoinRef::Fixed(SYMBOL.into()));
    assert!(v.debug_bounds("coin-row").is_some());
    v.simulate_input("x");
    t.settle();
    assert!(v.debug_bounds("chart-coin-list").is_some());
    assert!(v.debug_bounds("coin-row").is_none());
    v.simulate_keystrokes("backspace");
    t.settle();
    let hit = bounds(v, "coin-row").center();
    v.simulate_click(hit, Modifiers::none());
    t.settle();
    assert!(v.debug_bounds("chart-coin-list").is_none());
    assert_eq!(active(t), wanted);
}

/// Check the visible result of a real press. A missing click cannot pass through a
/// comparison between two values read from the same unpainted candidate.
fn exercise(t: &mut Terminal, v: &mut VisualTestContext, key: &str, rect: Bounds<Pixels>) -> bool {
    let minute = key == TIMEFRAMES && timeframe(t) == 1440;
    let at = if minute {
        point(rect.left() + px(8.), rect.center().y)
    } else {
        contact(v, key, rect)
    };
    let viewport = v.update(|w, _| w.viewport_size());
    if !rect.contains(&at)
        || at.x < px(0.)
        || at.y < px(0.)
        || at.x >= viewport.width
        || at.y >= viewport.height
    {
        eprintln!("unreachable {key} {rect:?} at {at:?} within {viewport:?}");
        return false;
    }
    let before = t.backend.read_with(&t.cx, |b, _| {
        (b.follow, b.size_owner(GROUP), b.manual_strat_state(1).0)
    });
    let destination = destination(t, key);
    v.simulate_mouse_move(at, None, Modifiers::none());
    if matches!(key, BALANCE | SIZES | SELLS) {
        double_click(t, v, at);
    } else {
        v.simulate_click(at, Modifiers::none());
        t.settle();
    }
    if let Some(target) = destination {
        let opened = t.cx.update(|app| app.active_window()) == Some(target.into());
        v.update(|w, _| w.activate_window());
        return opened;
    }
    if let Some(id) = popup(key) {
        if v.debug_bounds(id).is_none() {
            eprintln!("missing {id} after {key} at {at:?}");
            return false;
        }
        match key {
            "toolbar.leverage" => {
                use moon_core::session::take_sent_core_commands;
                take_sent_core_commands();
                let apply = bounds(v, "toolbar-lev-apply");
                v.simulate_click(apply.center(), Modifiers::none());
                t.settle();
                let sent = take_sent_core_commands();
                return sent.iter().any(|command| {
                    command.core == 1
                        && command.command.contains("SetLeverage")
                        && command.command.contains(SYMBOL)
                });
            }
            TP => {
                let mode = |t: &Terminal| {
                    t.backend.read_with(&t.cx, |b, _| {
                        b.write_aligned_group_exit(GROUP).take_profit_mode
                    })
                };
                let was = mode(t);
                let check = bounds(v, "toolbar-tp-ext:box");
                v.simulate_click(check.center(), Modifiers::none());
                t.settle();
                return was != mode(t);
            }
            "header.clock" => {
                let city = bounds(v, "header-clock-menu:item:1");
                v.simulate_mouse_move(city.center(), None, Modifiers::none());
                v.simulate_click(city.center(), Modifiers::none());
                t.settle();
                return t
                    .backend
                    .read_with(&t.cx, |b, _| b.header_clock_zone() == Some("UTC"));
            }
            "chart.coin_search" => {
                pick_coin(t, v);
                return true;
            }
            _ => {
                let changed = popups::change(t, v, key);
                if v.debug_bounds(id).is_some() {
                    v.simulate_keystrokes("escape");
                    t.settle();
                }
                return changed && v.debug_bounds(id).is_none();
            }
        }
    }
    match key {
        SIZES | SELLS => {
            let selected = t.with_shell(|s, w, cx| {
                if key == SIZES {
                    s.size_edit.as_ref().map(|(_, cell)| {
                        (
                            cell.index,
                            s.size_input.read(cx).focus_handle(cx).is_focused(w),
                        )
                    })
                } else {
                    s.sell_edit.as_ref().map(|(_, cell, _)| {
                        (
                            cell.index,
                            s.sell_input.read(cx).focus_handle(cx).is_focused(w),
                        )
                    })
                }
            });
            let Some((index, true)) = selected else {
                return false;
            };
            let value = |t: &Terminal| {
                t.backend.read_with(&t.cx, |b, _| {
                    if key == SIZES {
                        b.write_aligned_order_sizes(GROUP).0[index]
                    } else {
                        b.write_aligned_group_exit(GROUP).fixed_sell_pcts[index]
                    }
                })
            };
            // TP switches the exit mode earlier in this walk. Both values are exact
            // after the core's extended S encoding (divide by ten, then store as f32).
            let expected = if value(t) == 25. { 45. } else { 25. };
            v.simulate_input(&expected.to_string());
            v.simulate_keystrokes("enter");
            t.settle();
            assert_eq!(value(t), expected, "{key} slot {}", index + 1);
            t.with_shell(|s, _, _| s.size_edit.is_none() && s.sell_edit.is_none())
        }
        "toolbar.live" => t.backend.read_with(&t.cx, |b, _| b.follow != before.0),
        OWN_TRADE => t
            .backend
            .read_with(&t.cx, |b, _| b.size_owner(GROUP) != before.1),
        STRATEGY => t
            .backend
            .read_with(&t.cx, |b, _| b.manual_strat_state(1).0 != before.2),
        TIMEFRAMES => timeframe(t) == if minute { 1 } else { 1440 },
        _ => panic!("register an outcome for {key}"),
    }
}

/// Lock while the menu and its hitboxes still belong to the preceding live frame.
/// Reacquire the actual placement after unlocking, since entering the editor can close More.
pub(super) fn guarded(
    t: &mut Terminal,
    v: &mut VisualTestContext,
    row: &BarId,
    target: &PlaceId,
    key: &str,
    menu: Option<&'static str>,
    rect: Bounds<Pixels>,
) -> Bounds<Pixels> {
    let at = contact(v, key, rect);
    assert!(rect.contains(&at), "{row:?} {key} {rect:?} {at:?}");
    t.check_locked_control(v, at, key);
    if let Some(menu) = menu
        && painted(t, v, row, target).is_none()
    {
        let at = bounds(v, menu).center();
        v.simulate_click(at, Modifiers::none());
        t.settle();
    }
    painted(t, v, row, target).unwrap_or_else(|| panic!("lost {row:?} {key} after unlock"))
}

/// Rebuild a minimal live row after each press. An editor or focus path surviving the old
/// placement must not satisfy the checks for its neighbour or a later copy in More.
fn visit(t: &mut Terminal, v: &mut VisualTestContext, row: BarId) {
    let _locale = crate::test_locale::force("en");
    seed(t);
    t.cx.update(|app| crate::startup::boot::install_key_interceptor(&t.backend, app));
    tools(t, v);
    let panel = matches!(row, BarId::Panel(_));
    let trigger = match row {
        BarId::Header => "header-more",
        BarId::Trading => "trading-overflow",
        BarId::Chart => "chart-more",
        BarId::Panel(_) => "button-panel-more",
        BarId::Detects => unreachable!(),
    };
    let mut failures = Vec::new();
    for more in [false, true] {
        v.simulate_resize(size(px(if more { 1180. } else { 2600. }), px(1100.)));
        dock(
            t,
            PresetMode::Manual,
            if more && panel { 110. } else { 560. },
        );
        for key in catalog() {
            if refusal(key, &row).is_some() {
                continue;
            }
            let case = format!(
                "{} | {} | {key}",
                row.as_str(),
                if more { "More" } else { "inline" }
            );
            if matches!(key, ALL_CORES | DETECTS_GEAR) {
                println!("{case} | exercised in the AUTO fixture with a Detects feed");
                continue;
            }
            let (rows, target) = list(&row, key, more);
            t.backend.update(&mut t.cx, |b, _| {
                b.layout.header_clock_zone = Some("Australia/Eucla".into());
                b.header_ticker_default = None;
                b.layout.header_ticker = None;
                b.fig_draw_mode = key == FIGURES;
                if key == "chart.coin_search" {
                    b.layout.recent_coins = None;
                    b.push_recent_coin(1, "XBETAUSDT");
                }
                if key == GEAR {
                    b.session.store_mut().core_mut(1).unwrap().core_config =
                        Some(moon_core_settings::core_config_from_proto(
                            &moon_core_settings::SharedConfig::default(),
                        ));
                }
                if key == STOP {
                    b.edit_group_exit(
                        GROUP,
                        moon_core::feed::ClientSettingsEdit::PanicIfPriceDrop(true),
                    );
                }
                if key == "toolbar.leverage" {
                    b.initialize_main_chart_target(GROUP, Some((1, SYMBOL.into())));
                }
            });
            install(t, &rows);
            let mut slot = painted(t, v, &row, &target);
            if key == GATHER {
                assert!(slot.is_none(), "Gather without detached charts");
                let chart = crate::chart_tabs::tests::pointer_target::detached_root(
                    &mut t.cx,
                    t.backend.clone(),
                    &[(1, SYMBOL)],
                );
                t.backend.update(&mut t.cx, |b, cx| {
                    b.detached_chart_windows.push((GROUP.into(), chart));
                    cx.notify();
                });
                v.update(|w, _| w.activate_window());
                t.settle();
                slot = painted(t, v, &row, &target);
            }
            let folded = more && slot.is_none();
            if folded && let Some(button) = v.debug_bounds(trigger) {
                v.simulate_click(button.center(), Modifiers::none());
                t.settle();
                slot = painted(t, v, &row, &target);
            }
            if more && !folded {
                failures.push(format!("{case} did not fold"));
            } else if let Some(rect) = slot {
                let rect = guarded(t, v, &row, &target, key, more.then_some(trigger), rect);
                let reason = match key {
                    MARKET => Some("fixture advertises one currency and no switch choices"),
                    TRADE_MODE => Some("the trade mode is a read-only tag"),
                    GATHER => Some("GPUI TestWindow has no native handle for window repositioning"),
                    _ => None,
                };
                if let Some(reason) = reason {
                    assert!(
                        rect.size.width > px(0.) && rect.size.height > px(0.),
                        "{case}"
                    );
                    println!("{case} | measured only | {reason}");
                } else if exercise(t, v, key, rect) {
                    println!("{case} | pressed");
                } else {
                    failures.push(format!("{case} did not act"));
                }
            } else {
                failures.push(format!("{case} never painted {}", target.as_str()));
            }
            if key == CORE {
                t.backend
                    .update(&mut t.cx, |b, _| b.set_active_trade_core(GROUP, 1));
            }
            if key == STRATEGY {
                t.backend.update(&mut t.cx, |b, _| {
                    b.set_manual_strat(1, false, 0);
                });
            }
            if key == GATHER {
                let (_, chart) = t
                    .backend
                    .update(&mut t.cx, |b, _| b.detached_chart_windows.pop().unwrap());
                chart
                    .update(&mut t.cx, |_, w, _| w.remove_window())
                    .unwrap();
            }
            install(t, &empty());
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The title bar borrows its shell during measurement. Every mounted visitor still needs input.
#[test]
fn header_controls_act_inline_and_in_more() {
    run(
        concat!(module_path!(), "::header_controls_act_inline_and_in_more"),
        |t, v| visit(t, v, BarId::Header),
    );
}

/// Missing dividers and folded copies must never redirect a click to a different trading control.
#[test]
fn trading_controls_act_inline_and_in_more() {
    run(
        concat!(module_path!(), "::trading_controls_act_inline_and_in_more"),
        |t, v| visit(t, v, BarId::Trading),
    );
}

/// Both the chart's own buttons and foreign faces must retain a real dispatch path in More.
#[test]
fn chart_controls_act_inline_and_in_more() {
    run(
        concat!(module_path!(), "::chart_controls_act_inline_and_in_more"),
        |t, v| visit(t, v, BarId::Chart),
    );
}

/// Overflowing a fixed-width button panel must not unmount a child's active editor.
#[test]
fn panel_controls_act_inline_and_in_more() {
    run(
        concat!(module_path!(), "::panel_controls_act_inline_and_in_more"),
        |t, v| visit(t, v, BarId::Panel(PANEL.into())),
    );
}

/// A custom row may have no native button left to signal an Overview leak. Verify real
/// placements both before and after the same account becomes the selected target.
#[test]
fn overview_suppresses_account_faces_and_keeps_its_actions_in_all_hosts() {
    run(
        concat!(
            module_path!(),
            "::overview_suppresses_account_faces_and_keeps_its_actions_in_all_hosts"
        ),
        |t, v| {
            seed(t);
            t.cx.update(|app| crate::startup::boot::install_key_interceptor(&t.backend, app));
            t.backend.update(&mut t.cx, |b, cx| {
                b.auto_dock_automatic_persistence_allowed = true;
                b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, cx);
                b.select_auto_workspace_core(GROUP, None, cx);
                b.set_auto_workspace_tab(GROUP, CHART);
            });
            t.settle();
            let all_cores = |t: &Terminal| {
                t.backend.read_with(&t.cx, |b, cx| {
                    assert!(b.is_auto_overview_scope(GROUP));
                    b.preset_charts[GROUP]
                        .named(CHART)
                        .unwrap()
                        .read(cx)
                        .preset_view(cx)
                        .main
                        .unwrap()
                        .chart_graphics
                        .history_all_cores
                })
            };
            let select = |t: &mut Terminal, core| {
                t.backend.update(&mut t.cx, |b, cx| {
                    b.select_auto_workspace_core(GROUP, core, cx)
                });
                t.settle();
            };
            let publish = |t: &mut Terminal, rows| {
                t.backend.update(&mut t.cx, |b, cx| {
                    b.install_bars(GROUP, PresetMode::Auto, Some(rows), cx)
                });
                t.settle();
            };
            for more in [false, true] {
                v.simulate_resize(size(px(if more { 1180. } else { 3200. }), px(1150.)));
                dock(t, PresetMode::Auto, if more { 110. } else { 580. });
                select(t, None);
                for (row, button) in [
                    (BarId::Trading, "trading-overflow"),
                    (BarId::Header, "header-more"),
                    (BarId::Chart, "chart-more"),
                    (BarId::Panel(PANEL.into()), "button-panel-more"),
                ] {
                    {
                        let (mut rows, witness) = if more {
                            let (rows, marker) = list(&row, "toolbar.live", true);
                            (rows, Some(marker))
                        } else {
                            (empty(), None)
                        };
                        let account: Vec<_> = [
                            controls::MARKET,
                            TRADE_MODE,
                            GEAR,
                            BALANCE,
                            STRATEGY,
                            OWN_TRADE,
                        ]
                        .into_iter()
                        .filter(|key| refusal(key, &row).is_none())
                        .map(|key| (key, append(&mut rows, &row, key)))
                        .collect();
                        if more && row == BarId::Trading {
                            // The toolbar reserves the last mode tag. Exercise the earlier one.
                            append(&mut rows, &row, TRADE_MODE);
                        }
                        publish(t, rows);
                        for core in [None, Some(1)] {
                            select(t, core);
                            if let Some(marker) = &witness {
                                assert!(painted(t, v, &row, marker).is_none());
                                for (key, id) in &account {
                                    assert!(
                                        painted(t, v, &row, id).is_none(),
                                        "{row:?} {key} did not fold"
                                    );
                                }
                                let at = bounds(v, button).center();
                                v.simulate_click(at, Modifiers::none());
                                t.settle();
                                assert!(
                                    painted(t, v, &row, marker).is_some(),
                                    "{row:?} menu did not open"
                                );
                            }
                            for (key, id) in &account {
                                assert_eq!(
                                    painted(t, v, &row, id).is_some(),
                                    core.is_some(),
                                    "{row:?} {key} core={core:?} More={more}"
                                );
                            }
                            if more {
                                v.simulate_keystrokes("escape");
                                t.settle();
                            }
                        }
                        select(t, None);
                    }
                    for key in [ALL_CORES, DETECTS_GEAR] {
                        let (rows, target) = list(&row, key, more);
                        publish(t, rows);
                        if more {
                            assert!(
                                painted(t, v, &row, &target).is_none(),
                                "{row:?} {key} did not fold"
                            );
                            let at = bounds(v, button).center();
                            v.simulate_click(at, Modifiers::none());
                            t.settle();
                        }
                        let rect = painted(t, v, &row, &target)
                            .unwrap_or_else(|| panic!("missing {row:?} {key}, More={more}"));
                        let target =
                            guarded(t, v, &row, &target, key, more.then_some(button), rect);
                        let before = all_cores(t);
                        v.simulate_click(target.center(), Modifiers::none());
                        t.settle();
                        if key == ALL_CORES {
                            assert_ne!(before, all_cores(t), "{row:?}, More={more}");
                        } else {
                            assert!(
                                v.debug_bounds("detects-view-popover:popup").is_some(),
                                "{row:?}, More={more}"
                            );
                            v.simulate_keystrokes("escape");
                            t.settle();
                            assert!(v.debug_bounds("detects-view-popover:popup").is_none());
                        }
                        println!("{row:?} | More={more} | {key} | pressed in AUTO");
                        publish(t, empty());
                    }
                }
            }
        },
    );
}
