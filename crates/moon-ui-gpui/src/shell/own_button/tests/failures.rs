//! An accepted input event and an accepted core command are different observations.

use super::*;
use moon_core::config::{KeySlot as K, LiteCfg};
use moon_core::feed::{ClientSettingsEdit, ConnStatus};

/// A ready store can outlive the receiving end of a command channel. An absorbed press
/// and a refused send must not look alike, and the old shortcuts must stay silent.
#[test]
fn refused_commands_warn_only_on_the_button_path_and_allow_panic_retry() {
    terminal(
        concat!(
            module_path!(),
            "::refused_commands_warn_only_on_the_button_path_and_allow_panic_retry"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, _| {
                orders(b, 1, A_MARKET, false);
                b.set_active_trade_core(GROUP, 1);
                b.session.disconnect_test_commands(1);
            });
            take_sent_core_commands();
            for slot in [
                K::PanicSell,
                K::PanicSell,
                K::CancelBuy,
                K::CancelAllBuys,
                K::CancelAllBuysAllCores,
                K::JoinSells,
                K::SplitOrder,
                K::ShiftBuyDown,
                K::ShiftSellUp,
            ] {
                hotkeys::WARNED.take();
                press(t, slot, true);
                assert!(hotkeys::WARNED.take().is_empty(), "{slot:?}");
                press(t, slot, false);
                assert_eq!(
                    hotkeys::WARNED.take(),
                    ["Not sent: no link to the core."],
                    "{slot:?}"
                );
                assert!(take_sent_core_commands().is_empty(), "{slot:?}");
                assert!(!face(t, &button(K::PanicSell)).pressed);
            }
            t.backend
                .update(&mut t.cx, |b, _| orders(b, 2, "XBETAUSDT", false));
            for key in [true, false] {
                press(t, K::CancelAllBuysAllCores, key);
                accepted(2, "XBETAUSDT", "CancelMarketBuys");
                if key {
                    assert!(hotkeys::WARNED.take().is_empty());
                } else {
                    assert_eq!(
                        hotkeys::WARNED.take(),
                        ["Only 1 of 2 cancellation requests were sent"]
                    );
                }
            }
        },
    );
}

/// A size, exit or strategy edit does not affect a command that carries none of them.
#[test]
fn changing_order_settings_cannot_block_an_exit_or_cancel() {
    terminal(
        concat!(
            module_path!(),
            "::changing_order_settings_cannot_block_an_exit_or_cancel"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, _| {
                b.set_active_trade_core(GROUP, 1);
                orders(b, 1, A_MARKET, false);
            });
            let saved = [
                (K::CancelBuy, "CancelMarketBuys"),
                (K::CancelAllBuys, "CancelMarketBuys"),
                (K::PanicSellOne, "MarketSellPosition"),
                (K::PanicSell, "PanicSellMarket"),
            ]
            .map(|(slot, command)| (slot, command, paint(t, &button(slot))));
            t.backend.update(&mut t.cx, |b, _| {
                b.set_order_size_sel(GROUP, 3);
                assert!(b.edit_group_exit(GROUP, ClientSettingsEdit::SelectFixedSellSlot(4)));
                let mut row = fixtures::strategy_row(0);
                row.kind_ordinal = moon_app::manual_trading::MANUAL_STRATEGY_KIND;
                b.session.store_mut().core_mut(1).unwrap().strategies = vec![row];
                b.set_manual_strat(1, true, 1);
            });
            take_sent_core_commands();
            for (slot, kind, before) in saved {
                click(t, &button(slot), before);
                accepted(1, A_MARKET, kind);
            }
        },
    );
}

/// The address is the live fleet, including newly connected bots outside this rail.
#[test]
fn fleet_cancels_the_cores_online_at_click_time() {
    terminal(
        concat!(
            module_path!(),
            "::fleet_cancels_the_cores_online_at_click_time"
        ),
        |t| {
            let all = button(K::CancelAllBuysAllCores);
            t.backend.update(&mut t.cx, |b, _| {
                for id in 1..=3 {
                    orders(b, id, A_MARKET, false);
                }
                b.session.store_mut().core_mut(3).unwrap().status = ConnStatus::Connecting;
            });
            let saved = paint(t, &all);
            t.backend.update(&mut t.cx, |b, _| {
                b.session.store_mut().core_mut(1).unwrap().status = ConnStatus::Disconnected;
                b.session.store_mut().core_mut(3).unwrap().status = ConnStatus::Ready;
                b.set_active_trade_core(GROUP, 2);
            });
            click(t, &all, saved);
            let sent = take_sent_core_commands();
            assert_eq!(sent.iter().map(|s| s.core).collect::<Vec<_>>(), [2, 3]);
            assert!(
                sent.iter()
                    .all(|s| s.command.starts_with("CancelMarketBuys"))
            );
        },
    );
}

