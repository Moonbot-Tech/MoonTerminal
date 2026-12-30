//! Trading keys and header controls driven against isolated command channels.

use super::*;
use crate::controls::TradeMetric;
use moon_core::config::{WorkspaceMode, presets::PresetMode};
use moon_core::feed::{ExchangeId, Level, OrderBook};
use moon_core::market::{MarketQuantityUnit, OrderSizeRules};
use moon_core::session::take_sent_core_commands;
use moon_core::venue::CoreVenue;

/// Cover one strip without removing it from the workspace.
fn cover(s: &mut Stand, name: &str, covered: bool) {
    let host = view(s, name);
    s.visual
        .update(|w, c| host.update(c, |t, c| moon_ui::Panel::set_active(t, !covered, w, c)));
}

/// Use the mode switch and the actual editor dock so both strips survive rail changes.
fn run(name: &str, check: impl FnOnce(&mut Stand) + Send + 'static) {
    run_in(name, PresetMode::Auto, check);
}

/// Let the Shell park the copy from its actual topology when leaving either mode.
fn run_in(name: &str, mode: PresetMode, check: impl FnOnce(&mut Stand) + Send + 'static) {
    use moon_core::config::{
        paths,
        presets::{Axis, DockEngine, PresetNode, PresetTopology, Sections, user},
    };
    with_cores(&format!("{}::{name}", module_path!()), move |app, b| {
        app.update(|c| crate::persistence::dock_persist::register_panels(c, b.clone(), 0.));
        b.update(app, |b, _| {
            *b.session.store_mut() = fixtures::core_store(4, 1, 0, 0, 0);
            b.presets.group_mut(GROUP);
            b.presets_writable = true;
            b.config.charts_split_by_core = false;
        });
        let mut s = Stand::group(app, b.clone());
        s.register_group();
        let dock = match mode {
            PresetMode::Auto => {
                event(&mut s, |b, c| {
                    assert!(b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, c))
                });
                s.draw();
                "auto_dock"
            }
            PresetMode::Manual => "manual_dock",
        };
        let tree = PresetTopology {
            engine: Some(DockEngine::Editor),
            center: PresetNode::Split {
                axis: Axis::Horizontal,
                children: [BARE, COPY]
                    .into_iter()
                    .map(|name| {
                        (
                            PresetNode::Panel {
                                name: name.into(),
                                fixed_px: None,
                                bare: false,
                            },
                            None,
                        )
                    })
                    .collect(),
                fixed_px: None,
            },
            ..Default::default()
        };
        let preset = user::snapshot(
            "Pair",
            mode,
            Sections::from([(dock.into(), serde_json::json!(tree))]),
        )
        .unwrap();
        let id = b.update(app, |b, _| {
            b.presets
                .add_user(&paths::user_presets_dir(), preset, &[], false)
                .unwrap()
        });
        let Keys::Group(shell) = &s.keys else {
            unreachable!()
        };
        s.visual
            .update(|w, c| shell.update(c, |s, c| assert!(s.switch_preset(mode, &id, w, c))));
        s.draw();
        let copy = view(&s, COPY);
        s.visual.update(|_, c| {
            let main = copy.read(c).main.clone();
            main.update(c, |m, c| m.replace_or_focus(SECOND.0, SECOND.1.into(), c));
        });
        s.draw();
        check(&mut s);
        drop(copy);
        finish(s);
    });
}

/// Move the actual rail and let the Shell consume the revision before pressing a key.
fn rail(s: &mut Stand, core: CoreId) {
    event(s, |b, c| {
        b.select_auto_workspace_core(GROUP, Some(core), c);
        assert!(b.workspace_action_allows_core(Some(GROUP), core));
        assert_eq!(b.scoped_trade_core(GROUP), Some(core));
    });
}

/// Verify both direction and delivery at the synthetic session boundary.
fn exits(s: &mut Stand, market: (CoreId, &str), allowed: bool) {
    for (action, command) in [
        (
            HotkeyAction::CancelBuy,
            format!("CancelMarketBuys {{ market: {:?} }}", market.1),
        ),
        (
            HotkeyAction::PanicSell,
            format!("PanicSellMarket {{ market: {:?}, on: true }}", market.1),
        ),
    ] {
        s.visual.read(|c| {
            let b = s.backend.read(c);
            assert_eq!(b.window_target(GROUP), WindowTarget::Market(key(market)));
            assert!(b.hovered_chart.is_none());
        });
        take_sent_core_commands();
        let (aimed, warnings) = s.press(action, HotkeyPress::POINTER);
        let sent = take_sent_core_commands();
        if allowed {
            assert_eq!(aimed, [key(market)], "{command}: {warnings:?}");
            assert_eq!(sent.len(), 1, "{command}: {sent:?}, {warnings:?}");
            assert_eq!(sent[0].core, market.0);
            assert_eq!(sent[0].command, command);
        } else {
            assert!(sent.is_empty(), "{sent:?}");
            assert_eq!(
                warnings,
                [rust_i18n::t!("errors.order_scope", market = market.1).to_string()]
            );
        }
    }
}

/// Check the exact recipients at the session boundary and return the notices for this press.
fn cancel_buys(s: &mut Stand, action: HotkeyAction, repeat: bool, cores: &[CoreId]) -> Vec<String> {
    take_sent_core_commands();
    WARNED.take();
    let press = HotkeyPress { repeat, key: None };
    assert!(s.dispatch(action, press));
    let sent = take_sent_core_commands();
    assert_eq!(sent.len(), cores.len(), "{sent:?}");
    for (request, core) in sent.iter().zip(cores) {
        assert_eq!(request.core, *core);
        assert_eq!(
            request.command,
            format!("CancelMarketBuys {{ market: {:?} }}", FIRST.1)
        );
    }
    WARNED.take()
}

