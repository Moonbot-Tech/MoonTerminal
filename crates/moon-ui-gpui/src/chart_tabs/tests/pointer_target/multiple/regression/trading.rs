//! Trading keys and header controls driven against isolated command channels.

use super::*;
use crate::controls::TradeMetric;
use moon_core::config::WorkspaceMode;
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

/// Leave the old chart on screen while the rail has already changed core.
fn rail(s: &mut Stand, core: CoreId) {
    s.visual.update(|_, c| {
        s.backend.update(c, |b, _| {
            b.layout
                .workspace_mode_by_group
                .insert(GROUP.into(), WorkspaceMode::AutoTrading);
            b.layout
                .auto_workspace_core_by_group
                .insert(GROUP.into(), core);
            assert!(b.workspace_action_allows_core(Some(GROUP), core));
        })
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
        let (_, warnings) = s.press(action, HotkeyPress::POINTER);
        let sent = take_sent_core_commands();
        if allowed {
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

/// The first strip's unanchored Add must not grant an exit on the second strip's stale Main.
#[test]
fn fallback_scope_belongs_to_the_visible_pane() {
    run("trading::fallback_scope_belongs_to_the_visible_pane", |s| {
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
        "trading::fallback_scope_belongs_to_the_visible_pane_beside_empty_add",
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
        "trading::fallback_scope_belongs_to_the_visible_pane_after_parking",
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
                    b.presets.live_auto.engine =
                        Some(moon_core::config::presets::DockEngine::Editor);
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
        "trading::fallback_scope_belongs_to_the_visible_pane_on_ordinary_add",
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
        rail(s, MAIN.0);
        s.visual.read(|c| {
            assert_eq!(
                lev.target(s.backend.read(c), GROUP).unwrap().core,
                Some(MAIN.0)
            )
        });
        cover(s, COPY, true);
        s.visual.read(|c| {
            let b = s.backend.read(c);
            assert!(!target.is_live(lev, b, GROUP));
            assert_eq!(lev.current(b, GROUP), Some(3.));
        });
    });
}

/// A change event from the previous editor must never follow a moving mark.
#[test]
fn size_editor_stays_with_its_owner() {
    header("size_editor_stays_with_its_owner", |s| {
        let Keys::Group(shell) = &s.keys else {
            unreachable!()
        };
        s.visual
            .update(|w, c| shell.update(c, |shell, c| shell.open_preset_edit(5, false, w, c)));
        s.draw();
        s.visual.simulate_input("321");
        let value = |s: &Stand, core| {
            s.visual.read(|c| {
                s.backend
                    .read(c)
                    .effective_order_size_state(GROUP, Some(core))
                    .0[5]
            })
        };
        assert_eq!(value(s, SECOND.0), 321.);
        cover(s, COPY, true);
        s.visual.simulate_input("9");
        assert_eq!(value(s, MAIN.0), 250.);
        assert_eq!(value(s, SECOND.0), 321.);
    });
}