/// The single marked chart's private amount overrides the trading core's selected size.
#[test]
fn both_entry_tooltips_match_the_private_size_on_the_wire() {
    terminal(
        concat!(
            module_path!(),
            "::both_entry_tooltips_match_the_private_size_on_the_wire"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, _| {
                b.set_active_trade_core(GROUP, 2);
                b.set_core_own_trade(1, true);
                let local = b.config.servers[0].trade.as_mut().unwrap();
                local.order_size_sel = 2;
                local.order_sizes_usd[2] = 123.5;
            });
            for slot in [K::NewLong, K::NewShort] {
                let entry = button(slot);
                let drawn = face(t, &entry);
                assert!(
                    drawn.tooltip.contains("123.5 USDT eq."),
                    "{}",
                    drawn.tooltip
                );
                click(t, &entry, drawn.activation.unwrap());
                assert!(accepted(1, A_MARKET, "PlaceOrder").contains("size: 123.5,"));
            }
        },
    );
}

/// A hidden picker silences its shortcut. A visible custom button must also let drawing end.
#[test]
fn visible_drawing_button_can_enter_and_leave_a_silenced_mode() {
    terminal(
        concat!(
            module_path!(),
            "::visible_drawing_button_can_enter_and_leave_a_silenced_mode"
        ),
        |t| {
            let cycle = button(K::SwitchFigure);
            assert!(t.backend.read_with(&t.cx, |b, _| b.fig_draw_mode));
            assert!(!face(t, &cycle).pressed);
            for key in [false, false, true] {
                let next = t.backend.read_with(&t.cx, |b, _| b.next_fig_tool());
                press(t, K::SwitchFigure, key);
                t.backend.read_with(&t.cx, |b, _| {
                    assert!(b.fig_draw_mode);
                    assert_eq!(b.fig_tool, next);
                });
                assert!(!face(t, &cycle).pressed);
            }
            t.backend.update(&mut t.cx, |b, _| {
                let mut lite = LiteCfg {
                    on: true,
                    ..Default::default()
                };
                lite.controls.insert("chart.fig_tools".into(), false);
                b.bar_cache.invalidate(GROUP);
                b.layout.lite_by_group.insert(GROUP.into(), lite);
                b.layout.lite_silence_by_group.insert(GROUP.into(), true);
            });
            assert!(face(t, &cycle).enabled() && face(t, &cycle).pressed);
            let before = t.backend.read_with(&t.cx, |b, _| b.fig_tool);
            press(t, K::SwitchFigure, true);
            t.backend.read_with(&t.cx, |b, _| {
                assert!(b.fig_draw_mode);
                assert_eq!(b.fig_tool, before);
            });
            press(t, K::SwitchFigure, false);
            assert!(!face(t, &cycle).pressed);
            assert!(!t.backend.read_with(&t.cx, |b, _| b.fig_draw_mode));
            press(t, K::SwitchFigure, false);
            assert!(face(t, &cycle).pressed);
            assert!(t.backend.read_with(&t.cx, |b, _| b.fig_draw_mode));
            press(t, K::SwitchFigure, false);
            for active in [true, false] {
                press(t, K::SellsToRect, false);
                assert_eq!(face(t, &button(K::SellsToRect)).pressed, active);
            }
            t.backend.update(&mut t.cx, |b, _| {
                b.layout.lite_silence_by_group.insert(GROUP.into(), false);
            });
            press(t, K::SwitchFigure, false);
            assert!(t.backend.read_with(&t.cx, |b, _| b.fig_draw_mode));
            assert!(face(t, &cycle).pressed);
            let next = t.backend.read_with(&t.cx, |b, _| b.next_fig_tool());
            press(t, K::SwitchFigure, true);
            assert!(
                t.backend
                    .read_with(&t.cx, |b, _| b.fig_draw_mode && b.fig_tool == next)
            );
            press(t, K::SwitchFigure, false);
            assert!(!t.backend.read_with(&t.cx, |b, _| b.fig_draw_mode));
        },
    );
}
