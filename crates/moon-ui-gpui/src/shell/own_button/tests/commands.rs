//! Compare the actual commands and local effects with the same keys on the same live window.

use super::*;
use moon_core::config::{KeySlot as K, LiteCfg};
use moon_core::feed::{ConnStatus, FeedMsg};

/// Expected wire payloads shared by the key, direct callback and real dock hit tests.
pub(super) const MARKET_COMMANDS: &[(K, &str, &str)] = &[
    (K::CancelBuy, "CancelMarketBuys", "market:"),
    (K::PanicSellOne, "MarketSellPosition", "market:"),
    (K::JoinSells, "JoinSells", "short: false"),
    (K::NewLong, "PlaceOrder", "short: false"),
    (K::NewShort, "PlaceOrder", "short: true"),
    (K::SplitOrder, "SplitOrderForMarket", "parts: 3"),
    (K::SplitOrderX, "SplitOrderForMarket", "parts: 7"),
    (
        K::ShiftBuyUp,
        "ShiftOrdersPercent",
        "sell: false, percent: 1",
    ),
    (
        K::ShiftBuyDown,
        "ShiftOrdersPercent",
        "sell: false, percent: -1",
    ),
    (
        K::ShiftSellUp,
        "ShiftOrdersPercent",
        "sell: true, percent: 1",
    ),
    (
        K::ShiftSellDown,
        "ShiftOrdersPercent",
        "sell: true, percent: -1",
    ),
];

/// Both split counts and all four shift directions must survive the shared route.
#[test]
fn market_buttons_and_keys_queue_the_same_market_commands() {
    terminal(
        concat!(
            module_path!(),
            "::market_buttons_and_keys_queue_the_same_market_commands"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, _| {
                orders(b, 1, A_MARKET, false);
                b.config.hotkeys.split_parts = 7;
            });
            for &(slot, kind, fragment) in MARKET_COMMANDS {
                take_sent_core_commands();
                press(t, slot, true);
                let key = accepted(1, A_MARKET, kind);
                assert!(key.contains(fragment), "{slot:?}: {key}");
                press(t, slot, false);
                let clicked = accepted(1, A_MARKET, kind);
                assert_eq!(clicked, key, "{slot:?}");
            }
        },
    );
}

/// A group command must ignore the chart's core. The fleet command ignores the rail
/// and includes each ready core, even if a disconnected one still holds order rows.
#[test]
fn whole_core_and_fleet_use_the_addresses_on_their_faces() {
    terminal(
        concat!(
            module_path!(),
            "::whole_core_and_fleet_use_the_addresses_on_their_faces"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, _| {
                for id in 1..=3 {
                    orders(b, id, A_MARKET, false);
                }
                b.set_active_trade_core(GROUP, 2);
                b.session.store_mut().core_mut(3).unwrap().status = ConnStatus::Connecting;
            });
            let whole = button(K::CancelAllBuys);
            assert_eq!(face(t, &whole).reach, "CORE_B");
            for key in [true, false] {
                press(t, K::CancelAllBuys, key);
                accepted(2, A_MARKET, "CancelMarketBuys");
            }
            t.backend.update(&mut t.cx, |b, _| {
                b.layout
                    .workspace_mode_by_group
                    .insert(GROUP.into(), WorkspaceMode::AutoTrading);
                b.layout
                    .auto_workspace_core_by_group
                    .insert(GROUP.into(), 2);
            });
            let all = button(K::CancelAllBuysAllCores);
            assert_eq!(face(t, &all).reach, "All cores");
            for key in [true, false] {
                press(t, K::CancelAllBuysAllCores, key);
                let sent = take_sent_core_commands();
                assert_eq!(
                    sent.iter().map(|s| s.core).collect::<Vec<_>>(),
                    [1, 2],
                    "{sent:?}"
                );
                for cmd in sent {
                    assert!(
                        cmd.command.starts_with("CancelMarketBuys")
                            && cmd.command.contains(A_MARKET)
                    );
                }
            }
        },
    );
}

