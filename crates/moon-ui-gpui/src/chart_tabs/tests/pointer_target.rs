//! What the trading keys and the Exchange books panel act on, in a real group window and in a real
//! detached one: the chart under the pointer, never a chart that is not on screen.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{AppContext as _, Entity, Modifiers, VisualTestContext, point, px, size};
use moon_core::config::ChartBucket;
use moon_core::session::CoreId;

use super::super::detached_host::DetachedChartHost;
use super::super::{AddChartStack, ChartTabs, Tab};
use super::host::GROUP;
use crate::Backend;
use crate::controls::HOVER_DWELL;
use crate::hotkeys::{AIMED, HotkeyAction, HotkeyPress, WARNED};
use crate::panels::ChartPanel;
use crate::persistence::chart_persist::StackOrientation;
use crate::shell::Shell;
use crate::test_support::fixtures;

mod cut;
mod placements;
mod window_look;

/// The chart Main holds while another tab covers it.
const MAIN: (CoreId, &str) = (1, "XDELTAUSDT");
const FIRST: (CoreId, &str) = (2, "XALPHAUSDT");
const SECOND: (CoreId, &str) = (3, "XBETAUSDT");
const THIRD: (CoreId, &str) = (4, "XGAMMAUSDT");

/// Every kind of key that sends something for one market through the shared `apply`.
const MARKET_KEYS: [HotkeyAction; 9] = [
    HotkeyAction::CancelBuy,
    HotkeyAction::PanicSell,
    HotkeyAction::PanicSellOne,
    HotkeyAction::JoinSells,
    HotkeyAction::ClickImmunity { on: true },
    HotkeyAction::SplitOrder { parts: 3 },
    HotkeyAction::ShiftOrder {
        sell: false,
        up: true,
    },
    HotkeyAction::ShiftOrder {
        sell: true,
        up: false,
    },
    HotkeyAction::ClickImmunity { on: false },
];
const ENTRY_KEYS: [HotkeyAction; 2] = [HotkeyAction::NewLong, HotkeyAction::NewShort];

/// Own the market name of a chart key.
fn key((core, market): (CoreId, &str)) -> (CoreId, String) {
    (core, market.to_string())
}

/// The window that holds the keyboard.
enum Keys {
    Group(Entity<Shell>),
    Detached(Entity<DetachedChartHost>),
}

/// Use the same detached chart root for editor tests and cursor targeting tests.
pub(crate) fn detached_root(
    app: &mut gpui::TestAppContext,
    backend: Entity<Backend>,
    charts: &'static [(CoreId, &'static str)],
) -> gpui::WindowHandle<moon_ui::Root> {
    let (mut stand, _) = Stand::detached(app, backend, charts);
    stand
        .visual
        .update(|window, _| window.window_handle().downcast().unwrap())
}

/// One open window over live synthetic cores.
struct Stand {
    visual: VisualTestContext,
    backend: Entity<Backend>,
    keys: Keys,
}

/// Run `check` over the state with four synthetic cores of one group.
fn with_cores(
    test: &str,
    check: impl FnOnce(&mut gpui::TestAppContext, Entity<Backend>) + Send + 'static,
) {
    fixtures::in_own_data_dir(test, || {
        fixtures::on_visual_stack(|| {
            let _locale = crate::test_locale::force("en");
            let mut app = fixtures::visual_app();
            app.update(moon_ui::init);
            let backend = app.update(|cx| fixtures::backend_with_cores(4, cx));
            check(&mut app, backend);
        });
    });
}

/// Fill a stack with charts that never expire.
fn fill(
    stack: &mut AddChartStack,
    charts: &[(CoreId, &str)],
    cx: &mut gpui::Context<AddChartStack>,
) {
    for (core, market) in charts {
        stack.add_detect_coin(*core, market, f64::INFINITY, cx);
    }
}