/// Falling back to MANUAL in Overview would cancel unseen orders. A detached chart still
/// owns its core, and only the separate all-bots key may reach the whole fleet.
#[test]
fn cancel_all_buys_respects_the_window_scope() {
    use HotkeyAction::{CancelAllBuys, CancelAllBuysAllCores};
    with_cores(
        concat!(
            module_path!(),
            "::cancel_all_buys_respects_the_window_scope"
        ),
        |app, backend| {
            let mut s = pair(app, backend.clone());
            let cores = [MAIN.0, FIRST.0, SECOND.0, THIRD.0];
            event(&mut s, |b, _| {
                for core in cores {
                    let mut order = fixtures::order_row(0, &[]);
                    order.filled = false;
                    order.fill_pct = 0.;
                    order.status = "BuySet".into();
                    b.session
                        .store_mut()
                        .core_mut(core)
                        .unwrap()
                        .apply(moon_core::feed::FeedMsg::Orders(vec![order].into()));
                }
                b.set_active_trade_core(GROUP, THIRD.0);
            });
            assert!(cancel_buys(&mut s, CancelAllBuys, false, &[THIRD.0]).is_empty());
            event(&mut s, |b, c| {
                assert!(b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, c));
                assert!(b.is_auto_overview_scope(GROUP));
                assert_eq!(b.active_trade_core(GROUP), Some(THIRD.0));
            });
            for repeat in [false, true, true, false] {
                let warnings = cancel_buys(&mut s, CancelAllBuys, repeat, &[]);
                if repeat {
                    assert!(warnings.is_empty());
                } else {
                    assert_eq!(
                        warnings,
                        [rust_i18n::t!("hotkeys.cancel_all_buys_no_core").to_string()]
                    );
                }
            }
            assert!(cancel_buys(&mut s, CancelAllBuysAllCores, false, &cores).is_empty());
            let (mut detached, _) = Stand::detached(app, backend, &[MAIN]);
            assert!(cancel_buys(&mut detached, CancelAllBuys, false, &[MAIN.0]).is_empty());
            rail(&mut s, SECOND.0);
            assert!(cancel_buys(&mut s, CancelAllBuys, false, &[SECOND.0]).is_empty());
            // Closing a chart can enqueue a relay reset on the next window update.
            detached.close();
            finish(s);

            let empty = app.update(|cx| fixtures::backend(Vec::new(), cx));
            let mut manual = Stand::group(app, empty);
            take_sent_core_commands();
            WARNED.take();
            assert!(!manual.dispatch(CancelAllBuys, HotkeyPress::POINTER));
            assert!(take_sent_core_commands().is_empty());
            assert!(WARNED.take().is_empty());
            manual.close();
        },
    );
}

/// A fresh hit on a market in this group outranks the AUTO rail for both kinds of stack.
#[test]
fn pointed_anchor_and_add_cancel_only_on_the_pointed_core() {
    run(
        "pointed_anchor_and_add_cancel_only_on_the_pointed_core",
        |s| {
            for comparison in [false, true] {
                if comparison {
                    s.tabs(|t, c| t.open_compare_tab(THIRD.0, THIRD.1.into(), c));
                } else {
                    s.add_tab(7, &[THIRD]);
                }
                s.draw();
                rail(s, FIRST.0);
                s.draw();
                s.point_at(THIRD);
                s.tabs(|t, c| {
                    let active = t.active_stack().unwrap();
                    assert_eq!(
                        active.read(c).compare_anchor(),
                        comparison.then(|| key(THIRD))
                    );
                    assert_eq!(t.backend.read(c).scoped_trade_core(GROUP), Some(FIRST.0));
                });
                take_sent_core_commands();
                let (aimed, warnings) = s.press(HotkeyAction::CancelBuy, HotkeyPress::POINTER);
                assert_eq!(aimed, [key(THIRD)], "{warnings:?}");
                let sent = take_sent_core_commands();
                assert_eq!(sent.len(), 1, "{sent:?}");
                assert_eq!(sent[0].core, THIRD.0);
                assert_eq!(
                    sent[0].command,
                    format!("CancelMarketBuys {{ market: {:?} }}", THIRD.1)
                );
            }
        },
    );
}

/// A comparison leads the header and its exits must obey the same rail as Main.
#[test]
fn comparison_anchor_obeys_the_rail() {
    run("comparison_anchor_obeys_the_rail", |s| {
        s.tabs(|t, c| t.open_compare_tab(THIRD.0, THIRD.1.into(), c));
        s.draw();
        s.point_off_charts();
        cover(s, COPY, true);
        rail(s, FIRST.0);
        exits(s, THIRD, false);
        rail(s, THIRD.0);
        exits(s, THIRD, true);
    });
}

/// A rail retarget of a Shared Main would compete with its preset and displace coins repeatedly.
#[test]
fn shared_main_has_one_writer() {
    run("shared_main_has_one_writer", |s| {
        define(
            s,
            BARE,
            TabKind::Main,
            None,
            CoinRef::Shared,
            CoreRef::Uid(MAIN.0),
        );
        rail(s, SECOND.0);
        let before = s.visual.read(|c| s.backend.read(c).chart_specs.len());
        let notices = Rc::new(Cell::new(0));
        let count = notices.clone();
        let _watch = s
            .visual
            .update(|_, c| c.observe(&s.backend, move |_, _| count.set(count.get() + 1)));
        for _ in 0..3 {
            s.tabs(|t, c| {
                t.sync_auto_workspace_chart(c);
                t.follow_coins(c);
                assert_eq!(t.main.read(c).active_target(c).unwrap().0, MAIN.0);
                // Even with a cold catalog this must not enqueue a rail retry.
                assert!(t.auto_workspace_chart_state.last_attempt.is_none());
                assert_eq!(t.backend.read(c).chart_specs.len(), before);
            });
        }
        assert_eq!(notices.get(), 0);
    });
}

