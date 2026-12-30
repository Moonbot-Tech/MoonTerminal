//! A stale click must never be treated as a fresh key press.

use super::*;
use moon_core::config::KeySlot as K;
use moon_core::feed::{ClientSettingsEdit, ConnStatus};

/// A price alone cannot establish the venue's crossing margin. Keep the key's refusal.
#[test]
fn an_unresolved_venue_refuses_both_entry_paths() {
    terminal(
        concat!(
            module_path!(),
            "::an_unresolved_venue_refuses_both_entry_paths"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, _| {
                b.session.seed_venue(
                    1,
                    moon_core::venue::CoreVenue::from_id(moon_core::feed::ExchangeId::new(1)),
                    "USDT",
                );
            });
            for slot in [K::NewLong, K::NewShort] {
                for key in [true, false] {
                    hotkeys::WARNED.take();
                    press(t, slot, key);
                    assert!(take_sent_core_commands().is_empty());
                    assert_eq!(
                        hotkeys::WARNED.take(),
                        [
                            "Market entry XALPHAUSDT not sent: the core has not reported its market type (spot or futures) yet."
                        ]
                    );
                }
            }
        },
    );
}

/// A manual strategy can take over the sell while the chosen slot stays persisted.
#[test]
fn sell_slots_cannot_claim_a_strategy_owned_exit() {
    terminal(
        concat!(
            module_path!(),
            "::sell_slots_cannot_claim_a_strategy_owned_exit"
        ),
        |t| {
            t.backend
                .update(&mut t.cx, |b, _| b.set_active_trade_core(GROUP, 1));
            press(t, K::SellPreset(2), false);
            let sell = button(K::SellPreset(2));
            assert!(face(t, &sell).pressed);
            let buy = button(K::NewLong);
            let old = paint(t, &buy);
            t.backend.update(&mut t.cx, |b, _| {
                let mut row = fixtures::strategy_row(0);
                row.kind_ordinal = moon_app::manual_trading::MANUAL_STRATEGY_KIND;
                b.session.store_mut().core_mut(1).unwrap().strategies = vec![row];
                b.set_manual_strat(1, true, 1);
                assert!(b.manual().strategy_owns_sell(1));
            });
            take_sent_core_commands();
            let locked = face(t, &sell);
            assert!(!locked.pressed);
            disabled(locked, "The manual strategy sets the sell price");
            click(t, &buy, old);
            assert!(take_sent_core_commands().is_empty());
            assert!(face(t, &button(K::OrderSize(2))).enabled());
        },
    );
}

/// No order of the requested phase exists. A different side arriving before a join
/// cannot authorize the callback that was prepared for the previous side.
#[test]
fn order_dependent_actions_require_the_same_eligible_side() {
    terminal(
        concat!(
            module_path!(),
            "::order_dependent_actions_require_the_same_eligible_side"
        ),
        |t| {
            let join = button(K::JoinSells);
            disabled(
                face(t, &join),
                "XALPHAUSDT: Join needs two eligible sells on exactly one side.",
            );
            for slot in [
                K::ShiftBuyUp,
                K::ShiftBuyDown,
                K::ShiftSellUp,
                K::ShiftSellDown,
            ] {
                disabled(face(t, &button(slot)), "No matching orders");
            }
            for slot in [K::CancelAllBuys, K::CancelAllBuysAllCores] {
                hotkeys::WARNED.take();
                press(t, slot, true);
                assert!(hotkeys::WARNED.take().is_empty());
                press(t, slot, false);
                assert_eq!(hotkeys::WARNED.take(), ["No matching orders"]);
            }
            assert!(take_sent_core_commands().is_empty());
            t.backend
                .update(&mut t.cx, |b, _| orders(b, 1, A_MARKET, false));
            let old = paint(t, &join);
            let shift = button(K::ShiftBuyUp);
            let buy = paint(t, &shift);
            t.backend.update(&mut t.cx, |b, _| {
                let rows = (1..=2)
                    .map(|i| {
                        let mut row = fixtures::order_row(i, &[]);
                        row.market = A_MARKET.into();
                        row.status = "SellSet".into();
                        row.emulator = false;
                        row.is_short = true;
                        row
                    })
                    .collect::<Vec<_>>();
                b.session
                    .store_mut()
                    .core_mut(1)
                    .unwrap()
                    .apply(moon_core::feed::FeedMsg::Orders(rows.into()));
            });
            click(t, &join, old);
            click(t, &shift, buy);
            assert!(take_sent_core_commands().is_empty());
            disabled(face(t, &shift), "No matching orders");
            press(t, K::JoinSells, false);
            assert!(accepted(1, A_MARKET, "JoinSells").contains("short: true"));
        },
    );
}

