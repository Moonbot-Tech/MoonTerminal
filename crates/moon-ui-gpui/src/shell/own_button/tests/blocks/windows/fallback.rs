//! Changing a chart cannot transfer an already painted command to an older native window.

use super::*;
use moon_core::config::presets::sections::{
    blocks::{ChartTab, CoinRef, CoreRef},
    chart_tabs::TabKind,
};

/// Check both real faces, the old cross-window mark and the command channel.
fn cannot_send(t: &Terminal, child: AnyWindowHandle, older: (AnyWindowHandle, EntityId)) {
    t.cx.run_until_parked();
    for handle in [t.window.into(), child] {
        VisualTestContext::from_window(handle, &t.cx).simulate_frame();
    }
    rows::same_aim(t);
    for state in [shown(t, "Button"), child_face(t, child)] {
        assert!(state.reach.is_empty(), "{state:?}");
        disabled(state, "No chart");
    }
    t.backend.read_with(&t.cx, |b, _| {
        assert!(!marked(b, older.0.window_id(), older.1));
    });
    HOVERED.set(Some(t.window.window_id()));
    tap(t, "own-row-own.button");
    tap(t, BUTTON);
    let main_commands = take_sent_core_commands();
    assert!(main_commands.is_empty(), "{main_commands:?}");
    tap_child(t, child);
    let other_commands = take_sent_core_commands();
    assert!(other_commands.is_empty(), "{other_commands:?}");
}

/// An external coin selection on Main must invalidate A without authorizing the other display.
#[test]
fn replacing_the_rested_market_blocks_an_older_window_until_another_rest() {
    terminal(
        concat!(
            module_path!(),
            "::replacing_the_rested_market_blocks_an_older_window_until_another_rest"
        ),
        |t| {
            let (child, link) = pair(t);
            rows::twins(t, link);
            let main = t.window.into();
            // An ordinary Main accepts table opens. The fixture starts with a fixed binding.
            t.backend.update(&mut t.cx, |b, c| {
                b.edit_block(GROUP, "ChartTabs", |entry| entry.settings = None, c);
            });
            t.settle();
            let other = rest(t, child);
            rest(t, main);
            let a = shown(t, "Button");
            assert_eq!(a.reach, "XALPHA");
            let before = a.activation.unwrap();
            let market = "XGAMMAUSDT";
            t.window
                .update(&mut t.cx, |_, w, _| w.activate_window())
                .unwrap();
            t.backend.update(&mut t.cx, |b, c| {
                orders(b, 1, market, false);
                assert!(b.open_on_main_if_authorized(Some(GROUP), (1, market.into()), false));
                assert_eq!(b.requested_host(GROUP, false), Some("ChartTabs"));
                c.notify();
            });
            t.settle();
            t.backend.read_with(&t.cx, |b, c| {
                let current = &b.preset_charts[GROUP].by_name["ChartTabs"];
                assert_eq!(current.panes[0].market, (1, market.into()));
                assert!(!before.current(b, c));
            });
            cannot_send(t, child, (child, other));
            let next = rest(t, main);
            let face = shown(t, "Button");
            let target = face.activation.unwrap();
            assert_eq!(target.mark().unwrap().pane, next);
            assert_eq!(target.mark().unwrap().market, (1, market.into()));
            tap(t, BUTTON);
            accepted(1, market, "CancelMarketBuys");
        },
    );
}

/// Deliver the same visibility transition as a dock tab covering the strip.
fn show(t: &mut Terminal, handle: AnyWindowHandle, name: &str, visible: bool) {
    handle
        .update(&mut t.cx, |_, w, c| {
            let tabs = t.backend.read(c).preset_charts[GROUP].named(name).unwrap();
            tabs.update(c, |tabs, cx| {
                moon_ui::Panel::set_active(tabs, visible, w, cx)
            });
        })
        .unwrap();
    t.cx.run_until_parked();
    t.backend.read_with(&t.cx, |b, _| {
        assert_eq!(b.preset_charts[GROUP].by_name[name].visible, visible);
    });
}

/// Covering a resident strip blocks the older rest. Closing that host releases it.
#[test]
fn coverage_holds_the_choice_until_the_same_pane_returns_or_its_host_closes() {
    terminal(
        concat!(
            module_path!(),
            "::coverage_holds_the_choice_until_the_same_pane_returns_or_its_host_closes"
        ),
        |t| {
            let (child, link) = pair(t);
            rows::twins(t, link);
            let main = t.window.into();
            let b = rest(t, child);
            let a = rest(t, main);
            let original = shown(t, "Button");
            assert_eq!(
                original.activation.as_ref().unwrap().mark().unwrap().pane,
                a
            );
            show(t, main, "ChartTabs", false);
            cannot_send(t, child, (child, b));
            show(t, main, "ChartTabs", true);
            VisualTestContext::from_window(main, &t.cx).simulate_frame();
            assert_eq!(shown(t, "Button"), original);
            // Keep the main window alive so its surviving button can receive the fallback.
            rest(t, child);
            show(t, child, OTHER, false);
            cannot_send(t, child, (main, a));
            child
                .update(&mut t.cx, |_, w, _| w.remove_window())
                .unwrap();
            t.settle();
            assert_eq!(shown(t, "Button"), original);
            HOVERED.set(Some(main.window_id()));
            tap(t, BUTTON);
            accepted(1, A_MARKET, "CancelMarketBuys");
        },
    );
}

/// A live strip with its empty Add selected still owns the newest pointer choice.
#[test]
fn changing_the_open_strip_tab_blocks_the_other_windows_rest() {
    terminal(
        concat!(
            module_path!(),
            "::changing_the_open_strip_tab_blocks_the_other_windows_rest"
        ),
        |t| {
            let (child, link) = pair(t);
            rows::twins(t, link);
            let main = t.window.into();
            let older = rest(t, child);
            rest(t, main);
            assert_eq!(shown(t, "Button").reach, "XALPHA");
            t.backend.update(&mut t.cx, |b, c| {
                b.edit_block(
                    GROUP,
                    "ChartTabs",
                    |entry| {
                        let Some(BlockSettings::Chart(block)) = entry.settings.as_mut() else {
                            panic!("chart block")
                        };
                        block.tabs.push(ChartTab {
                            id: "extra".into(),
                            kind: TabKind::Add,
                            set: Some(7),
                            coin: CoinRef::Stack,
                            core: CoreRef::All,
                            view: None,
                            main_detects: None,
                        });
                        block.shown = Some("extra".into());
                    },
                    c,
                );
            });
            t.settle();
            t.backend.read_with(&t.cx, |b, _| {
                let strip = &b.preset_charts[GROUP].by_name["ChartTabs"];
                assert!(strip.visible && strip.numbered && strip.panes.is_empty());
            });
            cannot_send(t, child, (child, older));
            // A fresh rest at the same local B must displace the newer, now hidden A.
            rest(t, child);
            assert_eq!(shown(t, "Button").reach, "XBETA");
            tap_child(t, child);
            accepted(2, B_MARKET, "CancelMarketBuys");
        },
    );
}