/// Scrolling Main's selection away must revoke editor keys without changing legacy routing.
#[test]
fn scrolled_single_main_refuses_market_keys() {
    super::run("trading::scrolled_single_main_refuses_market_keys", |s| {
        order(s, &[BARE]);
        let scroll = s.tabs(|t, c| {
            t.main.update(c, |m, c| {
                m.set_layout(
                    Some(chart_persist::StackLayoutMode::Scroll),
                    None,
                    Some(960),
                    c,
                );
                m.set_layout_columns(Some(1), Some(true), None, c);
                m.open_or_focus(THIRD.0, THIRD.1.into(), ChartHistoryScope::Default, c);
                m.expand_for_scroll(c)
            })
        });
        s.draw();
        scroll.scroll_to_item_strict(2, gpui::ScrollStrategy::Top);
        s.draw();
        s.point_off_charts();
        s.visual.read(|c| {
            let b = s.backend.read(c);
            let state = &b.preset_charts[GROUP].by_name[BARE];
            assert_eq!(state.target, Some(key(FIRST)));
            assert!(state.panes.iter().all(|p| p.market != key(FIRST)));
            assert!(state.panes.iter().any(|p| p.market == key(THIRD)));
        });
        take_sent_core_commands();
        s.press(HotkeyAction::CancelBuy, HotkeyPress::POINTER);
        let sent = take_sent_core_commands();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].core, FIRST.0);
        assert!(sent[0].command.contains(FIRST.1));
        // Compare both routing policies on the very same painted frame.
        s.visual.update(|_, c| {
            s.backend.update(c, |b, _| {
                assert_eq!(b.workspace_mode(GROUP), WorkspaceMode::Classic);
                b.presets.group_mut(GROUP).live_manual.engine =
                    Some(moon_core::config::presets::DockEngine::Editor);
            });
        });
        for action in [HotkeyAction::CancelBuy, HotkeyAction::NewLong] {
            s.visual.read(|c| {
                let b = s.backend.read(c);
                let state = b.single_editor_strip(GROUP).expect("one marked strip");
                assert!(b.hovered_chart.is_none());
                assert!(state.visible && !state.numbered);
                assert_eq!(state.target, Some(key(FIRST)));
                assert!(state.panes.iter().all(|p| p.market != key(FIRST)));
                assert!(state.panes.iter().any(|p| p.market == key(THIRD)));
            });
            take_sent_core_commands();
            let (aimed, warnings) = s.press(action, HotkeyPress::POINTER);
            let sent = take_sent_core_commands();
            assert!(sent.is_empty(), "{action:?}: {sent:?}");
            assert!(aimed.is_empty());
            assert_eq!(
                warnings,
                [rust_i18n::t!("hotkeys.market_entry.no_market").to_string()]
            );
        }
    });
}

/// Check the actual session commands with the pointer away from every chart.
fn horizontal_keys(s: &mut Stand, visible: bool) {
    s.point_off_charts();
    for (action, command) in [
        (HotkeyAction::CancelBuy, "CancelMarketBuys"),
        (HotkeyAction::NewLong, "size: 250.0,"),
    ] {
        take_sent_core_commands();
        let (_, warnings) = s.press(action, HotkeyPress::POINTER);
        let sent = take_sent_core_commands();
        if visible {
            assert_eq!(sent.len(), 1, "{action:?}: {sent:?} {warnings:?}");
            assert_eq!(sent[0].core, SECOND.0);
            assert!(sent[0].command.contains(command) && sent[0].command.contains(SECOND.1));
        } else {
            assert!(sent.is_empty(), "{action:?}: {sent:?}");
            assert_eq!(
                warnings,
                [rust_i18n::t!("hotkeys.market_entry.no_market").to_string()]
            );
        }
    }
}

/// Scroll over the tile gutter so chart zoom cannot consume the horizontal wheel.
fn horizontal_scroll(s: &mut Stand, delta: f32) {
    let height = s.visual.update(|w, _| w.viewport_size().height);
    s.visual.simulate_event(gpui::ScrollWheelEvent {
        position: point(px(48.), height - px(3.)),
        delta: gpui::ScrollDelta::Pixels(point(px(delta), px(0.))),
        ..Default::default()
    });
    s.draw();
}

/// A painted edge still owns keys. Evicting the entire selected column must
/// revoke both commands until it scrolls back, without repeated visibility wakes.
fn horizontal(name: &str, comparison: bool, rows: u8) {
    super::run(&format!("trading::{name}"), move |s| {
        order(s, &[BARE]);
        event(s, |b, _| {
            seed(b);
            b.manual_mut().set_order_size_sel(GROUP, Some(SECOND.0), 5);
            b.presets.group_mut(GROUP).live_manual.engine =
                Some(moon_core::config::presets::DockEngine::Editor);
        });
        let stack_mode = Some(chart_persist::StackLayoutMode::Scroll);
        let direction = Some(StackOrientation::Horizontal);
        let coins = [SECOND, MAIN, FIRST, THIRD];
        let updates = Rc::new(Cell::new(0));
        let count = updates.clone();
        let _watch = if comparison {
            let stack = s.add_tab(7, &coins);
            s.visual.update(|_, c| {
                stack.update(c, |a, c| {
                    a.set_orientation(direction, c);
                    a.set_layout(stack_mode, None, Some(960), c);
                    a.set_layout_columns(Some(rows), Some(true), None, c);
                    a.restore_compare(Some(key(SECOND)), false, c);
                });
                c.observe(&stack, move |_, _| count.set(count.get() + 1))
            })
        } else {
            let main = s.tabs(|t, c| {
                t.main.update(c, |m, c| {
                    m.close_all(c);
                    m.set_orientation(direction, c);
                    m.set_layout(stack_mode, None, Some(960), c);
                    m.set_layout_columns(Some(rows), Some(true), None, c);
                    for (core, coin) in coins {
                        m.open_or_focus(core, coin.into(), ChartHistoryScope::Default, c);
                    }
                    m.expand_for_scroll(c);
                });
                t.main.clone()
            });
            s.visual
                .update(|_, c| c.observe(&main, move |_, _| count.set(count.get() + 1)))
        };
        s.draw();
        horizontal_keys(s, true);
        horizontal_scroll(s, -480.);
        horizontal_keys(s, true);
        horizontal_scroll(s, -9999.);
        horizontal_keys(s, false);
        // The same scrolled layout in a legacy window keeps its earlier key policy.
        s.visual.update(|_, c| {
            s.backend.update(c, |b, _| {
                b.presets.group_mut(GROUP).live_manual.engine = None;
            })
        });
        horizontal_keys(s, true);
        s.visual.update(|_, c| {
            s.backend.update(c, |b, _| {
                b.presets.group_mut(GROUP).live_manual.engine =
                    Some(moon_core::config::presets::DockEngine::Editor);
            })
        });
        s.draw();
        updates.set(0);
        for _ in 0..3 {
            s.visual.simulate_frame();
        }
        assert_eq!(updates.get(), 0);
        horizontal_scroll(s, 9999.);
        horizontal_keys(s, true);
    });
}

/// The last column of a divided Main cannot authorize a trade on the first.
#[test]
fn horizontal_main_market_keys() {
    horizontal("horizontal_main_market_keys", false, 2);
}

/// A plain horizontal Main scrolls one tile at a time.
#[test]
fn horizontal_single_row_market_keys() {
    horizontal("horizontal_single_row_market_keys", false, 1);
}