impl Stand {
    /// The group window, with [`MAIN`] on its Main tab.
    fn group(app: &mut gpui::TestAppContext, backend: Entity<Backend>) -> Self {
        let (state, mut built) = (backend.clone(), None);
        let window = app.open_window(size(px(1900.), px(1000.)), |window, cx| {
            let shell = cx.new(|cx| {
                Shell::new(
                    state,
                    GROUP.into(),
                    None,
                    0.,
                    Default::default(),
                    window,
                    cx,
                )
            });
            built = Some(shell.clone());
            moon_ui::Root::new(shell, window, cx)
        });
        let mut stand = Self {
            visual: VisualTestContext::from_window(window.into(), app),
            backend,
            keys: Keys::Group(built.expect("the shell was built")),
        };
        stand.tabs(|tabs, cx| {
            tabs.main.update(cx, |main, cx| {
                let scope = crate::backend::ChartHistoryScope::Default;
                main.open_or_focus(MAIN.0, MAIN.1.into(), scope, cx)
            });
        });
        stand.draw();
        stand
    }

    /// A window of its own holding `charts`.
    fn detached(
        app: &mut gpui::TestAppContext,
        backend: Entity<Backend>,
        charts: &'static [(CoreId, &'static str)],
    ) -> (Self, Entity<AddChartStack>) {
        let (state, mut built) = (backend.clone(), None);
        let window = app.open_window(size(px(1200.), px(900.)), |window, cx| {
            let shared = ChartBucket::Shared;
            let theme = state.read(cx).config.chart_theme().clone();
            let stack = cx.new(|_| AddChartStack::new(state.clone(), GROUP.into(), 1, 0., theme));
            stack.update(cx, |stack, cx| {
                stack.set_detached(true, cx);
                fill(stack, charts, cx);
            });
            let host = cx.new(|cx| {
                DetachedChartHost::new(stack.clone(), state, GROUP.into(), 1, shared, window, cx)
            });
            built = Some((host.clone(), stack));
            moon_ui::Root::new(host, window, cx)
        });
        let (host, stack) = built.expect("the host was built");
        let mut stand = Self {
            visual: VisualTestContext::from_window(window.into(), app),
            backend,
            keys: Keys::Detached(host),
        };
        stand.draw();
        (stand, stack)
    }

    /// Act on the group's chart tabs.
    fn tabs<R>(
        &mut self,
        act: impl FnOnce(&mut ChartTabs, &mut gpui::Context<ChartTabs>) -> R,
    ) -> R {
        let backend = self.backend.clone();
        let result = self.visual.update(|_, cx| {
            let tabs = backend.read(cx).preset_charts[GROUP]
                .upgrade()
                .expect("tabs");
            tabs.update(cx, act)
        });
        self.visual.run_until_parked();
        result
    }

    /// Add an ordinary tab and show it.
    fn add_tab(&mut self, num: u32, charts: &[(CoreId, &str)]) -> Entity<AddChartStack> {
        let stack = self.tabs(|tabs, cx| {
            let stack = tabs.restored_add_stack(num, ChartBucket::Shared, cx);
            stack.update(cx, |stack, cx| fill(stack, charts, cx));
            tabs.watch_regular_stack_target(&stack, cx);
            tabs.add.push((num, ChartBucket::Shared, stack.clone()));
            stack
        });
        self.show(Tab::Add(num, ChartBucket::Shared));
        stack
    }

    /// Put a tab on screen.
    fn show(&mut self, tab: Tab) {
        self.tabs(|tabs, cx| {
            tabs.active = tab;
            tabs.sync_inactive_chart_visibility(cx);
            tabs.sync_main_chart_target(cx);
            cx.notify();
        });
        self.draw();
    }

    /// Draw until the charts know their places.
    fn draw(&mut self) {
        for _ in 0..3 {
            self.visual.run_until_parked();
            self.visual.update(|window, cx| {
                window.refresh();
                let _ = window.draw(cx);
            });
            self.visual.simulate_frame();
        }
        self.visual.run_until_parked();
    }

    /// Move the pointer to the first spot of the window that `wanted` accepts.
    fn point_where(&mut self, what: &str, wanted: impl Fn(&Self) -> bool) {
        let area = self.visual.update(|window, _| window.viewport_size());
        let (width, height) = (f32::from(area.width), f32::from(area.height));
        for row in 1..24 {
            for column in 1..48 {
                let at = point(
                    px(width * column as f32 / 48.),
                    px(height * row as f32 / 24.),
                );
                self.visual.simulate_mouse_move(at, None, Modifiers::none());
                if wanted(self) {
                    return;
                }
            }
        }
        panic!("no spot in the window for {what}");
    }

    /// The hovered chart, when a key there buys by market rather than places in its book.
    fn hovered(&self) -> Option<(CoreId, String)> {
        self.visual.read(|cx| {
            let chart = self.backend.read(cx).hovered_chart.clone()?.upgrade()?;
            let chart: &ChartPanel = chart.read(cx);
            chart
                .target_at_cursor()
                .filter(|_| !chart.cursor_owns_new_long())
        })
    }

    fn point_at(&mut self, chart: (CoreId, &str)) {
        self.point_where(chart.1, |stand| stand.hovered() == Some(key(chart)));
    }

    fn point_off_charts(&mut self) {
        self.point_where("no chart", |stand| {
            stand
                .visual
                .read(|cx| stand.backend.read(cx).hovered_chart.is_none())
        });
    }

    /// Stay on the spot long enough to count as a rest.
    fn rest(&mut self) {
        self.visual.executor().advance_clock(HOVER_DWELL);
        self.visual.run_until_parked();
        self.visual.executor().advance_clock(HOVER_DWELL);
        self.visual.run_until_parked();
    }

    /// Press one key. Returns the markets it addressed and what the window said.
    fn press(
        &mut self,
        action: HotkeyAction,
        press: HotkeyPress,
    ) -> (Vec<(CoreId, String)>, Vec<String>) {
        AIMED.take();
        WARNED.take();
        self.dispatch(action, press);
        let aimed = AIMED.take().into_iter().map(|(_, market)| market).collect();
        (aimed, WARNED.take())
    }

    /// Return whether the window consumed the press, including refusals that send no command.
    fn dispatch(&mut self, action: HotkeyAction, press: HotkeyPress) -> bool {
        let keys = &self.keys;
        self.visual.update(|window, cx| match keys {
            Keys::Group(shell) => shell.update(cx, |shell, cx| {
                shell.dispatch_hotkey(action, press, window, cx)
            }),
            Keys::Detached(host) => host.update(cx, |host, cx| {
                host.dispatch_hotkey(action, press, window, cx)
            }),
        })
    }

    /// Every market key acts on `chart` and on nothing else.
    fn keys_act_on(&mut self, chart: (CoreId, &str)) {
        for action in MARKET_KEYS {
            let (aimed, said) = self.press(action, HotkeyPress::POINTER);
            assert_eq!(aimed, [key(chart)], "{action:?}");
            if action == HotkeyAction::JoinSells {
                // The synthetic market has no pair of eligible exits.
                let refusal = rust_i18n::t!("errors.join_side", market = chart.1).to_string();
                assert_eq!(said, [refusal]);
            } else if action == HotkeyAction::PanicSellOne {
                // The synthetic core has no live command channel.
                assert_eq!(
                    said,
                    [rust_i18n::t!("core_expert.svc_not_sent").to_string()]
                );
            } else {
                assert_eq!(said, Vec::<String>::new(), "{action:?}");
            }
        }
        // The synthetic cores have not named their exchange, so the entry stops there and names
        // the market it was about to buy.
        for action in ENTRY_KEYS {
            let (aimed, said) = self.press(action, HotkeyPress::POINTER);
            assert!(aimed.is_empty(), "{action:?}");
            assert!(
                matches!(said.as_slice(), [text] if text.contains(chart.1)),
                "{action:?}: {said:?}"
            );
        }
    }

    /// No key sends anything, and each says the same sentence.
    fn keys_refuse(&mut self) {
        let sentence = rust_i18n::t!("hotkeys.several_charts").to_string();
        for action in MARKET_KEYS.into_iter().chain(ENTRY_KEYS) {
            let (aimed, said) = self.press(action, HotkeyPress::POINTER);
            assert_eq!(aimed, [], "{action:?}");
            assert_eq!(said, std::slice::from_ref(&sentence), "{action:?}");
        }
        // A held key does not stack the same notice.
        let held = HotkeyPress {
            repeat: true,
            key: None,
        };
        let (aimed, said) = self.press(HotkeyAction::CancelBuy, held);
        assert_eq!(aimed, []);
        assert_eq!(said, Vec::<String>::new());
    }

    /// The coin of the Exchange books panel.
    fn books(&self) -> Option<(CoreId, String)> {
        self.visual.read(|cx| {
            let target = self.backend.read(cx).books_target_ref(GROUP);
            target.map(|(core, market)| (core, market.to_owned()))
        })
    }

    /// The market the header, the coin list and Orders call the current one.
    fn current(&self) -> Option<(CoreId, String)> {
        self.visual
            .read(|cx| self.backend.read(cx).main_chart_target(GROUP))
    }

    /// The core of the header, and whether a save is due.
    fn header(&self) -> (Option<CoreId>, bool) {
        self.visual.read(|cx| {
            let b = self.backend.read(cx);
            (b.active_trade_core(GROUP), b.layout_dirty)
        })
    }

    fn close(mut self) {
        self.visual.update(|window, _| window.remove_window());
        self.visual.run_until_parked();
    }
}

