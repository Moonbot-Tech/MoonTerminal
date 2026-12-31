//! Book keys in isolated windows and beside a chart showing a different market and core.

use gpui::{Modifiers, Pixels, Point};
use moon_core::config::{
    BookKind,
    presets::{
        PresetMode,
        sections::blocks::{BlockEntry, BlockSettings, BooksBlock, CoinRef},
    },
};
use moon_core::feed::FeedMsg;

use super::*;

const BOOK: &str = "ExchangeBooks";

/// Display a real ladder with the chosen coin policy and the group's venue list.
fn ladder_entry(coin: CoinRef) -> BlockEntry {
    BlockEntry {
        settings: Some(BlockSettings::Books(BooksBlock {
            style: Some(BookKind::Ladder),
            coin,
            venues: None,
        })),
        ..Default::default()
    }
}

/// Keep the fallback free of charts so any order must have come from the painted ladder.
fn fixed_window(t: &mut Terminal, detached: bool) -> VisualTestContext {
    use moon_core::config::presets::sections::blocks::BlocksSection;
    use moon_core::feed::{Level, OrderBook};
    use moon_core::market::{MarketQuantityUnit, OrderSizeRules};

    let mut blocks = BlocksSection::default();
    blocks
        .entries
        .insert(BOOK.into(), ladder_entry(CoinRef::Fixed(FIXED.into())));
    let mut tree = copies::row(&["Orders", BOOK]);
    tree.engine = None;
    copies::choose(t, PresetMode::Manual, &tree, blocks);
    t.backend.update(&mut t.cx, |b, _| {
        b.set_active_trade_core(GROUP, 1);
        for core in 1..=3 {
            b.session.market_source().seed_market(
                core,
                FIXED,
                1.,
                OrderSizeRules {
                    unit: MarketQuantityUnit::Coins,
                    min_order_usd: Some(1.),
                },
                &OrderBook {
                    bids: vec![Level {
                        price: 629.,
                        qty: 5.,
                    }],
                    asks: vec![Level {
                        price: 631.,
                        qty: 6.,
                    }],
                },
            );
        }
    });
    let docked = copies::books(t).remove(0);
    let (handle, book) = if detached {
        t.act(|s, _, cx| s.defer_detach_panel(BOOK.into(), false, cx));
        t.backend.read_with(&t.cx, |b, _| {
            let handle = b.detached_panel_windows[&(GROUP.into(), BOOK.into())];
            let book = b
                .book_panels
                .iter()
                .filter_map(|p| p.upgrade())
                .find(|p| p != &docked)
                .expect("detached ladder");
            (handle, book)
        })
    } else {
        (t.window, docked)
    };
    let mut view = visual(t, handle);
    view.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(750.)));
    view.update(|w, _| w.activate_window());
    for _ in 0..3 {
        book.update(&mut t.cx, |p, cx| {
            p.probe_book(cx);
            cx.notify();
        });
        view.simulate_frame();
    }
    bind(t, KeySlot::NewLong, "f9");
    HOVERED.set(Some(handle.window_id()));
    view
}