/// A new Fit tile has no settings until render. Its first overlay pass must use them.
#[test]
fn fit_first_reveal_rebuilds_once() {
    super::run("trading::fit_first_reveal_rebuilds_once", |s| {
        order(s, &[BARE]);
        let stack = s.tabs(|tabs, c| {
            let stack = tabs.restored_add_stack(7, ChartBucket::Shared, c);
            stack.update(c, |a, c| {
                a.set_candle_view(
                    Some(moon_core::market::CandleViewCfg {
                        tf_min: 60,
                        ..Default::default()
                    }),
                    c,
                );
                fill(a, &[FIRST, SECOND], c);
            });
            tabs.watch_regular_stack_target(&stack, c);
            tabs.add.push((7, ChartBucket::Shared, stack.clone()));
            stack
        });
        s.show(Tab::Add(7, ChartBucket::Shared));
        s.visual.read(|c| {
            let panels: Vec<_> = stack.read(c).chart_panels().collect();
            assert_eq!(panels.len(), 2);
            for panel in panels {
                assert!(panel.read(c).accepts_pointer_rest());
                assert_eq!(panel.read(c).forced_overlay_syncs, 1);
            }
        });
    });
}

/// Count forced rebuilds in both stack implementations while the first tile
/// stays clipped, then reveal it without waiting for a later idle frame.
#[test]
fn clipped_tiles_skip_forced_syncs() {
    super::run("trading::clipped_tiles_skip_forced_syncs", |s| {
        order(s, &[BARE]);
        let mode = Some(chart_persist::StackLayoutMode::Scroll);
        let direction = Some(StackOrientation::Horizontal);
        let first = s.tabs(|t, c| {
            t.main.update(c, |m, c| {
                m.set_orientation(direction, c);
                m.set_layout(mode, None, Some(960), c);
                m.set_layout_columns(Some(1), Some(true), None, c);
                m.open_or_focus(THIRD.0, THIRD.1.into(), ChartHistoryScope::Default, c);
                m.expand_for_scroll(c);
                m.chart_panels().next().unwrap().clone()
            })
        });
        check_clipped(s, first, 101);
        let stack = s.add_tab(7, &[FIRST, SECOND, THIRD]);
        let first = s.visual.update(|_, c| {
            stack.update(c, |a, c| {
                a.set_orientation(direction, c);
                a.set_layout(mode, None, Some(960), c);
                a.set_layout_columns(Some(1), Some(true), None, c);
                a.chart_panels().next().unwrap().clone()
            })
        });
        check_clipped(s, first, 103);
    });
}

/// Scroll within the last column to exercise both unchanged and moved frames.
fn check_clipped(s: &mut Stand, panel: Entity<ChartPanel>, index: usize) {
    s.draw();
    horizontal_scroll(s, -9999.);
    let before = s.visual.read(|c| {
        assert!(!panel.read(c).accepts_pointer_rest());
        panel.read(c).forced_overlay_syncs
    });
    s.draw();
    horizontal_scroll(s, 10.);
    s.visual.read(|c| {
        assert!(!panel.read(c).accepts_pointer_rest());
        assert_eq!(panel.read(c).forced_overlay_syncs, before);
    });
    let (core, market) = s.visual.read(|c| panel.read(c).active_target().unwrap());
    let mut buy = fixtures::order_row(index, &[]);
    let uid = buy.uid;
    buy.market.clone_from(&market);
    buy.market_display.clone_from(&market);
    buy.coin = market.trim_end_matches("USDT").into();
    buy.filled = false;
    buy.fill_pct = 0.;
    buy.status = "BuySet".into();
    event(s, |b, _| {
        b.session
            .store_mut()
            .core_mut(core)
            .unwrap()
            .apply(moon_core::feed::FeedMsg::Orders(vec![buy].into()));
    });
    let height = s.visual.update(|w, _| w.viewport_size().height);
    s.visual.simulate_event(gpui::ScrollWheelEvent {
        position: point(px(48.), height - px(3.)),
        delta: gpui::ScrollDelta::Pixels(point(px(9999.), px(0.))),
        ..Default::default()
    });
    s.visual.update(|w, c| {
        w.refresh();
        let _ = w.draw(c);
        assert!(panel.read(c).accepts_pointer_rest());
        assert_eq!(panel.read(c).forced_overlay_syncs, before + 1);
        assert!(
            panel
                .read(c)
                .debug_data_handle()
                .order_render_probe(core, &market, uid)
                .expect("visible tile")
                .has_order,
            "first visible frame missing {uid} for {market}"
        );
    });
}

/// Only single-market keys may lose the comparison anchor when its tile leaves the viewport.
/// Check the full binding table without invoking global actions such as Reset Windows.
fn anchor_actions(s: &mut Stand, visible: bool) {
    use crate::hotkeys::{DISPATCH, ExitScope, HotkeyAction as A, Step, action_of};

    s.point_off_charts();
    assert!(cancel_buys(s, A::CancelAllBuys, false, &[SECOND.0]).is_empty());
    let slot = usize::from(!visible);
    assert!(s.dispatch(A::ManualStrategy(slot), HotkeyPress::POINTER));
    s.visual.read(|cx| {
        let Keys::Detached(host) = &s.keys else {
            unreachable!()
        };
        let b = s.backend.read(cx);
        assert_eq!(
            b.manual().manual_strat_active(SECOND.0),
            Some(slot as u64 + 1)
        );
        for step in DISPATCH {
            let action = match step {
                Step::Builtin(key) => key.action,
                Step::Slot(slot) => action_of(*slot, &b.config.hotkeys),
            };
            let needs_coin = matches!(
                action,
                A::CancelBuy
                    | A::PanicSell
                    | A::PanicSellOne
                    | A::JoinSells
                    | A::ClickImmunity { .. }
                    | A::SplitOrder { .. }
                    | A::ShiftOrder { .. }
                    | A::NewLong
                    | A::NewShort
            );
            let (target, scope) = host.read(cx).window_target(action, cx);
            if needs_coin && !visible {
                assert_eq!(target, WindowTarget::NoChart, "{action:?}");
                assert!(scope == ExitScope::Covered, "{action:?}");
            } else {
                assert_eq!(target, WindowTarget::Market(key(SECOND)), "{action:?}");
                assert!(scope == ExitScope::Independent, "{action:?}");
            }
        }
    });
}

