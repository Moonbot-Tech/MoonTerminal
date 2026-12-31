//! Real recipients for the row and overflow lock matrix, using synthetic sessions only.

use super::*;
use crate::panels::shot::CAPTURES;
use gpui::{Modifiers, Pixels, Point, VisualTestContext};
use moon_core::config::{
    KeySlot as K,
    presets::{
        library::{LibraryId, OwnBlock},
        sections::bars::PlaceId,
    },
};

/// Give every market action a valid order and both order directions a supported venue.
pub(in crate::shell) fn seed(t: &mut Terminal) {
    t.backend.update(&mut t.cx, |b, _| {
        b.session.seed_venue(
            1,
            moon_core::venue::CoreVenue::from_id(moon_core::feed::ExchangeId::new(4)),
            "USDT",
        );
        b.config.hotkeys.split_parts = 7;
        orders(b, 1, A_MARKET, false);
        orders(b, 2, "XBETAUSDT", false);
    });
}

/// Each first size, exit and drawing press needs a distinct starting value.
pub(in crate::shell) fn reset(t: &mut Terminal) {
    t.backend.update(&mut t.cx, |b, _| {
        b.set_active_trade_core(GROUP, 1);
        b.set_order_size_sel(GROUP, 1);
        assert!(b.edit_group_exit(
            GROUP,
            moon_core::feed::ClientSettingsEdit::EngageMainTakeProfit
        ));
        b.disarm_sells_zone();
        b.fig_draw_mode = false;
    });
}

/// The lock oracle includes command and config writes. Also watch the chart events,
/// capture sink and active window, which need not write either of those.
pub(in crate::shell) fn exercise(
    t: &mut Terminal,
    v: &mut VisualTestContext,
    link: LibraryId,
    place: &PlaceId,
    action: ButtonAction,
    guarded: impl FnOnce(&mut Terminal, &mut VisualTestContext) -> Point<Pixels>,
) {
    let ready = |t: &Terminal| {
        t.backend.read_with(&t.cx, |b, _| {
            let Some(OwnBlock::Button(button)) = b.presets.library.get(link) else {
                panic!("missing {link:?}")
            };
            assert_eq!(button.action, Some(action));
            let state = ButtonState::at(button, GROUP, place.as_str(), b);
            assert!(state.enabled(), "{action:?}: {:?}", state.reason);
            state
        })
    };
    let before = ready(t);
    let events = destinations::Events::default();
    let _watch = destinations::watch_navigation(t, &events);
    CAPTURES.set(Some(Vec::new()));
    let at = guarded(t, v);
    assert!(events.borrow().is_empty(), "{action:?}");
    assert!(
        CAPTURES.replace(Some(Vec::new())).unwrap().is_empty(),
        "{action:?}"
    );
    assert_eq!(
        t.cx.update(|app| app.active_window()),
        Some(t.window.into())
    );
    let now = ready(t);
    assert_eq!(before.pressed, now.pressed);
    let (rev, next, pane) = t.backend.read_with(&t.cx, |b, _| {
        let chart = b.preset_charts[GROUP]
            .visible_panes()
            .find(|p| p.market.1 == A_MARKET)
            .unwrap();
        (
            b.switch_charts_rev,
            b.next_fig_tool(),
            chart.pane.entity_id(),
        )
    });
    take_sent_core_commands();
    v.simulate_mouse_move(at, None, Modifiers::none());
    v.simulate_click(at, Modifiers::none());
    t.settle();
    let captures = CAPTURES.take().unwrap();
    if action == ButtonAction::Key(K::ChartShot) {
        assert_eq!(captures, [pane]);
    } else {
        assert!(captures.is_empty(), "{action:?}");
    }
    let expected = match action {
        ButtonAction::Key(key @ (K::ScalePlus | K::ScaleMinus)) => {
            Some(("scale", key == K::ScalePlus))
        }
        ButtonAction::Key(key @ (K::PreviousChartTab | K::NextChartTab)) => {
            Some(("tab", key == K::NextChartTab))
        }
        _ => None,
    };
    if let Some((kind, forward)) = expected {
        assert_eq!(
            events.take(),
            [(t.window.into(), "ChartTabs".into(), kind, forward)],
            "{action:?}"
        );
    } else {
        assert!(events.borrow().is_empty(), "{action:?}");
    }
    match action {
        ButtonAction::Window(window) => {
            let expected = destinations::opened(t, window).unwrap();
            assert_eq!(
                t.cx.update(|app| app.active_window()),
                Some(expected.into()),
                "{window:?}"
            );
            v.update(|w, _| w.activate_window());
            t.settle();
        }
        ButtonAction::Key(slot) => match slot {
            K::SwitchCharts => t.backend.read_with(&t.cx, |b, _| {
                assert_eq!(b.switch_charts_rev, rev.wrapping_add(1));
                assert_eq!(b.switch_charts_group.as_deref(), Some(GROUP));
                assert_eq!(b.switch_charts_host, "ChartTabs");
            }),
            K::OrderSize(i) => {
                assert!(!before.pressed);
                assert_eq!(
                    t.backend
                        .read_with(&t.cx, |b, _| b.write_aligned_order_sizes(GROUP).1),
                    i
                );
            }
            K::SellPreset(i) => {
                assert!(!before.pressed);
                assert_eq!(
                    t.backend.read_with(&t.cx, |b, _| b
                        .write_aligned_group_exit(GROUP)
                        .fixed_sell_slot),
                    Some(i + 1)
                );
            }
            K::SellsToRect => t.backend.update(&mut t.cx, |b, _| {
                assert!(b.sells_zone_armed());
                b.disarm_sells_zone();
            }),
            K::SwitchFigure => t.backend.read_with(&t.cx, |b, _| {
                assert!(b.fig_draw_mode);
                assert_eq!(b.fig_tool, next);
            }),
            K::ChartShot | K::ScalePlus | K::ScaleMinus | K::PreviousChartTab | K::NextChartTab => {
            }
            _ => check_wire(slot, before.pressed),
        },
    }
    assert!(
        take_sent_core_commands().is_empty(),
        "unexpected extra send for {action:?}"
    );
}

/// Distinguish coin, core and fleet, and check direction and split count on the actual payload.
fn check_wire(slot: K, pressed: bool) {
    match slot {
        K::CancelAllBuys => {
            accepted(1, A_MARKET, "CancelMarketBuys");
        }
        K::CancelAllBuysAllCores => {
            let sent = take_sent_core_commands();
            assert_eq!(sent.len(), 2, "{sent:?}");
            for (core, market) in [(1, A_MARKET), (2, "XBETAUSDT")] {
                assert!(
                    sent.iter().any(|c| c.core == core
                        && c.command.starts_with("CancelMarketBuys")
                        && c.command.contains(market)),
                    "{sent:?}"
                );
            }
        }
        K::PanicSell => {
            assert!(
                accepted(1, A_MARKET, "PanicSellMarket").contains(if pressed {
                    "on: false"
                } else {
                    "on: true"
                })
            );
        }
        _ => {
            let &(_, kind, fragment) = commands::MARKET_COMMANDS
                .iter()
                .find(|(k, _, _)| *k == slot)
                .unwrap_or_else(|| panic!("missing effect for {slot:?}"));
            let wire = accepted(1, A_MARKET, kind);
            assert!(wire.contains(fragment), "{slot:?}: {wire}");
        }
    }
}