impl Stand {
    /// Register the fixture's real root just as the group window opener does.
    fn register_group(&mut self) {
        self.visual.update(|window, cx| {
            self.backend.update(cx, |b, _| {
                b.group_windows.insert(
                    GROUP.into(),
                    window.window_handle().downcast::<moon_ui::Root>().unwrap(),
                );
            });
        });
    }

    /// Read outside every panel update so the resolver may inspect the entire visible stack.
    fn active_chart(&mut self) -> Option<crate::chart_tabs::active::ActiveChart> {
        self.visual.update(|window, cx| {
            crate::chart_tabs::active::active_chart(
                self.backend.read(cx),
                window.window_handle().window_id(),
                cx,
            )
        })
    }
}

/// A control in another row needs the actual strip and stack, not just the coin on it.
#[test]
fn a_button_outside_the_strip_tracks_the_visible_tab_and_rejects_a_stale_mark() {
    with_cores(
        concat!(
            module_path!(),
            "::a_button_outside_the_strip_tracks_the_visible_tab_and_rejects_a_stale_mark"
        ),
        |app, backend| {
            let mut stand = Stand::group(app, backend);
            stand.register_group();
            let target = |s: &mut Stand| {
                s.visual.update(|window, cx| {
                    crate::chrome::controls::chart_target(
                        s.backend.read(cx),
                        GROUP,
                        window.window_handle(),
                        cx,
                    )
                })
            };
            let main = target(&mut stand).expect("single Main");
            assert_eq!(main.host, "ChartTabs");
            assert_eq!(main.tab, (0, ChartBucket::Shared));
            assert_eq!(main.pane.unwrap().market, key(MAIN));
            stand.add_tab(7, &[FIRST, SECOND]);
            let tiled = target(&mut stand).expect("strip settings need no pane");
            assert_eq!(tiled.tab, (7, ChartBucket::Shared));
            assert!(tiled.pane.is_none());
            stand.point_at(SECOND);
            stand.rest();
            let pointed = target(&mut stand).expect("pointed Add");
            assert_eq!(pointed.pane.unwrap().market, key(SECOND));
            assert_eq!(pointed.tab, (7, ChartBucket::Shared));
            stand.show(Tab::Main);
            let current = target(&mut stand).expect("Main replaces the stale Add mark");
            assert_eq!(current.tab, (0, ChartBucket::Shared));
            // The one remaining strip still owns its settings. The old Add rest
            // cannot arm the replacement Main until the pointer settles there.
            assert!(current.pane.is_none());
            stand.point_at(MAIN);
            stand.rest();
            assert_eq!(target(&mut stand).unwrap().pane.unwrap().market, key(MAIN));
            stand.close();
        },
    );
}