/// Clipping a detached anchor must block market entries without disabling core-wide cancellation.
#[test]
fn detached_horizontal_anchor_keys() {
    with_cores(
        concat!(module_path!(), "::detached_horizontal_anchor_keys"),
        |app, b| {
            b.update(app, |b, _| {
                seed(b);
                b.manual_mut().set_order_size_sel(GROUP, Some(SECOND.0), 5);
                b.presets.group_mut(GROUP).live_manual.engine =
                    Some(moon_core::config::presets::DockEngine::Editor);
            });
            let (mut s, stack) = Stand::detached(app, b.clone(), &[SECOND, MAIN, FIRST, THIRD]);
            s.visual.update(|_, c| {
                stack.update(c, |a, c| {
                    a.set_orientation(Some(StackOrientation::Horizontal), c);
                    a.set_layout(
                        Some(chart_persist::StackLayoutMode::Scroll),
                        None,
                        Some(960),
                        c,
                    );
                    a.set_layout_columns(Some(1), Some(true), None, c);
                    a.restore_compare(Some(key(SECOND)), false, c);
                })
            });
            s.draw();
            horizontal_keys(&mut s, true);
            horizontal_scroll(&mut s, -9999.);
            s.visual.read(|c| {
                assert!(
                    !stack
                        .read(c)
                        .chart_panels()
                        .next()
                        .unwrap()
                        .read(c)
                        .accepts_pointer_rest()
                )
            });
            horizontal_keys(&mut s, false);
            b.update(app, |b, _| {
                b.presets.group_mut(GROUP).live_manual.engine = None
            });
            horizontal_keys(&mut s, true);
            b.update(app, |b, _| {
                b.presets.group_mut(GROUP).live_manual.engine =
                    Some(moon_core::config::presets::DockEngine::Editor)
            });
            horizontal_scroll(&mut s, 9999.);
            horizontal_keys(&mut s, true);
            event(&mut s, |b, _| {
                let mut buy = fixtures::order_row(0, &[]);
                buy.filled = false;
                buy.fill_pct = 0.;
                buy.status = "BuySet".into();
                let mut strategies = vec![fixtures::strategy_row(0), fixtures::strategy_row(1)];
                for (i, row) in strategies.iter_mut().enumerate() {
                    row.kind_ordinal = moon_app::manual_trading::MANUAL_STRATEGY_KIND;
                    b.set_strat_slot_strategy(SECOND.0, i, row.name.clone());
                }
                let core = b.session.store_mut().core_mut(SECOND.0).unwrap();
                core.apply(moon_core::feed::FeedMsg::Orders(vec![buy].into()));
                core.apply(moon_core::feed::FeedMsg::Strategies(strategies));
            });
            anchor_actions(&mut s, true);
            horizontal_scroll(&mut s, -9999.);
            anchor_actions(&mut s, false);
            s.close();
        },
    );
}

/// A comparison's anchor leads only while some of its tile is still in view.
#[test]
fn horizontal_anchor_market_keys() {
    horizontal("horizontal_anchor_market_keys", true, 1);
}

/// A covered editor strip cannot provide a fallback entry or exit, even when it is the only one.
#[test]
fn covered_single_editor_strip_refuses_market_keys() {
    run("covered_single_editor_strip_refuses_market_keys", |s| {
        rail(s, SECOND.0);
        s.point_off_charts();
        order(s, &[COPY]);
        cover(s, COPY, true);
        for action in [HotkeyAction::CancelBuy, HotkeyAction::NewLong] {
            take_sent_core_commands();
            let (aimed, warnings) = s.press(action, HotkeyPress::POINTER);
            assert!(take_sent_core_commands().is_empty(), "{action:?}");
            assert!(aimed.is_empty());
            assert_eq!(
                warnings,
                [rust_i18n::t!("hotkeys.market_entry.no_market").to_string()]
            );
        }
    });
}

/// The first strip's unanchored Add must not grant an exit on the second strip's stale Main.
#[test]
fn fallback_scope_belongs_to_the_visible_pane() {
    run("fallback_scope_belongs_to_the_visible_pane", |s| {
        s.point_off_charts();
        rail(s, FIRST.0);
        cover(s, BARE, true);
        for add in [false, true] {
            if add {
                s.add_tab(7, &[THIRD]);
            }
            s.visual.read(|c| {
                let b = s.backend.read(c);
                assert_eq!(b.window_target(GROUP), WindowTarget::Market(key(SECOND)));
                assert_eq!(b.tab_charts.contains_key(GROUP), add);
            });
            for action in [HotkeyAction::CancelBuy, HotkeyAction::PanicSellOne] {
                take_sent_core_commands();
                let (_, warnings) = s.press(action, HotkeyPress::POINTER);
                assert!(take_sent_core_commands().is_empty(), "covered Add: {add}");
                assert_eq!(
                    warnings,
                    [rust_i18n::t!("errors.order_scope", market = SECOND.1).to_string()]
                );
            }
        }
        cover(s, BARE, false);
        cover(s, COPY, true);
        s.point_off_charts();
        exits(s, THIRD, true);
    });
}

/// Empty Add contributes no market and cannot change the authority for Main.
#[test]
fn fallback_scope_belongs_to_the_visible_pane_beside_empty_add() {
    run(
        "fallback_scope_belongs_to_the_visible_pane_beside_empty_add",
        |s| {
            s.add_tab(8, &[]);
            s.point_off_charts();
            rail(s, FIRST.0);
            exits(s, SECOND, false);
            rail(s, SECOND.0);
            exits(s, SECOND, true);
        },
    );
}

/// The last editor strip must not inherit the previous Add publication's authority.
#[test]
fn fallback_scope_belongs_to_the_visible_pane_after_parking() {
    run(
        "fallback_scope_belongs_to_the_visible_pane_after_parking",
        |s| {
            s.add_tab(9, &[SECOND]);
            s.point_off_charts();
            // Keep the stale publication until the next leading-strip refresh.
            let stale = s
                .visual
                .read(|c| s.backend.read(c).tab_charts[GROUP].clone());
            event(s, |b, c| {
                b.sync_chart_hosts(GROUP, &[COPY.into()], &[BARE.into()], c);
            });
            rail(s, FIRST.0);
            s.visual.update(|_, c| {
                s.backend.update(c, |b, _| {
                    assert_eq!(b.preset_charts[GROUP].live().next().unwrap().0, COPY);
                    assert_eq!(b.window_target(GROUP), WindowTarget::Market(key(SECOND)));
                    b.set_tab_charts(GROUP, stale);
                })
            });
            exits(s, SECOND, false);
        },
    );
}

