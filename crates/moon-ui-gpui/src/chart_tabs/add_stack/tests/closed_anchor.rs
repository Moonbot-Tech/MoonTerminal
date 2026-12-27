//! A comparison ends with its lead chart, whichever way that chart goes, and the trading keys stop
//! addressing it.

use std::time::Duration;

use gpui::{App, Entity, VisualTestContext};
use moon_core::config::{ChartBucket, ChartTabKind};
use moon_core::session::CoreId;

use super::super::AddChartStack;
use crate::chart_tabs::screen_target::stack_target;
use crate::chart_tabs::stack::{CompareRole, compare_role};
use crate::chart_tabs::tests::host::{GROUP, with_tabs};
use crate::chart_tabs::{ChartTabs, Tab};
use crate::hotkeys::WindowTarget;
use crate::persistence::chart_persist::{ChartTabSpec, StackLayoutMode, StackOrientation};
use crate::test_support::fixtures::in_own_data_dir;

/// The chart that leads the comparison and then goes.
const LEAD: (CoreId, &str) = (1, "XALPHAUSDT");
/// The charts that stay.
const REST: [(CoreId, &str); 2] = [(2, "XALPHAUSDT"), (3, "XALPHAUSDT")];
/// The chart Main shows meanwhile.
const MAIN: (CoreId, &str) = (4, "XDELTAUSDT");

/// Own the market name of a chart key.
fn key((core, market): (CoreId, &str)) -> (CoreId, String) {
    (core, market.to_string())
}

/// A way for the lead chart to leave its stack.
#[derive(Clone, Copy, Debug)]
enum Way {
    /// Its × or the middle button.
    Closed,
    /// The same on a tab that keeps the emptied place.
    ClosedInHeldPlace,
    /// Its time ran out.
    Expired,
    /// Its core switched market.
    MarketSwitched,
    /// A detect took its place at the tab's cap.
    Evicted,
}

/// A comparison of three charts, books only, led by [`LEAD`].
fn comparison(way: Way, tabs: &Entity<ChartTabs>, cx: &mut App) -> Entity<AddChartStack> {
    let stack = tabs.update(cx, |tabs, cx| {
        tabs.restored_add_stack(1, ChartBucket::Shared, cx)
    });
    stack.update(cx, |s, c| {
        s.set_hold_vacated(matches!(way, Way::ClosedInHeldPlace));
        if matches!(way, Way::ClosedInHeldPlace) {
            s.set_layout(Some(StackLayoutMode::Fit), Some(200), None, c);
        }
        s.set_orientation(Some(StackOrientation::Horizontal), c);
        s.set_max_charts(Some(3), Some(true), c);
        let ttl = if matches!(way, Way::Expired) {
            5.0
        } else {
            f64::INFINITY
        };
        s.add_detect_coin(LEAD.0, LEAD.1, ttl, c);
        for (core, market) in REST {
            s.add_detect_coin(core, market, f64::INFINITY, c);
        }
        s.restore_compare(Some(key(LEAD)), true, c);
        assert_eq!(s.compare_anchor(), Some(key(LEAD)));
        let window = s.charts[0].panel.read(c).y_window();
        assert!(window.is_some(), "the lead shares its price scale");
        assert_eq!(s.charts[1].panel.read(c).comparison_window(), window);
        assert_eq!(roles(s), [Anchor, Follower, Follower]);
        assert_eq!(s.default_kind(), ChartTabKind::Compare);
    });
    stack
}

use CompareRole::{Anchor, Follower, Normal};

/// The part each open chart plays in the comparison.
fn roles(stack: &AddChartStack) -> Vec<CompareRole> {
    (0..stack.charts.len())
        .map(|ix| {
            compare_role(
                &stack.charts,
                &stack.compare_anchor,
                stack.compare_orderbook_only,
                ix,
            )
        })
        .collect()
}