/// An armed snapshot changes the action before any local toggle. A second press
/// through either input within the debounce interval cannot undo the first.
#[test]
fn panic_tracks_order_lines_and_debounces_across_both_inputs() {
    terminal(
        concat!(
            module_path!(),
            "::panic_tracks_order_lines_and_debounces_across_both_inputs"
        ),
        |t| {
            let panic = button(K::PanicSell);
            let before = paint(t, &panic);
            let rev = t.backend.read_with(&t.cx, |b, _| b.manual.panic_rev());
            t.backend
                .update(&mut t.cx, |b, _| orders(b, 1, A_MARKET, true));
            assert_eq!(t.backend.read_with(&t.cx, |b, _| b.manual.panic_rev()), rev);
            let armed = face(t, &panic);
            assert!(armed.pressed);
            assert_eq!(armed.text(), "Stop Panic · XALPHA");
            let custom = Button {
                label: Some("Exit".into()),
                ..panic.clone()
            };
            assert_eq!(face(t, &custom).text(), "Exit · Stop Panic · XALPHA");
            assert_eq!(
                face(t, &custom).tooltip,
                "Exit · Stop Panic · XALPHA · CORE_A"
            );
            assert!(!face(t, &button(K::PanicSellOne)).pressed);
            click(t, &panic, before);
            assert!(take_sent_core_commands().is_empty());
            click(t, &panic, armed.activation.unwrap());
            assert!(accepted(1, A_MARKET, "PanicSellMarket").contains("on: false"));
            assert!(!face(t, &panic).pressed);
            press(t, K::PanicSell, false);
            press(t, K::PanicSell, true);
            assert!(take_sent_core_commands().is_empty());
            assert!(!face(t, &panic).pressed);
            t.backend.update(&mut t.cx, |b, _| {
                b.session
                    .store_mut()
                    .core_mut(1)
                    .unwrap()
                    .apply(FeedMsg::Orders(Vec::new().into()));
                b.tick_panic_local();
            });
            assert!(!face(t, &panic).pressed);
        },
    );
}

/// A pre-existing caption must not reorder the command in the face or its tooltip.
#[test]
fn legacy_caption_controls_are_invisible_to_the_face_and_tip() {
    terminal(
        concat!(
            module_path!(),
            "::legacy_caption_controls_are_invisible_to_the_face_and_tip"
        ),
        |t| {
            let mut custom = button(K::PanicSell);
            custom.label = Some("Can\u{202e}cel\u{200b} Buy".into());
            let state = face(t, &custom);
            assert_eq!(state.caption, "Cancel Buy");
            assert_eq!(state.tooltip, "Cancel Buy · Panic Sell · XALPHA · CORE_A");
            custom.label = Some("\u{200b} \u{202e}".into());
            assert_eq!(face(t, &custom).text(), "Panic Sell · XALPHA");
        },
    );
}

/// Two user captions can differ only past the last visible glyph.
#[test]
fn long_custom_label_and_the_real_command_are_both_recoverable() {
    terminal(
        concat!(
            module_path!(),
            "::long_custom_label_and_the_real_command_are_both_recoverable"
        ),
        |t| {
            for last in ['1', '2'] {
                let label = format!("{}{last}", "W".repeat(63));
                let custom = Button {
                    label: Some(label.clone()),
                    ..button(K::NewLong)
                };
                let tip = face(t, &custom).tooltip;
                assert!(
                    tip.contains(&label) && tip.contains("New Long · XALPHA · CORE_A"),
                    "{tip}"
                );
            }
        },
    );
}

/// Once Stop has been validated, expiration of the armed override must not send ON instead.
#[test]
fn panic_button_keeps_its_direction_after_the_snapshot_reverts() {
    terminal(
        concat!(
            module_path!(),
            "::panic_button_keeps_its_direction_after_the_snapshot_reverts"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, _| {
                assert!(!b.is_panic_armed(1, A_MARKET));
                let sent = b.manual_mut().panic_sell_button_result(
                    1,
                    A_MARKET.into(),
                    false,
                    (GROUP, "Button"),
                );
                assert_eq!(sent, moon_app::manual_trading::PanicPress::Accepted);
                assert!(!b.is_panic_armed(1, A_MARKET));
            });
            assert!(accepted(1, A_MARKET, "PanicSellMarket").contains("on: false"));
        },
    );
}

/// Starting with the key must protect a click on a freshly painted Stop Panic button too.
#[test]
fn panic_key_and_button_share_the_burst_in_both_directions() {
    terminal(
        concat!(
            module_path!(),
            "::panic_key_and_button_share_the_burst_in_both_directions"
        ),
        |t| {
            press(t, K::PanicSell, true);
            assert!(accepted(1, A_MARKET, "PanicSellMarket").contains("on: true"));
            assert!(face(t, &button(K::PanicSell)).pressed);
            hotkeys::WARNED.take();
            press(t, K::PanicSell, false);
            assert!(take_sent_core_commands().is_empty());
            assert!(hotkeys::WARNED.take().is_empty());
            assert!(face(t, &button(K::PanicSell)).pressed);
            // The guard uses std::time::Instant rather than the GPUI executor's test clock.
            std::thread::sleep(std::time::Duration::from_millis(510));
            press(t, K::PanicSell, false);
            assert!(accepted(1, A_MARKET, "PanicSellMarket").contains("on: false"));
            assert!(!face(t, &button(K::PanicSell)).pressed);
        },
    );
}