/// Resolving by coin alone would return the covered Main pane for a matching Custom coin.
#[test]
fn active_pane_tracks_visibility_even_with_the_same_coin() {
    with_cores(
        concat!(
            module_path!(),
            "::active_pane_tracks_visibility_even_with_the_same_coin"
        ),
        |app, backend| {
            let mut stand = Stand::group(app, backend);
            stand.register_group();
            let chart = stand.active_chart().expect("only Main");
            assert_eq!(chart.host, "ChartTabs");
            assert_eq!(chart.market, key(MAIN));
            stand.point_at(MAIN);
            stand.rest();
            stand.tabs(|tabs, cx| tabs.open_compare_tab(MAIN.0, MAIN.1.into(), cx));
            stand.draw();
            assert!(stand.active_chart().is_none(), "covered Main is not active");
            stand.close();
        },
    );
}

/// A dock tab covering the whole host must also hide the remembered pane.
#[test]
fn active_pane_disappears_under_another_dock_tab() {
    with_cores(
        concat!(
            module_path!(),
            "::active_pane_disappears_under_another_dock_tab"
        ),
        |app, backend| {
            let mut stand = Stand::group(app, backend);
            stand.register_group();
            assert!(stand.active_chart().is_some());
            stand.visual.update(|window, cx| {
                let tabs = stand.backend.read(cx).preset_charts[GROUP]
                    .upgrade()
                    .unwrap();
                tabs.update(cx, |t, cx| moon_ui::Panel::set_active(t, false, window, cx));
            });
            assert!(stand.active_chart().is_none());
            stand.close();
        },
    );
}