/// Ordinary Add exits remain independent both beside a covered copy and after it leaves.
#[test]
fn fallback_scope_belongs_to_the_visible_pane_on_ordinary_add() {
    run(
        "fallback_scope_belongs_to_the_visible_pane_on_ordinary_add",
        |s| {
            s.add_tab(7, &[THIRD]);
            rail(s, FIRST.0);
            s.point_off_charts();
            cover(s, COPY, true);
            for single in [false, true] {
                if single {
                    order(s, &[BARE]);
                }
                take_sent_core_commands();
                s.press(HotkeyAction::CancelBuy, HotkeyPress::POINTER);
                let sent = take_sent_core_commands();
                assert_eq!(sent.len(), 1, "{sent:?}");
                assert_eq!(sent[0].core, THIRD.0);
                assert_eq!(
                    sent[0].command,
                    format!("CancelMarketBuys {{ market: {:?} }}", THIRD.1)
                );
            }
        },
    );
}

/// The real mode switch parks the copy with its set, even across repeated rail changes.
#[test]
fn mode_flip_parks_its_only_set() {
    run("mode_flip_parks_its_only_set", |s| {
        let copy = view(s, COPY);
        let (num, _, stack) = s
            .visual
            .update(|_, c| copy.update(c, |t, c| t.ordinary_tab(vec![key(THIRD)], c).unwrap()));
        for core in [FIRST.0, SECOND.0] {
            rail(s, core);
            event(s, |b, c| {
                assert!(b.set_workspace_mode(GROUP, WorkspaceMode::Classic, c))
            });
            s.draw();
            s.tabs(|t, c| {
                let b = t.backend.read(c);
                assert!(
                    b.preset_charts[GROUP]
                        .parked
                        .iter()
                        .any(|name| name == COPY)
                );
                assert!(t.add_stack(num, &ChartBucket::Shared).is_none());
                assert_eq!(b.chart_specs.iter().filter(|s| s.num == num).count(), 1);
            });
            event(s, |b, c| {
                assert!(b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, c))
            });
            s.draw();
            let owner = view(s, COPY);
            s.visual.read(|c| {
                assert_eq!(
                    owner.read(c).add_stack(num, &ChartBucket::Shared),
                    Some(stack.clone())
                );
                assert_eq!(stack.read(c).coins(c), [key(THIRD)]);
            });
        }
    });
}

/// A parked MANUAL strip must drain switches even after the bounded log has rolled over.
/// The returned tab must not send a market key for its old coin.
#[test]
fn parked_strip_closes_switched_markets() {
    run_in(
        "parked_strip_closes_switched_markets",
        PresetMode::Manual,
        |s| {
            let copy = view(s, COPY);
            let (num, bucket, stack) = s
                .visual
                .update(|_, c| copy.update(c, |t, c| t.ordinary_tab(vec![key(THIRD)], c).unwrap()));
            let detached = switching::detach_add(s);
            s.visual
                .update(|_, c| detached.update(c, |a, c| fill(a, &[THIRD, FIRST], c)));
            let focus = |s: &mut Stand| {
                assert_eq!(view(s, COPY), copy);
                s.visual.update(|_, c| {
                    copy.update(c, |tabs, c| {
                        tabs.active = Tab::Custom(num, bucket.clone());
                        assert_eq!(tabs.active_stack(), Some(stack.clone()));
                        tabs.sync_inactive_chart_visibility(c);
                        tabs.sync_main_chart_target(c);
                        c.notify();
                    });
                });
                s.draw();
                cover(s, BARE, true);
                s.point_off_charts();
            };
            focus(s);
            take_sent_core_commands();
            let (aimed, warnings) = s.press(HotkeyAction::CancelBuy, HotkeyPress::POINTER);
            assert_eq!(aimed, [key(THIRD)], "{warnings:?}");
            let sent = take_sent_core_commands();
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0].core, THIRD.0);
            cover(s, BARE, false);
            event(s, |b, c| {
                assert!(b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, c));
            });
            s.draw();
            s.visual.read(|c| {
                assert!(
                    s.backend.read(c).preset_charts[GROUP]
                        .parked
                        .iter()
                        .any(|n| n == COPY)
                );
                assert_eq!(stack.read(c).coins(c), [key(THIRD)]);
                assert_eq!(detached.read(c).coins(c), [key(THIRD), key(FIRST)]);
            });
            event(s, |b, _| b.note_market_switches(vec![SECOND.0, THIRD.0]));
            event(s, |b, _| b.note_market_switches(vec![MAIN.0; 65]));
            s.visual.read(|c| {
                assert_eq!(detached.read(c).coins(c), [key(FIRST)]);
                assert!(stack.read(c).coins(c).is_empty());
                assert!(copy.read(c).main.read(c).active_target(c).is_none());
            });
            event(s, |b, c| {
                assert!(b.set_workspace_mode(GROUP, WorkspaceMode::Classic, c));
            });
            s.draw();
            focus(s);
            s.visual.read(|c| {
                assert_eq!(
                    s.backend.read(c).window_target(GROUP),
                    WindowTarget::NoChart
                );
            });
            take_sent_core_commands();
            let (aimed, _) = s.press(HotkeyAction::CancelBuy, HotkeyPress::POINTER);
            assert!(take_sent_core_commands().is_empty(), "{aimed:?}");
            assert!(aimed.is_empty());
            s.visual
                .read(|c| assert!(stack.read(c).coins(c).is_empty()));
            switching::close_add(s);
        },
    );
}

/// With neither strip exposed the refusal must explain why no exit reached a core.
#[test]
fn covered_strips_explain_refusal() {
    run("covered_strips_explain_refusal", |s| {
        rail(s, FIRST.0);
        s.point_off_charts();
        cover(s, BARE, true);
        cover(s, COPY, true);
        for action in [HotkeyAction::CancelBuy, HotkeyAction::PanicSell] {
            take_sent_core_commands();
            let (aimed, warnings) = s.press(action, HotkeyPress::POINTER);
            assert!(aimed.is_empty());
            assert!(take_sent_core_commands().is_empty());
            assert_eq!(
                warnings,
                [rust_i18n::t!("hotkeys.market_entry.no_market").to_string()]
            );
        }
    });
}