/// A direct caption click has always been immediate. It cannot consume the next key.
#[test]
fn caption_clicks_remain_independent_of_the_shared_guard() {
    terminal(
        concat!(
            module_path!(),
            "::caption_clicks_remain_independent_of_the_shared_guard"
        ),
        |t| {
            use gpui::{Modifiers, VisualTestContext};
            use moon_core_settings::{SharedConfig, core_config_from_proto};
            t.backend.update(&mut t.cx, |b, cx| {
                b.session.store_mut().core_mut(1).unwrap().core_config =
                    Some(core_config_from_proto(&SharedConfig::default()));
                cx.notify();
            });
            t.settle();
            let mut view = VisualTestContext::from_window(t.window.into(), &t.cx);
            let mut caption = || {
                let at = view
                    .debug_bounds("chart-action-PanicSell")
                    .expect("caption")
                    .center();
                view.simulate_mouse_move(at, None, Modifiers::none());
                view.simulate_click(at, Modifiers::none());
            };
            take_sent_core_commands();
            caption();
            assert!(accepted(1, A_MARKET, "PanicSellMarket").contains("on: true"));
            press(t, K::PanicSell, true);
            assert!(accepted(1, A_MARKET, "PanicSellMarket").contains("on: false"));
            caption();
            assert!(accepted(1, A_MARKET, "PanicSellMarket").contains("on: true"));
        },
    );
}

/// Exercise the key and button against the same sparse grants. Adjacent slots stay silent.
#[test]
fn order_slots_and_drawing_modes_match_keys_without_unmuting_hidden_keys() {
    terminal(
        concat!(
            module_path!(),
            "::order_slots_and_drawing_modes_match_keys_without_unmuting_hidden_keys"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, _| {
                b.bar_cache.invalidate(GROUP);
                b.layout.lite_by_group.insert(
                    GROUP.into(),
                    LiteCfg {
                        on: false,
                        ..Default::default()
                    },
                );
            });
            for key in [true, false] {
                for i in 0..6 {
                    press(t, K::OrderSize(i), key);
                    assert!(face(t, &button(K::OrderSize(i))).pressed);
                    press(t, K::SellPreset(i), key);
                    assert!(face(t, &button(K::SellPreset(i))).pressed);
                    t.backend.read_with(&t.cx, |b, _| {
                        let trade = &b.config.group_ref(GROUP).unwrap().trade;
                        assert_eq!(trade.order_size_sel, i);
                        assert_eq!(trade.exit.fixed_sell_slot, Some(i + 1));
                    });
                }
                let next = t.backend.read_with(&t.cx, |b, _| b.next_fig_tool());
                press(t, K::SellsToRect, key);
                let zone = face(t, &button(K::SellsToRect));
                assert!(zone.pressed);
                assert_eq!(zone.reach, "on");
                press(t, K::SwitchFigure, key);
                t.backend.read_with(&t.cx, |b, _| {
                    assert!(b.fig_draw_mode);
                    assert_eq!(b.fig_tool, next);
                    assert!(!b.sells_zone_armed());
                });
            }
            t.backend.update(&mut t.cx, |b, _| {
                b.bar_cache.invalidate(GROUP);
                b.layout.lite_by_group.insert(
                    GROUP.into(),
                    LiteCfg {
                        on: true,
                        size_buttons: 1,
                        sell_buttons: 1,
                        ..Default::default()
                    },
                );
                b.layout.lite_silence_by_group.insert(GROUP.into(), true);
                b.set_own_button_slots(GROUP, [K::OrderSize(4), K::SellPreset(4)].into_iter());
                b.bound_lite_selection();
            });
            for (slot, hidden) in [
                (K::OrderSize(4), K::OrderSize(3)),
                (K::SellPreset(4), K::SellPreset(3)),
            ] {
                press(t, hidden, true);
                assert!(!face(t, &button(hidden)).pressed);
                press(t, slot, true);
                assert!(face(t, &button(slot)).pressed, "key {slot:?}");
                press(t, hidden, true);
                assert!(
                    face(t, &button(slot)).pressed,
                    "hidden neighbour {hidden:?}"
                );
                press(t, K::OrderSize(0), true);
                press(t, K::SellPreset(0), true);
                assert!(!face(t, &button(slot)).pressed);
                press(t, slot, false);
                t.backend.update(&mut t.cx, |b, _| {
                    b.bound_lite_selection();
                });
                assert!(face(t, &button(slot)).pressed);
            }
            assert!(take_sent_core_commands().is_empty());
        },
    );
}