/// Delaying every rest until a second wake would miss the last 160 ms stop.
#[test]
fn active_pane_counts_from_the_last_pointer_move() {
    with_cores(
        concat!(
            module_path!(),
            "::active_pane_counts_from_the_last_pointer_move"
        ),
        |app, backend| {
            let mut stand = Stand::group(app, backend);
            stand.register_group();
            stand.add_tab(1, &[FIRST, SECOND]);
            stand.point_at(FIRST);
            stand.rest();
            assert_eq!(stand.active_chart().unwrap().market, key(FIRST));
            stand.point_at(SECOND);
            stand.visual.run_until_parked();
            stand
                .visual
                .executor()
                .advance_clock(Duration::from_millis(100));
            stand.visual.run_until_parked();
            assert_eq!(stand.active_chart().unwrap().market, key(FIRST));
            stand
                .visual
                .executor()
                .advance_clock(Duration::from_millis(60));
            stand.visual.run_until_parked();
            assert_eq!(stand.active_chart().unwrap().market, key(SECOND));
            assert_eq!(stand.books(), Some(key(SECOND)));
            stand.close();
        },
    );
}

/// Falling back to the covered Main chart must fail here: Panic Sell and New Long would act on a
/// coin nobody sees.
#[test]
fn keys_on_a_tab_of_several_coins_follow_the_pointer_only() {
    with_cores(
        concat!(
            module_path!(),
            "::keys_on_a_tab_of_several_coins_follow_the_pointer_only"
        ),
        |app, backend| {
            let mut stand = Stand::group(app, backend);
            stand.add_tab(1, &[FIRST, SECOND]);
            assert_eq!(stand.current(), None, "Main is covered");
            for chart in [FIRST, SECOND] {
                stand.point_at(chart);
                stand.keys_act_on(chart);
            }
            stand.point_off_charts();
            stand.keys_refuse();

            // Keys that need no market keep working without a word.
            let (_, said) = stand.press(HotkeyAction::OrderSize(1), HotkeyPress::POINTER);
            assert_eq!(said, Vec::<String>::new());
            stand.close();
        },
    );
}