/// Prove that the request was possible before and after the change, then pin the refusal
/// and its visible feedback in the gap between the two frames.
fn stale(t: &mut Terminal, slot: KeySlot, change: impl FnOnce(&mut crate::Backend)) {
    let entry = button(slot);
    let old = paint(t, &entry);
    t.backend.update(&mut t.cx, |b, _| change(b));
    let now = paint(t, &entry);
    assert_ne!(now, old, "{slot:?}");
    take_sent_core_commands();
    hotkeys::WARNED.take();
    click(t, &entry, old);
    assert!(take_sent_core_commands().is_empty(), "{slot:?}");
    assert_eq!(hotkeys::WARNED.take().len(), 1, "{slot:?}");
}

/// A new size can keep the same slot. A sell edit can keep the same percentage.
#[test]
fn size_exit_core_and_split_changes_refuse_the_previous_face() {
    terminal(
        concat!(
            module_path!(),
            "::size_exit_core_and_split_changes_refuse_the_previous_face"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, _| {
                b.set_order_size_sel(GROUP, 1);
                b.set_active_trade_core(GROUP, 1);
                orders(b, 1, A_MARKET, false);
                orders(b, 2, A_MARKET, false);
                b.config.hotkeys.split_parts = 2;
            });
            stale(t, K::NewLong, |b| b.set_order_size_sel(GROUP, 4));
            stale(t, K::NewShort, |b| b.set_order_size_value(GROUP, 4, 321.));
            stale(t, K::NewLong, |b| {
                assert!(b.edit_group_exit(GROUP, ClientSettingsEdit::SelectFixedSellSlot(3)));
            });
            stale(t, K::NewLong, |b| b.set_core_own_trade(1, true));
            stale(t, K::CancelAllBuys, |b| b.set_active_trade_core(GROUP, 2));
            stale(t, K::SplitOrderX, |b| b.config.hotkeys.split_parts = 6);
            stale(t, K::OrderSize(2), |b| b.set_order_size_sel(GROUP, 1));
            stale(t, K::SellPreset(4), |b| {
                assert!(b.edit_group_exit(GROUP, ClientSettingsEdit::SelectFixedSellSlot(4)));
            });
            press(t, K::CancelAllBuys, false);
            accepted(2, A_MARKET, "CancelMarketBuys");
            press(t, K::NewShort, false);
            assert!(accepted(1, A_MARKET, "PlaceOrder").contains("short: true"));
        },
    );
}

/// A settings preview controls the key's X count. It must not split an old painted count.
#[test]
fn key_preview_replaces_the_split_count_and_invalidates_the_old_action() {
    terminal(
        concat!(
            module_path!(),
            "::key_preview_replaces_the_split_count_and_invalidates_the_old_action"
        ),
        |t| {
            let entry = button(K::SplitOrderX);
            let old = paint(t, &entry);
            t.backend.update(&mut t.cx, |b, _| {
                let mut preview = b.config.clone();
                preview.hotkeys.split_parts = 8;
                b.preview = Some(preview);
            });
            assert_eq!(face(t, &entry).caption, "Split Order X (8)");
            click(t, &entry, old);
            assert!(take_sent_core_commands().is_empty());
            press(t, K::SplitOrderX, false);
            assert!(accepted(1, A_MARKET, "SplitOrderForMarket").contains("parts: 8"));
        },
    );
}

/// The editor must suppress a captured callback even if its own entry still matches.
#[test]
fn changed_library_action_and_edited_owner_send_nothing() {
    terminal(
        concat!(
            module_path!(),
            "::changed_library_action_and_edited_owner_send_nothing"
        ),
        |t| {
            let original = button(K::CancelBuy);
            let old = paint(t, &original);
            click(t, &button(K::PanicSellOne), old);
            assert!(take_sent_core_commands().is_empty());
            t.backend
                .update(&mut t.cx, |b, _| orders(b, 1, A_MARKET, false));
            let captured = ButtonAction::all()
                .map(|action| {
                    let entry = Button {
                        action: Some(action),
                        ..Default::default()
                    };
                    let activation = paint(t, &entry);
                    (entry, activation)
                })
                .collect::<Vec<_>>();
            let backend = t.backend.clone();
            let size_rev = backend.read_with(&t.cx, |b, _| b.order_size_rev);
            event(t, |w, c| gate::begin(&backend, w, c, None));
            for (entry, old) in captured {
                disabled(face(t, &entry), "Finish editing the preset first");
                click(t, &entry, old);
            }
            assert!(take_sent_core_commands().is_empty());
            backend.read_with(&t.cx, |b, _| {
                assert_eq!(b.order_size_rev, size_rev);
                assert!(!b.sells_zone_armed());
                assert!(!b.is_panic_armed(1, A_MARKET));
            });
            event(t, |w, c| gate::end(&backend, w, c));
        },
    );
}