/// Take the lead chart away.
fn lose_lead(way: Way, stack: &Entity<AddChartStack>, visual: &mut VisualTestContext) {
    match way {
        Way::Closed | Way::ClosedInHeldPlace => visual.update(|_, cx| {
            let lead = stack.read(cx).charts[0].panel.clone();
            lead.update(cx, |panel, cx| panel.close_all_panes(cx));
        }),
        Way::Expired => {
            // Deadlines are read off the real clock, their timers off the test one.
            std::thread::sleep(Duration::from_millis(20));
            visual.executor().advance_clock(Duration::from_secs(1));
        }
        Way::MarketSwitched => visual.update(|_, cx| {
            stack.update(cx, |s, c| assert!(s.close_core(LEAD.0, c)));
        }),
        Way::Evicted => visual.update(|_, cx| {
            stack.update(cx, |s, c| {
                s.add_detect_coin(5, "XGAMMAUSDT", f64::INFINITY, c)
            });
        }),
    }
    visual.run_until_parked();
}

/// The remaining charts are ordinary ones and nothing remembers the comparison.
fn assert_ended(way: Way, stack: &Entity<AddChartStack>, cx: &App) {
    let s = stack.read(cx);
    assert_eq!(s.compare_anchor(), None, "{way:?}");
    assert!(!s.compare_orderbook_only(), "{way:?}");
    assert_ne!(s.default_kind(), ChartTabKind::Compare, "{way:?}");
    assert!(roles(s).iter().all(|role| *role == Normal), "{way:?}");
    let coins = s.coins(cx);
    assert!(!coins.contains(&key(LEAD)), "{way:?}");
    for chart in REST {
        assert!(coins.contains(&key(chart)), "{way:?}");
    }
    for panel in s.chart_panels() {
        assert!(!panel.read(cx).follows_comparison(), "{way:?}");
    }
}

/// Every way of losing the lead chart.
const WAYS: [Way; 5] = [
    Way::Closed,
    Way::ClosedInHeldPlace,
    Way::Expired,
    Way::MarketSwitched,
    Way::Evicted,
];

/// Leaving the anchor behind must fail: New Long, Cancel Buy and Panic Sell would act on the
/// market of a chart that is no longer there.
#[test]
fn trading_keys_leave_a_closed_lead_chart_on_a_tab() {
    in_own_data_dir(
        concat!(
            module_path!(),
            "::trading_keys_leave_a_closed_lead_chart_on_a_tab"
        ),
        || {
            for way in WAYS {
                with_tabs(Vec::new(), move |tabs, visual| {
                    let stack = visual.update(|_, cx| {
                        let stack = comparison(way, tabs, cx);
                        tabs.update(cx, |t, c| {
                            t.main.update(c, |main, c| {
                                let scope = crate::backend::ChartHistoryScope::Default;
                                main.open_or_focus(MAIN.0, MAIN.1.into(), scope, c)
                            });
                            t.add.push((1, ChartBucket::Shared, stack.clone()));
                            t.active = Tab::Add(1, ChartBucket::Shared);
                            t.watch_regular_stack_target(&stack, c);
                            assert_eq!(t.screen_target(c), WindowTarget::Market(key(LEAD)));
                        });
                        stack
                    });
                    lose_lead(way, &stack, visual);
                    visual.update(|_, cx| {
                        assert_ended(way, &stack, cx);
                        // Two or three charts are left and Main is covered: no key may guess.
                        let target = tabs.read(cx).screen_target(cx);
                        assert_eq!(target, WindowTarget::SeveralCharts, "{way:?}");
                    });
                });
            }
        },
    );
}