mod multiple;

/// With one chart to mean, the pointer is not needed: a tab of one coin, a comparison and Main.
#[test]
fn keys_off_the_charts_act_on_the_only_chart_the_anchor_or_main() {
    with_cores(
        concat!(
            module_path!(),
            "::keys_off_the_charts_act_on_the_only_chart_the_anchor_or_main"
        ),
        |app, backend| {
            let mut stand = Stand::group(app, backend);
            stand.point_off_charts();
            stand.keys_act_on(MAIN);

            stand.add_tab(1, &[FIRST]);
            stand.point_off_charts();
            stand.keys_act_on(FIRST);
            assert_eq!(stand.current(), Some(key(FIRST)));
            assert_eq!(stand.books(), Some(key(FIRST)));

            let comparison = stand.add_tab(2, &[SECOND, THIRD]);
            stand.visual.update(|_, cx| {
                comparison.update(cx, |stack, cx| {
                    stack.set_orientation(Some(StackOrientation::Horizontal), cx);
                    stack.restore_compare(Some(key(THIRD)), false, cx)
                })
            });
            stand.show(Tab::Add(2, ChartBucket::Shared));
            stand.point_off_charts();
            stand.keys_act_on(THIRD);
            assert_eq!(stand.books(), Some(key(THIRD)));

            stand.show(Tab::Main);
            stand.point_off_charts();
            stand.keys_act_on(MAIN);
            assert_eq!(stand.books(), Some(key(MAIN)));
            stand.close();
        },
    );
}

/// The same in a window of its own, which used to stay silent.
#[test]
fn keys_in_a_detached_window_follow_the_same_rule() {
    with_cores(
        concat!(
            module_path!(),
            "::keys_in_a_detached_window_follow_the_same_rule"
        ),
        |app, backend| {
            let (mut stand, stack) = Stand::detached(app, backend.clone(), &[FIRST, SECOND]);
            for chart in [FIRST, SECOND] {
                stand.point_at(chart);
                stand.keys_act_on(chart);
            }
            stand.point_off_charts();
            stand.keys_refuse();
            // Closing one leaves a single chart to mean.
            stand.visual.update(|_, cx| {
                stack.update(cx, |stack, cx| assert!(stack.close_core(SECOND.0, cx)))
            });
            stand.draw();
            stand.point_off_charts();
            stand.keys_act_on(FIRST);
            stand.close();
        },
    );
}

/// The books panel shows the chart the pointer last stopped on in this tab. A crossing on the way
/// to the panel, the hidden Main and another tab's chart must not take its place, and none of it may
/// reach the header or repaint a chart.
#[test]
fn the_books_panel_shows_the_chart_the_pointer_rested_on() {
    with_cores(
        concat!(
            module_path!(),
            "::the_books_panel_shows_the_chart_the_pointer_rested_on"
        ),
        |app, backend| {
            let mut stand = Stand::group(app, backend);
            assert_eq!(stand.books(), Some(key(MAIN)));
            let stack = stand.add_tab(1, &[FIRST, SECOND, THIRD]);
            let header = stand.header();
            assert_eq!(header.0, Some(MAIN.0));
            assert_eq!(stand.books(), Some(key(FIRST)), "before the first rest");

            stand.point_at(SECOND);
            assert_eq!(stand.books(), Some(key(FIRST)), "the pointer only arrived");
            let repaints = Rc::new(Cell::new(0));
            let counted = repaints.clone();
            let _watch = stand.visual.update(|_, cx| {
                let charts: Vec<_> = stack.read(cx).chart_panels().cloned().collect();
                charts
                    .into_iter()
                    .map(|chart| {
                        let counted = counted.clone();
                        cx.observe(&chart, move |_, _| counted.set(counted.get() + 1))
                    })
                    .collect::<Vec<_>>()
            });
            stand.rest();
            assert_eq!(stand.books(), Some(key(SECOND)));
            assert_eq!(repaints.get(), 0, "a rest repainted a chart");
            assert_eq!(stand.current(), None, "only the books follow the rest");

            stand.point_at(THIRD);
            stand.point_off_charts();
            stand.rest();
            assert_eq!(stand.books(), Some(key(SECOND)), "a crossing is no rest");
            stand.keys_refuse();
            assert_eq!(stand.header(), header, "hovering reached the header");

            // Another tab has a memory of its own, and this one gets its own back.
            stand.add_tab(2, &[THIRD, FIRST]);
            assert_eq!(stand.books(), Some(key(THIRD)));
            stand.show(Tab::Main);
            assert_eq!(stand.books(), Some(key(MAIN)));
            stand.show(Tab::Add(1, ChartBucket::Shared));
            assert_eq!(stand.books(), Some(key(SECOND)));
            assert_eq!(stand.header(), header, "a tab switch reached the header");

            stand.visual.update(|_, cx| {
                stack.update(cx, |stack, cx| assert!(stack.close_core(SECOND.0, cx)))
            });
            stand.visual.run_until_parked();
            assert_eq!(stand.books(), Some(key(FIRST)), "the shown chart closed");
            stand
                .visual
                .executor()
                .advance_clock(Duration::from_secs(6));
            stand.close();
        },
    );
}

