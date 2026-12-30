//! A fixed ladder and its neighbouring chart deliberately show different markets and cores.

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
    blocks.entries.insert(
        BOOK.into(),
        BlockEntry {
            settings: Some(BlockSettings::Books(BooksBlock {
                style: Some(BookKind::Ladder),
                coin,
                venues: None,
            })),
            ..Default::default()
        },
    );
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