/// The same in a window of its own, whose keys address its only chart or none at all.
#[test]
fn trading_keys_leave_a_closed_lead_chart_in_a_detached_window() {
    in_own_data_dir(
        concat!(
            module_path!(),
            "::trading_keys_leave_a_closed_lead_chart_in_a_detached_window"
        ),
        || {
            for way in WAYS {
                with_tabs(Vec::new(), move |tabs, visual| {
                    let stack = visual.update(|_, cx| {
                        let stack = comparison(way, tabs, cx);
                        stack.update(cx, |s, c| s.set_detached(true, c));
                        let target = stack_target(stack.read(cx), cx);
                        assert_eq!(target, WindowTarget::Market(key(LEAD)));
                        stack
                    });
                    lose_lead(way, &stack, visual);
                    visual.update(|_, cx| {
                        assert_ended(way, &stack, cx);
                        let target = stack_target(stack.read(cx), cx);
                        assert_eq!(target, WindowTarget::SeveralCharts, "{way:?}");
                    });
                });
            }
        },
    );
}

/// Closing a chart that only follows must not end the comparison of the ones that stay.
#[test]
fn a_comparison_outlives_a_closed_follower() {
    in_own_data_dir(
        concat!(module_path!(), "::a_comparison_outlives_a_closed_follower"),
        || {
            with_tabs(Vec::new(), |tabs, visual| {
                let stack = visual.update(|_, cx| {
                    let stack = comparison(Way::Closed, tabs, cx);
                    let follower = stack.read(cx).charts[1].panel.clone();
                    follower.update(cx, |panel, cx| panel.close_all_panes(cx));
                    stack
                });
                visual.run_until_parked();
                visual.update(|_, cx| {
                    let s = stack.read(cx);
                    assert_eq!(s.compare_anchor(), Some(key(LEAD)));
                    assert_eq!(roles(s), [Anchor, Follower]);
                });
            });
        },
    );
}

/// A tab saved with an anchor it no longer holds comes back as an ordinary set, and closing the
/// lead of a sound one takes the comparison out of the saved tab too.
#[test]
fn a_saved_tab_keeps_no_anchor_without_its_chart() {
    in_own_data_dir(
        concat!(
            module_path!(),
            "::a_saved_tab_keeps_no_anchor_without_its_chart"
        ),
        || {
            let saved = |num, charts: &[(CoreId, &str)]| {
                let mut spec = ChartTabSpec::new(GROUP.into(), num, ChartBucket::Shared);
                spec.custom_coins = Some(charts.iter().copied().map(key).collect());
                spec.custom_label = Some("XALPHA".into());
                spec.compare_anchor = Some(key(LEAD));
                spec.compare_orderbook_only = true;
                spec
            };
            let specs = vec![
                saved(100_000, &REST),
                saved(100_001, &[LEAD, REST[0], REST[1]]),
            ];
            with_tabs(specs, |tabs, visual| {
                let sound = visual.update(|_, cx| {
                    let [(_, _, lost), (_, _, sound)] = tabs.read(cx).custom.as_slice() else {
                        panic!("both tabs come back");
                    };
                    let (lost, sound) = (lost.clone(), sound.clone());
                    assert_ended(Way::Closed, &lost, cx);
                    assert_eq!(sound.read(cx).compare_anchor(), Some(key(LEAD)));
                    tabs.update(cx, |t, _| {
                        t.active = Tab::Custom(100_000, ChartBucket::Shared)
                    });
                    let target = tabs.read(cx).screen_target(cx);
                    assert_eq!(target, WindowTarget::SeveralCharts);
                    sound
                });
                lose_lead(Way::Closed, &sound, visual);
                visual.update(|_, cx| {
                    assert_ended(Way::Closed, &sound, cx);
                    let specs = &tabs.read(cx).backend.read(cx).chart_specs;
                    let spec = specs.iter().find(|s| s.num == 100_001).expect("the tab");
                    assert_eq!(spec.compare_anchor, None);
                    assert!(!spec.compare_orderbook_only);
                    assert_eq!(
                        spec.custom_coins.as_deref(),
                        Some(&REST.map(key)[..]),
                        "the other charts stay saved"
                    );
                });
            });
        },
    );
}