/// The focused window and the chart under the mouse can belong to different windows.
#[test]
fn a_stale_auto_chart_cannot_receive_a_key_from_a_detached_window() {
    with_cores(
        concat!(
            module_path!(),
            "::a_stale_auto_chart_cannot_receive_a_key_from_a_detached_window"
        ),
        |app, backend| {
            let mut group = Stand::group(app, backend.clone());
            let (mut detached, _) = Stand::detached(app, backend.clone(), &[FIRST]);
            // Keep the previous Main visible as it is while the new catalog is missing.
            group.point_at(MAIN);
            group.visual.update(|window, cx| {
                backend.update(cx, |b, _| {
                    b.group_windows.insert(
                        GROUP.into(),
                        window.window_handle().downcast::<moon_ui::Root>().unwrap(),
                    );
                    b.layout
                        .workspace_mode_by_group
                        .insert(GROUP.into(), moon_core::config::WorkspaceMode::AutoTrading);
                    b.layout
                        .auto_workspace_core_by_group
                        .insert(GROUP.into(), FIRST.0);
                    assert!(!b.workspace_action_allows_core(Some(GROUP), MAIN.0));
                    assert!(b.workspace_action_allows_core(Some(GROUP), FIRST.0));
                })
            });
            assert_eq!(group.hovered(), Some(key(MAIN)));
            let (aimed, said) = detached.press(HotkeyAction::CancelBuy, HotkeyPress::POINTER);
            assert!(aimed.is_empty(), "{aimed:?}");
            assert_eq!(
                said,
                [rust_i18n::t!("errors.order_scope", market = MAIN.1).to_string()]
            );
            detached.point_at(FIRST);
            let (aimed, said) = group.press(HotkeyAction::CancelBuy, HotkeyPress::POINTER);
            assert_eq!(aimed, [key(FIRST)]);
            assert!(said.is_empty());

            // A window detached in Classic keeps its own commands after Auto
            // selects a different core, both with and without a hovered pane.
            app.update(|cx| {
                backend.update(cx, |b, _| {
                    b.layout
                        .auto_workspace_core_by_group
                        .insert(GROUP.into(), MAIN.0);
                    assert!(!b.workspace_action_allows_core(Some(GROUP), FIRST.0));
                })
            });
            for hovered in [true, false] {
                if hovered {
                    detached.point_at(FIRST);
                } else {
                    detached.point_off_charts();
                }
                let (aimed, said) = detached.press(HotkeyAction::CancelBuy, HotkeyPress::POINTER);
                assert_eq!(aimed, [key(FIRST)]);
                assert!(said.is_empty());
            }
            detached.close();
            group.close();
        },
    );
}