/// Reuse the same account, dock and previous exit presses through a park and return.
#[test]
fn add_exits_after_parking() {
    run("add_exits_after_parking", |s| {
        rail(s, FIRST.0);
        s.add_tab(7, &[THIRD]);
        s.point_off_charts();
        cover(s, COPY, true);
        let started = std::time::Instant::now();
        exits(s, THIRD, true);
        cover(s, COPY, false);
        event(s, |b, c| {
            b.sync_chart_hosts(GROUP, &[COPY.into()], &[BARE.into()], c)
        });
        exits(s, SECOND, false);
        order(s, &[BARE, COPY]);
        cover(s, COPY, true);
        s.point_off_charts();
        take_sent_core_commands();
        let (aimed, warnings) = s.press(HotkeyAction::CancelBuy, HotkeyPress::POINTER);
        assert_eq!(aimed, [key(THIRD)]);
        assert!(warnings.is_empty());
        let sent = take_sent_core_commands();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].core, THIRD.0);
        assert_eq!(
            sent[0].command,
            format!("CancelMarketBuys {{ market: {:?} }}", THIRD.1)
        );
        let (aimed, warnings) = s.press(HotkeyAction::PanicSell, HotkeyPress::POINTER);
        assert_eq!(aimed, [key(THIRD)]);
        assert!(warnings.is_empty());
        let sent = take_sent_core_commands();
        // A fast second press reaches the market but cannot disarm it.
        if started.elapsed() < Duration::from_millis(500) {
            assert!(sent.is_empty(), "{sent:?}");
        }
        if sent.is_empty() {
            assert!(
                s.visual
                    .read(|c| s.backend.read(c).is_panic_armed(THIRD.0, THIRD.1))
            );
        } else {
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0].core, THIRD.0);
            assert_eq!(
                sent[0].command,
                format!("PanicSellMarket {{ market: {:?}, on: false }}", THIRD.1)
            );
        }
    });
}

/// The rail still controls a marked coin in AUTO.
#[test]
fn auto_rail_owns_marked_leverage() {
    run("auto_rail_owns_marked_leverage", |s| {
        rail(s, MAIN.0);
        event(s, |b, _| {
            let hosts = b.preset_charts.get_mut(GROUP).unwrap();
            hosts.rested = Some(hosts.by_name[COPY].panes[0].clone());
        });
        s.visual.read(|c| {
            let target = TradeMetric::Lev.target(s.backend.read(c), GROUP).unwrap();
            assert_eq!(target.core, Some(MAIN.0));
            assert_eq!(target.market.as_deref(), Some(SECOND.1));
        });
    });
}

/// Each core has a private size selection and reports leverage for just its own coin.
fn seed(b: &mut Backend) {
    *b.session.store_mut() = fixtures::core_store(4, 1, 0, 0, 0);
    for ((core, market), lev) in [(MAIN, 3), (SECOND, 7)] {
        b.set_core_own_trade(core, true);
        b.manual_mut().set_order_size_sel(GROUP, Some(core), 0);
        b.manual_mut()
            .set_order_size_value(GROUP, Some(core), 5, 250.);
        b.session
            .store_mut()
            .core_mut(core)
            .unwrap()
            .assets
            .leverage
            .insert(market.into(), lev);
        b.session
            .seed_venue(core, CoreVenue::from_id(ExchangeId::new(core as _)), "USDT");
        b.session.market_source().seed_market(
            core,
            market,
            1.,
            OrderSizeRules {
                unit: MarketQuantityUnit::Coins,
                min_order_usd: Some(1.),
            },
            &OrderBook {
                bids: vec![Level {
                    price: 99.,
                    qty: 5.,
                }],
                asks: vec![Level {
                    price: 101.,
                    qty: 6.,
                }],
            },
        );
    }
}

/// Keep the real Shell toolbar mounted and publish a second strip in that window.
fn header(name: &str, check: impl FnOnce(&mut Stand) + Send + 'static) {
    with_cores(&format!("{}::{name}", module_path!()), |app, b| {
        b.update(app, |b, _| seed(b));
        let mut s = Stand::group(app, b.clone());
        s.register_group();
        let copy = s
            .visual
            .update(|w, c| build(&b, COPY, Some(key(SECOND)), w, c));
        order(&mut s, &[BARE, COPY]);
        s.visual.update(|_, c| {
            b.update(c, |b, _| b.set_active_trade_core(GROUP, MAIN.0));
            let pane = b.read(c).preset_charts[GROUP].by_name[COPY].panes[0]
                .pane
                .entity_id();
            copy.update(c, |t, c| t.remember_rest(pane, c));
        });
        s.draw();
        assert_eq!(s.active_chart().unwrap().market, key(SECOND));
        check(&mut s);
        drop(copy);
        finish(s);
    });
}

/// Clicking the rightmost size must change only the marked core and reach the wire on entry.
#[test]
fn marked_size_click_and_entry() {
    header("marked_size_click_and_entry", |s| {
        let bounds = s.visual.debug_bounds("toolbar-size-caption").unwrap();
        let mut pos = bounds.center();
        pos.x = bounds.right() - px(15.);
        s.visual.simulate_click(pos, Modifiers::default());
        s.visual.run_until_parked();
        s.visual.read(|c| {
            let b = s.backend.read(c);
            assert_eq!(b.active_trade_core(GROUP), Some(MAIN.0));
            assert_eq!(b.effective_order_size_state(GROUP, Some(MAIN.0)).1, 0);
            assert_eq!(b.effective_order_size_state(GROUP, Some(SECOND.0)).1, 5);
        });
        cover(s, BARE, true);
        take_sent_core_commands();
        s.press(HotkeyAction::NewLong, HotkeyPress::POINTER);
        let sent = take_sent_core_commands();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0].core, SECOND.0);
        assert_eq!(sent[0].action, "place order");
        assert!(
            sent[0].command.contains(&format!("market: {:?}", SECOND.1))
                && sent[0].command.contains("size: 250.0,"),
            "{sent:?}"
        );
    });
}

