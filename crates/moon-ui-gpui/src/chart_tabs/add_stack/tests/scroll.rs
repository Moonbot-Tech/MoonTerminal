//! Frame requests and chart ownership after a mounted vertical list scrolls past its first tile.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyView, AppContext, Context, Entity, IntoElement, ParentElement, Render, ScrollStrategy,
    Styled, VisualTestContext, Window, div, px, size,
};
use moon_core::config::ChartBucket;
use moon_ui::MoonVirtualListScrollHandle;

use crate::backend::ChartHistoryScope;
use crate::chart_tabs::tests::host::GROUP;
use crate::chart_tabs::{AddChartStack, ChartTabs, DetachedChartHost, Tab};
use crate::panels::ChartPanel;
use crate::panels::instance::BlockCx;
use crate::persistence::chart_persist::StackLayoutMode;
use crate::test_support::fixtures;

const MARKETS: [&str; 3] = ["XALPHAUSDT", "XBETAUSDT", "XGAMMAUSDT"];
const TILE_HEIGHT: u16 = 520;

/// GPUI drains dirty windows inside an update, before the next simulated frame can be delivered.
struct Surface {
    views: Vec<AnyView>,
    draws: Rc<Cell<usize>>,
}

impl Render for Surface {
    /// Bound synchronous redraws as well as counting the draws on subsequent idle ticks.
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.draws.set(self.draws.get() + 1);
        assert!(self.draws.get() <= 32, "chart list never stopped drawing");
        moon_ui::h_flex().size_full().children(
            self.views
                .iter()
                .cloned()
                .map(|view| div().flex_1().min_w_0().h_full().child(view)),
        )
    }
}

/// A second strip gives the header a different Main chart to fall back to.
#[derive(Clone, Copy, PartialEq)]
enum Host {
    Main,
    Add,
    Detached,
    SecondStrip,
}

/// The real scroll handle and panel identities survive every layout pass.
struct List {
    scroll: MoonVirtualListScrollHandle,
    panels: Vec<Entity<ChartPanel>>,
}

/// Make the first and third charts mutually exclusive in the viewport.
fn fill(stack: &mut AddChartStack, cx: &mut Context<AddChartStack>) -> List {
    stack.set_layout(Some(StackLayoutMode::Scroll), None, Some(TILE_HEIGHT), cx);
    stack.set_layout_columns(Some(1), Some(true), None, cx);
    for market in MARKETS {
        stack.add_coin(1, market, f64::INFINITY, cx);
    }
    List {
        scroll: stack.scroll.clone(),
        panels: stack.chart_panels().cloned().collect(),
    }
}

/// Install the stack through its normal strip observer so viewport changes reach the header.
fn docked(host: Host, tabs: &mut ChartTabs, cx: &mut Context<ChartTabs>) -> List {
    if host == Host::Main {
        return tabs.main.update(cx, |main, cx| {
            main.set_layout(Some(StackLayoutMode::Scroll), None, Some(TILE_HEIGHT), cx);
            main.set_layout_columns(Some(1), Some(true), None, cx);
            for market in MARKETS {
                main.open_or_focus(1, market.into(), ChartHistoryScope::Default, cx);
            }
            List {
                scroll: main.expand_for_scroll(cx),
                panels: main.chart_panels().cloned().collect(),
            }
        });
    }
    let stack = tabs.restored_add_stack(1, ChartBucket::Shared, cx);
    let list = stack.update(cx, fill);
    tabs.watch_regular_stack_target(&stack, cx);
    tabs.add.push((1, ChartBucket::Shared, stack));
    tabs.active = Tab::Add(1, ChartBucket::Shared);
    tabs.sync_inactive_chart_visibility(cx);
    tabs.sync_main_chart_target(cx);
    list
}