/// Mac hover follows activation. Leave the fixture's hover answer on this host
/// so only the real blur observer can retire its last price before F9.
fn check_reactivation(view: &mut VisualTestContext) {
    use gpui::{MouseButton, ScrollDelta, ScrollWheelEvent, point};

    let at = view.debug_bounds("books-row-3-629").expect("bid").center();
    for input in ["move", "press", "wheel"] {
        view.simulate_mouse_move(at, None, Modifiers::none());
        view.update(|w, _| assert!(w.is_window_active()));
        view.deactivate_window();
        view.update(|w, _| assert!(!w.is_window_active()));
        view.update(|w, _| w.activate_window());
        view.run_until_parked();
        view.update(|w, _| assert!(w.is_window_active()));
        take_sent_core_commands();
        view.simulate_keystrokes("f9");
        let sent = take_sent_core_commands();
        assert!(sent.is_empty(), "old price before {input}: {sent:?}");
        match input {
            "move" => view.simulate_mouse_move(at, None, Modifiers::none()),
            "press" => view.simulate_event(gpui::MouseDownEvent {
                position: at,
                button: MouseButton::Left,
                first_mouse: true,
                click_count: 1,
                ..Default::default()
            }),
            _ => view.simulate_event(ScrollWheelEvent {
                position: at,
                delta: ScrollDelta::Lines(point(0., 1.)),
                ..Default::default()
            }),
        }
        assert!(
            take_sent_core_commands().is_empty(),
            "{input} sent an order"
        );
        view.simulate_keystrokes("f9");
        let sent = take_sent_core_commands();
        assert_eq!(sent.len(), 1, "{input}: {sent:?}");
        assert_eq!(sent[0].core, 3);
        assert_eq!(sent[0].action, "place order");
        assert!(sent[0].command.contains(FIXED), "{sent:?}");
        assert!(sent[0].command.contains("price: 629.0,"), "{sent:?}");
        if input == "press" {
            view.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        }
    }
}

/// A keyboard return to the shell must not restore a pre-blur book price.
#[test]
fn docked_book_requires_fresh_input_after_reactivation() {
    run(
        concat!(
            module_path!(),
            "::docked_book_requires_fresh_input_after_reactivation"
        ),
        false,
        |t| check_reactivation(&mut fixed_window(t, false)),
    );
}

/// The detached root has its own activation observer and key listener.
#[test]
fn detached_book_requires_fresh_input_after_reactivation() {
    run(
        concat!(
            module_path!(),
            "::detached_book_requires_fresh_input_after_reactivation"
        ),
        false,
        |t| check_reactivation(&mut fixed_window(t, true)),
    );
}

/// Give both sides candidates for Shift and give Join exactly one eligible side.
fn orders(b: &mut Backend, core: u64, market: &str) {
    let orders: Vec<_> = ["BuySet", "SellSet", "SellSet"]
        .into_iter()
        .enumerate()
        .map(|(i, status)| {
            let mut row = fixtures::order_row(i, &[]);
            row.market = market.into();
            row.status = status.into();
            row.emulator = false;
            row
        })
        .collect();
    b.session
        .store_mut()
        .core_mut(core)
        .unwrap()
        .apply(FeedMsg::Orders(orders.into()));
}

/// Return actual screen coordinates sampled from the installed panel's paint.
fn ladder(t: &mut Terminal, coin: CoinRef) -> [Point<Pixels>; 2] {
    let mode = PresetMode::Manual;
    let mut blocks = copies::charts(mode);
    blocks.entries.insert(BOOK.into(), ladder_entry(coin));
    copies::choose(t, mode, &copies::row(&["ChartTabs", BOOK]), blocks);
    t.backend.update(&mut t.cx, |b, _| {
        orders(b, 1, CHART);
        orders(b, 3, FIXED);
    });
    let p = copies::books(t).remove(0);
    p.update(&mut t.cx, |p, c| {
        p.probe_book(c);
        c.notify();
    });
    t.settle();
    let mut view = visual(t, t.window);
    let at = view.update(|w, c| {
        w.refresh();
        let _ = w.draw(c);
        p.read(c).bid_and_header(3, w.scale_factor())
    });
    hover(t, t.window);
    view.simulate_mouse_move(at[0], None, Modifiers::none());
    take_sent_core_commands();
    at
}