/// An offline channel can still accept a command locally. Do not send one or arm Panic.
#[test]
fn offline_and_missing_cores_never_reach_the_queue() {
    terminal(
        concat!(
            module_path!(),
            "::offline_and_missing_cores_never_reach_the_queue"
        ),
        |t| {
            let panic = button(K::PanicSell);
            let old = paint(t, &panic);
            t.backend.update(&mut t.cx, |b, _| {
                for id in 1..=3 {
                    b.session.store_mut().core_mut(id).unwrap().status = ConnStatus::Disconnected;
                }
            });
            for slot in [
                K::NewLong,
                K::NewShort,
                K::PanicSell,
                K::PanicSellOne,
                K::CancelAllBuys,
                K::OrderSize(2),
                K::SellPreset(1),
                K::CancelAllBuysAllCores,
            ] {
                disabled(face(t, &button(slot)), "No connection");
            }
            assert_eq!(
                face(t, &button(K::CancelAllBuysAllCores)).reach,
                "All cores"
            );
            click(t, &panic, old);
            assert!(take_sent_core_commands().is_empty());
            t.backend.update(&mut t.cx, |b, _| {
                assert!(!b.is_panic_armed(1, A_MARKET));
                b.config.servers.clear();
            });
            disabled(face(t, &button(K::CancelAllBuys)), "No core");
            disabled(face(t, &panic), "No core");
        },
    );
}

/// Overview has no trading core, though the saved Classic selection is still present.
#[test]
fn auto_overview_never_borrows_a_core_for_slots_or_bulk_cancel() {
    terminal(
        concat!(
            module_path!(),
            "::auto_overview_never_borrows_a_core_for_slots_or_bulk_cancel"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, _| {
                b.set_active_trade_core(GROUP, 1);
                b.layout
                    .workspace_mode_by_group
                    .insert(GROUP.into(), WorkspaceMode::AutoTrading);
                b.layout.auto_workspace_core_by_group.remove(GROUP);
                assert_eq!(b.active_trade_core(GROUP), Some(1));
            });
            for slot in [K::OrderSize(1), K::SellPreset(2), K::CancelAllBuys] {
                disabled(face(t, &button(slot)), "No core");
            }
            for slot in [K::ChartShot, K::SellsToRect, K::CancelAllBuysAllCores] {
                assert!(face(t, &button(slot)).enabled(), "{slot:?}");
            }
            let cancel = button(K::CancelBuy);
            let old = paint(t, &cancel);
            press(t, K::CancelBuy, false);
            accepted(1, A_MARKET, "CancelMarketBuys");
            press(t, K::NewLong, false);
            assert!(accepted(1, A_MARKET, "PlaceOrder").contains("short: false"));
            let addressed = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let recorded = addressed.clone();
            let _scale = t.cx.update(|app| {
                app.subscribe(
                    &t.backend,
                    move |_, step: &crate::chart_tabs::ScaleStep, _| {
                        recorded
                            .borrow_mut()
                            .push((step.window, step.host.clone(), step.up));
                    },
                )
            });
            press(t, K::ScalePlus, false);
            assert_eq!(
                addressed.take(),
                [(t.window.into(), "ChartTabs".into(), true)]
            );
            t.backend.update(&mut t.cx, |b, _| {
                b.layout
                    .auto_workspace_core_by_group
                    .insert(GROUP.into(), 2);
            });
            for slot in [K::CancelBuy, K::NewLong, K::SplitOrder, K::ChartShot] {
                disabled(face(t, &button(slot)), "The chart belongs to another core");
            }
            click(t, &cancel, old);
            assert!(take_sent_core_commands().is_empty());
            assert_eq!(face(t, &button(K::CancelAllBuys)).reach, "CORE_B");
        },
    );
}