/// Exercise the pinned list's measurement, prepaint and observer paths on synthetic cores.
fn check(name: &str, host: Host) {
    fixtures::in_own_data_dir(&format!("{}::{name}", module_path!()), || {
        fixtures::on_visual_stack(move || {
            let mut app = fixtures::visual_app();
            app.update(moon_ui::init);
            let backend = app.update(|cx| fixtures::backend_with_cores(2, cx));
            let draws = Rc::new(Cell::new(0));
            let mut mounted = None;
            let mut marked = None;
            let handle = app.open_window(size(px(1600.), px(480.)), |window, cx| {
                let mut views = Vec::new();
                if host == Host::Detached {
                    let stack = cx.new(|_| {
                        AddChartStack::new(backend.clone(), GROUP.into(), 1, 0., Default::default())
                    });
                    stack.update(cx, |s, c| s.set_detached(true, c));
                    mounted = Some(stack.update(cx, fill));
                    let detached = cx.new(|cx| {
                        DetachedChartHost::new(
                            stack,
                            backend.clone(),
                            GROUP.into(),
                            1,
                            ChartBucket::Shared,
                            window,
                            cx,
                        )
                    });
                    views.push(detached.into());
                } else {
                    let initial = if host == Host::Main {
                        (1, MARKETS[0].into())
                    } else {
                        (2, "XDELTAUSDT".into())
                    };
                    let first = cx.new(|cx| {
                        ChartTabs::new(
                            backend.clone(),
                            GROUP.into(),
                            Some(initial),
                            0.,
                            Default::default(),
                            window,
                            cx,
                        )
                    });
                    let tabs = if host == Host::SecondStrip {
                        views.push(first.into());
                        let second = cx.new(|cx| {
                            ChartTabs::for_block(
                                backend.clone(),
                                BlockCx {
                                    preview: None,
                                    group: GROUP.into(),
                                    name: "ChartTabs~copy".into(),
                                },
                                None,
                                0.,
                                Default::default(),
                                window,
                                cx,
                            )
                        });
                        marked = Some(second.clone());
                        second
                    } else {
                        first
                    };
                    mounted = Some(tabs.update(cx, |t, c| docked(host, t, c)));
                    views.push(tabs.into());
                }
                let surface = cx.new(|_| Surface {
                    views,
                    draws: draws.clone(),
                });
                moon_ui::Root::new(surface, window, cx)
            });
            let mut visual = VisualTestContext::from_window(handle.into(), &app);
            let List { scroll, panels } = mounted.unwrap();
            visual.run_until_parked();
            let visible = || {
                app.read(|cx| {
                    panels
                        .iter()
                        .map(|p| p.read(cx).accepts_pointer_rest())
                        .collect::<Vec<_>>()
                })
            };
            assert_eq!(visible(), [true, false, false]);
            if let Some(tabs) = marked {
                visual.update(|_, cx| {
                    backend.update(cx, |b, _| {
                        b.group_windows.insert(GROUP.into(), handle);
                    });
                    tabs.update(cx, |tabs, cx| tabs.remember_rest(panels[0].entity_id(), cx));
                    assert_eq!(backend.read(cx).header_chart(GROUP), Some((1, MARKETS[0])));
                });
            }
            draws.set(0);
            scroll.scroll_to_item_strict(2, ScrollStrategy::Top);
            visual.update(|window, _| window.refresh());
            visual.simulate_frame();
            assert_eq!(visible(), [false, false, true]);
            if host == Host::SecondStrip {
                visual.read(|cx| {
                    let b = backend.read(cx);
                    assert!(b.preset_charts[GROUP].active().is_none());
                    assert_eq!(b.header_chart(GROUP), Some((2, "XDELTAUSDT")));
                    assert_eq!(b.size_core(GROUP), Some(2));
                });
            }
            let requests = visual.frame_request_count(handle.into());
            let settled = draws.get();
            for _ in 0..3 {
                visual.simulate_frame();
            }
            assert_eq!(draws.get(), settled);
            assert_eq!(visual.frame_request_count(handle.into()), requests);
            assert_eq!(visible(), [false, false, true]);
            backend.update(&mut app, |b, _| {
                b.group_windows.remove(GROUP);
            });
            visual.executor().advance_clock(Duration::from_secs(6));
            visual.update(|window, _| window.remove_window());
            visual.run_until_parked();
        });
    });
}

/// Measuring Main's first tile must not keep scheduling another frame.
#[test]
fn main_settles() {
    check("main_settles", Host::Main);
}

/// A scrolled Add tab must park even when the list lays out the first tile for sizing.
#[test]
fn add_settles() {
    check("add_settles", Host::Add);
}

/// A detached Add stack has no dock visibility hook to silence redundant requests.
#[test]
fn detached_settles() {
    check("detached_settles", Host::Detached);
}

/// Suppressing every list notification would leave size and leverage on the hidden tile.
#[test]
fn hidden_mark_releases_header() {
    check("hidden_mark_releases_header", Host::SecondStrip);
}
