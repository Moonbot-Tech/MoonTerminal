//! What a key, a right click on a detect and «Open in new tab» do to the tabs of the strip.

use gpui::{App, Entity};
use moon_core::config::ChartBucket;
use moon_core::session::CoreId;

use super::host::{GROUP, with_tabs};
use crate::backend::ChartHistoryScope;
use crate::chart_tabs::{ChartTabs, Tab};
use crate::persistence::chart_persist::ChartTabSpec;
use crate::test_support::fixtures::in_own_data_dir;

/// Own the market name of a chart key.
fn key(core: CoreId, market: &str) -> (CoreId, String) {
    (core, market.to_string())
}

/// A saved custom tab named after the coin XALPHA, holding `charts`.
fn saved(num: u32, charts: &[(CoreId, String)]) -> ChartTabSpec {
    let mut spec = ChartTabSpec::new(GROUP.into(), num, ChartBucket::Shared);
    spec.custom_coins = Some(charts.to_vec());
    spec.custom_label = Some("XALPHA".into());
    spec
}

/// The charts of every custom tab, in strip order.
fn custom_charts(tabs: &Entity<ChartTabs>, cx: &App) -> Vec<Vec<(CoreId, String)>> {
    let custom = &tabs.read(cx).custom;
    custom
        .iter()
        .map(|(_, _, stack)| stack.read(cx).coins(cx))
        .collect()
}

#[test]
fn a_scale_step_starts_at_the_pick_and_updates_only_the_active_tab() {
    in_own_data_dir(
        concat!(
            module_path!(),
            "::a_scale_step_starts_at_the_pick_and_updates_only_the_active_tab"
        ),
        || {
            with_tabs(
                vec![saved(100_000, &[]), saved(100_001, &[])],
                |tabs, visual| {
                    visual.update(|window, cx| {
                        tabs.update(cx, |t, c| {
                            t.active = Tab::Custom(100_001, ChartBucket::Shared);
                            t.pick_active_scale(Some(0.10), c);
                            t.backend.update(c, |_, b| {
                                b.emit(crate::chart_tabs::ScaleStep {
                                    host: "ChartTabs".into(),
                                    window: window.window_handle(),
                                    up: true,
                                })
                            });
                        });
                    });
                    visual.run_until_parked();
                    visual.update(|_, cx| {
                        let t = tabs.read(cx);
                        assert_eq!(t.active_scale_value(cx), Some(0.20));
                        let specs = &t.backend.read(cx).chart_specs;
                        let scale = |n| specs.iter().find(|s| s.num == n).unwrap().scale;
                        assert_eq!(scale(100_000), None);
                        assert_eq!(scale(100_001), Some(0.20));
                    });
                },
            );
        },
    );
}

/// Escape closing Main's chart behind a set, a comparison or another panel must fail: the
/// reader sees nothing go. On Main itself it still closes the chart in front, and only that one.
#[test]
fn escape_closes_a_main_chart_only_while_main_is_shown() {
    in_own_data_dir(
        concat!(
            module_path!(),
            "::escape_closes_a_main_chart_only_while_main_is_shown"
        ),
        || {
            let mut comparison = saved(100_001, &[key(1, "XALPHAUSDT"), key(2, "XALPHAUSDT")]);
            comparison.compare_anchor = Some(key(1, "XALPHAUSDT"));
            let specs = vec![saved(100_000, &[key(1, "XALPHAUSDT")]), comparison];
            with_tabs(specs, |tabs, visual| {
                let (backend, main) = visual.update(|_, cx| {
                    let t = tabs.read(cx);
                    let (backend, main) = (t.backend.clone(), t.main.clone());
                    main.update(cx, |m, c| {
                        for market in ["XBETAUSDT", "XGAMMAUSDT"] {
                            m.open_or_focus(1, market.into(), ChartHistoryScope::Default, c);
                        }
                    });
                    (backend, main)
                });
                for (tab, charts_in_front, left) in [
                    (Tab::Custom(100_000, ChartBucket::Shared), true, 2),
                    (Tab::Custom(100_001, ChartBucket::Shared), true, 2),
                    (Tab::Main, false, 2),
                    (Tab::Main, true, 1),
                ] {
                    visual.update(|_, cx| {
                        tabs.update(cx, |t, _| {
                            t.active = tab.clone();
                            t.host_visible = charts_in_front;
                        });
                        backend.update(cx, |b, c| {
                            b.close_active_chart_group = Some(GROUP.into());
                            b.close_active_chart_rev += 1;
                            c.notify();
                        });
                    });
                    visual.run_until_parked();
                    visual.update(|_, cx| {
                        assert_eq!(main.read(cx).chart_panels().count(), left, "on {tab:?}");
                        let custom = custom_charts(tabs, cx);
                        assert_eq!([custom[0].len(), custom[1].len()], [1, 2], "on {tab:?}");
                    });
                }
            });
        },
    );
}