/// Commands must use the painted venue as well as the coin. Repeats and row clicks
/// have separate guards, so dispatch actual key-down events here.
#[test]
fn fixed_row_owns_all_market_bindings() {
    run(
        concat!(module_path!(), "::fixed_row_owns_all_market_bindings"),
        false,
        |t| {
            let own = t.window;
            ladder(t, CoinRef::Fixed(FIXED.into()));
            for (slot, command) in [
                (KeySlot::CancelBuy, "CancelMarketBuys"),
                (KeySlot::PanicSell, "PanicSellMarket"),
                (KeySlot::PanicSellOne, "MarketSellPosition"),
                (KeySlot::JoinSells, "JoinSells"),
                (KeySlot::SplitOrder, "SplitOrderForMarket"),
                (KeySlot::SplitOrderX, "SplitOrderForMarket"),
                (KeySlot::ImmuneAll, "SetClickImmunity"),
                (KeySlot::ImmuneClear, "SetClickImmunity"),
                (KeySlot::ShiftBuyUp, "ShiftOrdersPercent"),
                (KeySlot::ShiftBuyDown, "ShiftOrdersPercent"),
                (KeySlot::ShiftSellUp, "ShiftOrdersPercent"),
                (KeySlot::ShiftSellDown, "ShiftOrdersPercent"),
                (KeySlot::NewLong, "PlaceOrder"),
                (KeySlot::NewShort, "PlaceOrder"),
            ] {
                bind(t, slot, BINDING);
                assert!(key(t, own, BINDING, false), "{slot:?}");
                accepted(3, FIXED, command);
            }
        },
    );
}

/// Non-price areas and a stale row spend the key. A following book still uses the chart.
#[test]
fn fixed_header_and_stale_price_refuse_without_falling_back() {
    run(
        concat!(
            module_path!(),
            "::fixed_header_and_stale_price_refuse_without_falling_back"
        ),
        false,
        |t| {
            let own = t.window;
            let [bid, head] = ladder(t, CoinRef::Fixed(FIXED.into()));
            let mut view = visual(t, own);
            view.simulate_mouse_move(head, None, Modifiers::none());
            bind(t, KeySlot::CancelBuy, BINDING);
            inert(t, |t| {
                assert!(key(t, own, BINDING, false));
                assert!(route(t, HotkeyAction::NewLong));
            });
            view.simulate_mouse_move(bid, None, Modifiers::none());
            t.backend.update(&mut t.cx, |b, cx| {
                b.edit_block(
                    GROUP,
                    BOOK,
                    |entry| {
                        let Some(BlockSettings::Books(settings)) = &mut entry.settings else {
                            panic!("missing ladder")
                        };
                        settings.coin = CoinRef::Shared;
                    },
                    cx,
                );
            });
            assert!(route(t, HotkeyAction::CancelBuy));
            assert!(take_sent_core_commands().is_empty());
            t.settle();
            ladder(t, CoinRef::Shared);
            assert!(key(t, own, BINDING, false));
            accepted(1, CHART, "CancelMarketBuys");
        },
    );
}

/// While the keyboard is elsewhere, a covered row still owns New Long's refusal.
/// The direct helper is a second entry independent of the global key interceptor.
#[test]
fn covered_ladder_spends_keys_from_another_window() {
    run(
        concat!(
            module_path!(),
            "::covered_ladder_spends_keys_from_another_window"
        ),
        true,
        |t| {
            let own = t.window;
            let peer = t.peer.as_ref().unwrap().1;
            let [bid, head] = ladder(t, CoinRef::Fixed(FIXED.into()));
            bind(t, KeySlot::NewLong, BINDING);
            edit(t, own, true);
            inert(t, |t| {
                let mut view = visual(t, own);
                for position in [bid, head] {
                    view.simulate_mouse_move(position, None, Modifiers::none());
                    assert!(key(t, peer, BINDING, false));
                    visual(t, peer).update(|w, c| {
                        let target = t.backend.read(c).window_target(PEER);
                        assert!(crate::hotkeys::new_long(
                            &t.backend, false, target, PEER, w, c
                        ));
                    });
                    pointer::gestures(&mut view, position, "ladder");
                }
            });
            edit(t, own, false);
            visual(t, own).simulate_mouse_move(bid, None, Modifiers::none());
            assert!(key(t, own, BINDING, false));
            accepted(3, FIXED, "PlaceOrder");
        },
    );
}