/// The leverage popup must show and apply the marked market, then forget a covered target.
#[test]
fn marked_leverage_click() {
    header("marked_leverage_click", |s| {
        let lev = TradeMetric::Lev;
        let target = s
            .visual
            .read(|c| lev.target(s.backend.read(c), GROUP).unwrap());
        take_sent_core_commands();
        for id in ["toolbar-lev", "toolbar-lev-apply"] {
            let at = s.visual.debug_bounds(id).expect(id).center();
            s.visual.simulate_click(at, Modifiers::default());
            s.draw();
        }
        let sent = take_sent_core_commands();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0].core, SECOND.0);
        assert_eq!(
            sent[0].command,
            format!("SetLeverage {{ market: {:?}, leverage: 7 }}", SECOND.1)
        );
        cover(s, COPY, true);
        s.visual.read(|c| {
            let b = s.backend.read(c);
            assert!(!target.is_live(lev, b, GROUP));
            assert_eq!(lev.current(b, GROUP), Some(3.));
        });
    });
}

/// A virtual list retains scrolled-out entities. Its old leverage popup must lose write access.
#[test]
fn scrolled_mark_releases_header() {
    header("scrolled_mark_releases_header", |s| {
        let copy = view(s, COPY);
        let stack = s.visual.update(|_, c| {
            copy.update(c, |t, c| {
                let stack = t.restored_add_stack(7, ChartBucket::Shared, c);
                stack.update(c, |p, c| {
                    fill(p, &[SECOND, THIRD], c);
                    p.show_both_tiles(c);
                });
                t.watch_regular_stack_target(&stack, c);
                t.add.push((7, ChartBucket::Shared, stack.clone()));
                t.active = Tab::Add(7, ChartBucket::Shared);
                t.sync_main_chart_target(c);
                let pane = stack.read(c).chart_panels().next().unwrap().entity_id();
                t.remember_rest(pane, c);
                stack
            })
        });
        let old = s.visual.read(|c| {
            let b = s.backend.read(c);
            assert_eq!(b.size_core(GROUP), Some(SECOND.0));
            TradeMetric::Lev.target(b, GROUP).unwrap()
        });
        s.visual
            .update(|_, c| stack.update(c, AddChartStack::show_second_tile));
        s.visual.run_until_parked();
        assert!(s.active_chart().is_none());
        s.visual.read(|c| {
            let b = s.backend.read(c);
            assert!(b.preset_charts[GROUP].active().is_none());
            assert_eq!(b.preset_charts[GROUP].by_name[COPY].panes.len(), 1);
            assert!(!old.is_live(TradeMetric::Lev, b, GROUP));
            assert_eq!(b.size_core(GROUP), Some(MAIN.0));
            assert_eq!(TradeMetric::Lev.current(b, GROUP), Some(3.));
        });
        s.point_off_charts();
        cover(s, BARE, true);
        take_sent_core_commands();
        s.press(HotkeyAction::CancelBuy, HotkeyPress::POINTER);
        let sent = take_sent_core_commands();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0].core, THIRD.0);
        assert_eq!(
            sent[0].command,
            format!("CancelMarketBuys {{ market: {:?} }}", THIRD.1)
        );
    });
}

/// A covered Main cannot supply leverage to an unanchored tab of several coins.
#[test]
fn covered_leverage_is_not_a_fallback() {
    header("covered_leverage_is_not_a_fallback", |s| {
        event(s, |b, _| {
            let h = b.preset_charts.get_mut(GROUP).unwrap();
            h.rested = Some(h.by_name[BARE].panes[0].clone());
        });
        let old = s
            .visual
            .read(|c| TradeMetric::Lev.target(s.backend.read(c), GROUP).unwrap());
        let copy = view(s, COPY);
        s.visual.update(|_, c| {
            copy.update(c, |t, c| {
                let stack = t.restored_add_stack(7, ChartBucket::Shared, c);
                stack.update(c, |p, c| fill(p, &[FIRST, THIRD], c));
                t.add.push((7, ChartBucket::Shared, stack));
                t.active = Tab::Add(7, ChartBucket::Shared);
                t.sync_main_chart_target(c);
            })
        });
        cover(s, BARE, true);
        s.visual.read(|c| {
            let b = s.backend.read(c);
            assert!(!old.is_live(TradeMetric::Lev, b, GROUP));
            assert!(TradeMetric::Lev.current(b, GROUP).is_none());
            assert!(TradeMetric::Lev.target(b, GROUP).is_none());
        });
    });
}

/// A rejection on a different core must not be attributed to the sizes on screen.
#[test]
fn size_tip_uses_the_marked_core() {
    use moon_core_settings::{
        CoreConfigArea, CoreConfigEditPhase, CoreConfigEditRow, CoreConfigRejection, FieldMask,
        SharedConfig, core_config_from_proto,
    };
    header("size_tip_uses_the_marked_core", |s| {
        let mismatch = CoreConfigRejection::Areas(vec![CoreConfigArea::Manual]);
        let edit = CoreConfigEditRow {
            phase: CoreConfigEditPhase::GaveUp,
            submitted_at_ms: 1,
            config: core_config_from_proto(&SharedConfig::default()),
            touched: FieldMask::EMPTY,
            mismatches: Some(mismatch.clone()),
        };
        s.visual.update(|_, c| {
            s.backend.update(c, |b, _| {
                let tip = |b: &Backend| crate::controls::toolbar::size_rejection(b, GROUP, MAIN.0);
                b.session
                    .store_mut()
                    .core_mut(MAIN.0)
                    .unwrap()
                    .core_config_edit = Some(edit.clone());
                assert_eq!(tip(b), None);
                b.session
                    .store_mut()
                    .core_mut(SECOND.0)
                    .unwrap()
                    .core_config_edit = Some(edit);
                assert_eq!(
                    tip(b).unwrap(),
                    crate::controls::core_config_rejection_caption(Some(&mismatch))
                        .unwrap()
                        .to_string()
                );
            })
        });
    });
}

/// Typed digits stay together on the original core until Blur or Enter.
#[test]
fn size_editor_stays_with_its_owner() {
    header("size_editor_stays_with_its_owner", |s| {
        let Keys::Group(shell) = &s.keys else {
            unreachable!()
        };
        s.visual
            .update(|w, c| shell.update(c, |shell, c| shell.open_preset_edit(5, false, w, c)));
        s.draw();
        s.visual.simulate_input("2");
        let value = |s: &Stand, core| {
            s.visual.read(|c| {
                s.backend
                    .read(c)
                    .effective_order_size_state(GROUP, Some(core))
                    .0[5]
            })
        };
        assert_eq!(value(s, SECOND.0), 2.);
        cover(s, COPY, true);
        s.draw();
        s.visual.simulate_input("51");
        assert_eq!(value(s, MAIN.0), 250.);
        assert_eq!(value(s, SECOND.0), 251.);
    });
}