/// Trusting the tab's name must fail: the detect's card is gone by then, and the reader would be
/// left with an emptied tab or with a set of other coins instead of the coin.
#[test]
fn a_right_click_on_a_detect_shows_the_clicked_chart() {
    in_own_data_dir(
        concat!(
            module_path!(),
            "::a_right_click_on_a_detect_shows_the_clicked_chart"
        ),
        || {
            let clicked = || key(1, "XALPHAUSDT");
            let other_core = || key(2, "XALPHAUSDT");
            // What the tab named after the coin holds, and whether the click may show it.
            let cases = [
                (vec![], false),
                (vec![clicked(), key(1, "XBETAUSDT")], false),
                (vec![key(1, "XBETAUSDT")], false),
                (vec![other_core()], false),
                (vec![other_core(), clicked()], true),
            ];
            for (held, reused) in cases {
                with_tabs(vec![saved(100_000, &held)], move |tabs, visual| {
                    visual.update(|_, cx| {
                        tabs.update(cx, |t, c| {
                            t.open_compare_tab(1, "XALPHAUSDT".into(), c);
                        });
                        let num = if reused { 100_000 } else { 100_001 };
                        assert_eq!(
                            tabs.read(cx).active,
                            Tab::Custom(num, ChartBucket::Shared),
                            "over {held:?}"
                        );
                        let mut expected = vec![held.clone()];
                        if !reused {
                            expected.push(vec![clicked()]);
                        }
                        assert_eq!(
                            custom_charts(tabs, cx),
                            expected,
                            "the old tab is left as is"
                        );

                        // The same click again finds the tab the first one showed.
                        tabs.update(cx, |t, c| {
                            t.active = Tab::Main;
                            t.open_compare_tab(1, "XALPHAUSDT".into(), c);
                        });
                        assert_eq!(tabs.read(cx).active, Tab::Custom(num, ChartBucket::Shared));
                        assert_eq!(custom_charts(tabs, cx), expected);
                    });
                });
            }
        },
    );
}

/// Collecting the ticks in a set must fail: the charts would stand, and be saved, at random. A coin
/// unticked and ticked again goes last.
#[test]
fn open_in_new_tab_keeps_the_order_of_the_ticks() {
    in_own_data_dir(
        concat!(
            module_path!(),
            "::open_in_new_tab_keeps_the_order_of_the_ticks"
        ),
        || {
            with_tabs(Vec::new(), |tabs, visual| {
                visual.update(|_, cx| {
                    // Eight coins: a set would have to guess one order out of 40320.
                    let markets = ["XH", "XC", "XF", "XA", "XG", "XB", "XE", "XD"];
                    let mut expected: Vec<_> = markets
                        .iter()
                        .map(|coin| key(1, &format!("{coin}USDT")))
                        .collect();
                    tabs.update(cx, |t, c| {
                        for (core, market) in expected.clone() {
                            t.toggle_coin_selected(core, market, c);
                        }
                        let again = expected.remove(2);
                        for _ in 0..2 {
                            t.toggle_coin_selected(again.0, again.1.clone(), c);
                        }
                        expected.push(again);
                        t.open_selected_in_new_tab(c);
                        assert!(t.coin_selected.is_empty());
                    });
                    assert_eq!(custom_charts(tabs, cx), [expected.clone()]);
                    let specs = &tabs.read(cx).backend.read(cx).chart_specs;
                    let spec = specs.iter().find(|s| s.num != 0).expect("the saved tab");
                    assert_eq!(spec.custom_coins.as_deref(), Some(expected.as_slice()));
                });
            });
        },
    );
}
