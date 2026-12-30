//! Real charts in one GPUI window, with the original Shell handling each press.

use super::*;
use crate::hotkeys::WindowTarget;
use crate::panels::instance::BlockCx;
use gpui::{IntoElement, ParentElement, Styled};
use moon_core::config::presets::sections::{
    blocks::{BlockSettings, ChartBlock, ChartTab, CoinRef, CoreRef},
    chart_tabs::TabKind,
};

mod regression;

const BARE: &str = "ChartTabs";
const COPY: &str = "ChartTabs~copy";

/// The dock supplies the same two entities. Keep the fixture independent of dock placement.
struct Pair {
    first: Entity<ChartTabs>,
    second: Entity<ChartTabs>,
}

impl gpui::Render for Pair {
    /// Equal halves make both charts reachable by real mouse movement.
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        moon_ui::h_flex()
            .size_full()
            .child(
                gpui::div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.first.clone()),
            )
            .child(
                gpui::div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.second.clone()),
            )
    }
}

/// Keep both command channels live and mark their local account snapshots ready.
fn pair(app: &mut gpui::TestAppContext, backend: Entity<Backend>) -> Stand {
    backend.update(app, |b, _| {
        *b.session.store_mut() = fixtures::core_store(4, 1, 0, 0, 0);
        b.presets_writable = true;
        b.config.charts_split_by_core = false;
    });
    let mut keys = None;
    let window = app.open_window(size(px(1800.), px(900.)), |window, cx| {
        let shell = cx.new(|cx| {
            Shell::new(
                backend.clone(),
                GROUP.into(),
                Some(key(FIRST)),
                0.,
                Default::default(),
                window,
                cx,
            )
        });
        keys = Some(Keys::Group(shell));
        let first = backend.read(cx).preset_charts[GROUP].upgrade().unwrap();
        let second = cx.new(|cx| {
            ChartTabs::for_block(
                backend.clone(),
                BlockCx {
                    preview: None,
                    group: GROUP.into(),
                    name: COPY.into(),
                },
                Some(key(SECOND)),
                0.,
                Default::default(),
                window,
                cx,
            )
        });
        backend.update(cx, |b, c| {
            b.sync_chart_hosts(GROUP, &[BARE.into(), COPY.into()], &[], c)
        });
        let pair = cx.new(|_| Pair { first, second });
        moon_ui::Root::new(pair, window, cx)
    });
    let mut stand = Stand {
        visual: VisualTestContext::from_window(window.into(), app),
        backend,
        keys: keys.unwrap(),
    };
    stand.register_group();
    stand.draw();
    stand
}

/// A report opened on a line must outrank a previous rest on another chart.
#[test]
fn report_chart_follows_the_press() {
    with_cores(
        concat!(module_path!(), "::report_chart_follows_the_press"),
        |app, backend| {
            let mut stand = pair(app, backend.clone());
            stand.point_at(FIRST);
            stand.rest();
            stand.visual.update(|window, cx| {
                let b = backend.read(cx);
                let hosts = &b.preset_charts[GROUP];
                let id = window.window_handle().window_id();
                let pane = hosts
                    .visible_panes()
                    .find(|p| p.market == key(SECOND))
                    .unwrap();
                assert_eq!(hosts.report_copy(pane.pane.entity_id()), Some(2));
                assert_eq!(hosts.report_target(b, id, cx), Some((key(FIRST), Some(1))));
            });
            // The second strip has no unique fallback market. The order line must win.
            let front = stand.visual.update(|window, cx| {
                let tabs = backend.read(cx).preset_charts[GROUP].named(COPY).unwrap();
                tabs.update(cx, |tabs, cx| {
                    let stack = tabs.restored_add_stack(1, ChartBucket::Shared, cx);
                    stack.update(cx, |stack, cx| fill(stack, &[SECOND, THIRD], cx));
                    tabs.watch_regular_stack_target(&stack, cx);
                    tabs.add.push((1, ChartBucket::Shared, stack));
                    tabs.active = Tab::Add(1, ChartBucket::Shared);
                    tabs.sync_inactive_chart_visibility(cx);
                    tabs.sync_main_chart_target(cx);
                    cx.notify();
                });
                window.window_handle()
            });
            stand.draw();
            let at = stand.visual.update(|_, cx| {
                let pane = backend.read(cx).preset_charts[GROUP]
                    .visible_panes()
                    .find(|p| p.market == key(THIRD))
                    .unwrap()
                    .pane
                    .upgrade()
                    .unwrap();
                let mut row = fixtures::order_row(0, &[]);
                row.market = THIRD.1.into();
                row.coin = "XGAMMA".into();
                row.sell_create_time_ms = row.create_time_ms;
                let price = row.sell_price;
                backend.update(cx, |b, _| {
                    let core = b.session.store_mut().core_mut(THIRD.0).unwrap();
                    core.apply(moon_core::feed::FeedMsg::OrdersConfirmed);
                    core.apply(moon_core::feed::FeedMsg::OrderLines(vec![row].into()));
                });
                pane.update(cx, |chart, _| chart.report_line_position(price as f32))
            });
            stand
                .visual
                .simulate_mouse_move(at, None, Modifiers::none());
            stand
                .visual
                .simulate_mouse_down(at, gpui::MouseButton::Right, Modifiers::none());
            let report = app.update(|cx| {
                crate::problem_report::work::tests::menu_snapshot(&backend, front, cx)
            });
            assert_eq!(
                report.origin.panel_copy(),
                Some(moon_core::problem_report::input::PanelCopy::Chart(2))
            );
            let chart = report.charts.first().expect("pressed chart");
            assert_eq!((chart.core, chart.copy), (THIRD.0, Some(2)));
            assert_eq!(chart.absent, [1]);
            // Re-read the same visible line with no selected core. The production
            // inventory must still find its pane and pass the live identity check.
            let overview = app.update(|cx| {
                backend.update(cx, |b, _| {
                    b.layout
                        .workspace_mode_by_group
                        .insert(GROUP.into(), moon_core::config::WorkspaceMode::AutoTrading);
                    b.layout.auto_workspace_core_by_group.remove(GROUP);
                    assert!(b.is_auto_overview_scope(GROUP));
                });
                crate::problem_report::work::tests::observe_menu(&report.origin);
                crate::problem_report::work::tests::menu_snapshot(&backend, front, cx)
            });
            let chart = overview.charts.first().expect("pressed overview chart");
            assert_eq!((chart.core, chart.copy), (THIRD.0, Some(2)));
            stand.close();
        },
    );
}

/// A pointer crossing or the last publishing host must not select an unpointed trading target.
#[test]
fn two_hosts_send_only_to_the_chart_under_the_pointer() {
    with_cores(
        concat!(
            module_path!(),
            "::two_hosts_send_only_to_the_chart_under_the_pointer"
        ),
        |app, backend| {
            use moon_core::session::take_sent_core_commands;
            let mut stand = pair(app, backend.clone());
            for order in [[BARE, COPY], [COPY, BARE]] {
                stand.visual.update(|_, cx| {
                    for name in order {
                        let view = backend.read(cx).preset_charts[GROUP].named(name).unwrap();
                        view.update(cx, |tabs, c| tabs.sync_main_chart_target(c));
                    }
                    let b = backend.read(cx);
                    assert_eq!(b.main_chart_target(GROUP), Some(key(FIRST)));
                    assert_eq!(b.main_open_markets(GROUP), &[key(FIRST), key(SECOND)]);
                    assert_eq!(b.chart_books(GROUP), &[key(FIRST), key(SECOND)]);
                });
            }
            stand.point_off_charts();
            take_sent_core_commands();
            let (_, warnings) = stand.press(HotkeyAction::CancelBuy, HotkeyPress::POINTER);
            assert!(
                take_sent_core_commands().is_empty(),
                "ambiguous Cancel Buy reached a core"
            );
            assert_eq!(
                warnings,
                [rust_i18n::t!("hotkeys.several_charts").to_string()]
            );
            stand.keys_refuse();
            assert!(take_sent_core_commands().is_empty());
            for coin in [SECOND, FIRST] {
                stand.point_at(coin);
                for (key, action, command) in [
                    (
                        HotkeyAction::CancelBuy,
                        "cancel market buys",
                        "CancelMarketBuys",
                    ),
                    (
                        HotkeyAction::PanicSellOne,
                        "market sell position",
                        "MarketSellPosition",
                    ),
                ] {
                    take_sent_core_commands();
                    stand.press(key, HotkeyPress::POINTER);
                    let sent = take_sent_core_commands();
                    assert_eq!(sent.len(), 1, "{sent:?}");
                    assert_eq!(sent[0].core, coin.0);
                    assert_eq!(sent[0].action, action);
                    assert_eq!(
                        sent[0].command,
                        format!("{command} {{ market: {:?} }}", coin.1)
                    );
                }
            }
            stand.point_off_charts();
            take_sent_core_commands();
            stand.keys_refuse();
            assert!(take_sent_core_commands().is_empty());
            stand.close();
        },
    );
}

/// Two readers measure the same painted plot. Their requests must never add up, even for one frame.
#[test]
fn remaining_book_keeps_its_insets() {
    with_cores(
        concat!(module_path!(), "::remaining_book_keeps_its_insets"),
        |app, backend| {
            let mut stand = pair(app, backend.clone());
            let (chart, b) = stand.visual.update(|_, cx| {
                let hosts = &backend.read(cx).preset_charts[GROUP];
                (
                    hosts.named(BARE).unwrap(),
                    hosts.named(COPY).unwrap().entity_id(),
                )
            });
            let a = chart.entity_id();
            stand.visual.update(|_, cx| {
                chart.update(cx, |tabs, c| {
                    tabs.align_book(a, Some([12., 3.]), c);
                    tabs.align_book(b, Some([7., 5.]), c);
                    assert_eq!(tabs.book_insets, [12., 5.]);
                });
            });
            stand.draw();
            stand.visual.update(|_, cx| {
                chart.update(cx, |tabs, c| {
                    tabs.align_book(b, Some([-5., 0.]), c);
                    tabs.align_book(a, None, c);
                    assert_eq!(tabs.book_insets, [7., 5.]);
                    tabs.align_book(b, None, c);
                    assert_eq!(tabs.book_insets, [0., 0.]);
                });
            });
        },
    );
}

/// A closing detached stack belongs to the live Main even while its own strip is mode-parked.
#[test]
fn closing_detached_stack_moves_out_of_the_parked_strip() {
    with_cores(
        concat!(
            module_path!(),
            "::closing_detached_stack_moves_out_of_the_parked_strip"
        ),
        |app, backend| {
            let mut stand = pair(app, backend.clone());
            let stack = stand.visual.update(|_, cx| {
                let from = backend.read(cx).preset_charts[GROUP].named(COPY).unwrap();
                let stack = from.update(cx, |tabs, c| {
                    let stack = tabs.restored_add_stack(7, ChartBucket::Shared, c);
                    stack.update(c, |s, c| {
                        s.origin_host = COPY.to_owned();
                        s.set_detached(true, c);
                        fill(s, &[THIRD], c);
                    });
                    tabs.detached.push((7, ChartBucket::Shared, stack.clone()));
                    stack
                });
                backend.update(cx, |b, c| {
                    b.sync_chart_hosts(GROUP, &[BARE.into()], &[COPY.into()], c)
                });
                stack
            });
            stand.visual.run_until_parked();
            stand.visual.update(|_, cx| {
                backend.update(cx, |b, c| {
                    b.chart_repin_request
                        .push((GROUP.into(), COPY.into(), 7, ChartBucket::Shared));
                    c.notify();
                })
            });
            stand.visual.run_until_parked();
            stand.visual.read(|cx| {
                let b = backend.read(cx);
                let hosts = &b.preset_charts[GROUP];
                assert!(b.chart_repin_request.is_empty());
                assert_eq!(
                    hosts
                        .named(BARE)
                        .unwrap()
                        .read(cx)
                        .add_stack(7, &ChartBucket::Shared),
                    Some(stack)
                );
                assert!(
                    hosts.by_name[COPY]
                        .view
                        .as_ref()
                        .unwrap()
                        .upgrade()
                        .unwrap()
                        .read(cx)
                        .detached
                        .is_empty()
                );
            });
            stand.close();
        },
    );
}

/// Replace the list exactly as the dock does after a preset switch.
fn order(stand: &mut Stand, names: &[&str]) {
    stand.visual.update(|_, cx| {
        stand.backend.update(cx, |b, c| {
            let names: Vec<_> = names.iter().map(|name| name.to_string()).collect();
            b.sync_chart_hosts(GROUP, &names, &[], c);
            b.sync_chart_hosts(GROUP, &names, &[], c);
        })
    });
    stand.visual.run_until_parked();
}

/// Rebuilding a dock cannot lose coins or make waiting ones tradable.
#[test]
fn a_removed_host_hands_its_coins_to_main_even_across_an_empty_dock() {
    with_cores(
        concat!(
            module_path!(),
            "::a_removed_host_hands_its_coins_to_main_even_across_an_empty_dock"
        ),
        |app, backend| {
            let mut stand = pair(app, backend.clone());
            order(&mut stand, &[BARE]);
            stand.visual.read(|cx| {
                let b = backend.read(cx);
                assert_eq!(b.main_open_markets(GROUP), &[key(FIRST), key(SECOND)]);
                assert_eq!(b.window_target(GROUP), WindowTarget::Market(key(FIRST)));
            });
            order(&mut stand, &[]);
            stand.visual.read(|cx| {
                let b = backend.read(cx);
                assert_eq!(b.window_target(GROUP), WindowTarget::NoChart);
                assert!(b.main_open_markets(GROUP).is_empty());
            });
            order(&mut stand, &[BARE]);
            stand.visual.read(|cx| {
                let b = backend.read(cx);
                assert_eq!(b.main_open_markets(GROUP), &[key(FIRST), key(SECOND)]);
                let view = b.preset_charts[GROUP].upgrade().unwrap();
                assert_eq!(view.read(cx).main.read(cx).chart_panels().count(), 2);
            });
            stand.close();
        },
    );
}

/// Closing a third block may drop its handle before dock synchronization. Neither survivor
/// should lose or gain any chart except the one moving to Main.
#[test]
fn closing_one_copy_does_not_move_its_twin() {
    with_cores(
        concat!(module_path!(), "::closing_one_copy_does_not_move_its_twin"),
        |app, backend| {
            let mut stand = pair(app, backend.clone());
            let third = stand.visual.update(|window, cx| {
                let view = cx.new(|c| {
                    ChartTabs::for_block(
                        backend.clone(),
                        BlockCx {
                            preview: None,
                            group: GROUP.into(),
                            name: "ChartTabs~more".into(),
                        },
                        Some(key(THIRD)),
                        0.,
                        Default::default(),
                        window,
                        c,
                    )
                });
                backend.update(cx, |b, c| {
                    b.sync_chart_hosts(
                        GROUP,
                        &[BARE.into(), COPY.into(), "ChartTabs~more".into()],
                        &[],
                        c,
                    )
                });
                view
            });
            stand.visual.run_until_parked();
            drop(third);
            order(&mut stand, &[BARE, COPY]);
            stand.visual.read(|cx| {
                let b = backend.read(cx);
                let hosts = &b.preset_charts[GROUP];
                assert_eq!(hosts.by_name[BARE].open, [key(FIRST), key(THIRD)]);
                assert_eq!(hosts.by_name[COPY].open, [key(SECOND)]);
                assert_eq!(b.window_target(GROUP), WindowTarget::SeveralCharts);
            });
            stand.close();
        },
    );
}

/// Escape cannot guess between two hosts. A scale step and close after a rest affect one only.
#[test]
fn navigation_does_not_change_the_other_hosts_scale_or_close_its_chart() {
    with_cores(
        concat!(
            module_path!(),
            "::navigation_does_not_change_the_other_hosts_scale_or_close_its_chart"
        ),
        |app, backend| {
            let mut stand = pair(app, backend.clone());
            stand.press(HotkeyAction::CloseActiveChart, HotkeyPress::POINTER);
            stand.visual.run_until_parked();
            stand.visual.update(|_, cx| {
                assert_eq!(
                    backend.read(cx).main_open_markets(GROUP),
                    &[key(FIRST), key(SECOND)]
                );
                for name in [BARE, COPY] {
                    let view = backend.read(cx).preset_charts[GROUP].named(name).unwrap();
                    view.update(cx, |tabs, c| tabs.pick_active_scale(Some(0.10), c));
                }
            });
            stand.point_at(SECOND);
            stand.rest();
            stand.press(HotkeyAction::ScalePlus, HotkeyPress::POINTER);
            stand.visual.run_until_parked();
            stand.visual.read(|cx| {
                let hosts = &backend.read(cx).preset_charts[GROUP];
                assert_eq!(
                    hosts.named(BARE).unwrap().read(cx).active_scale_value(cx),
                    Some(0.10)
                );
                assert_eq!(
                    hosts.named(COPY).unwrap().read(cx).active_scale_value(cx),
                    Some(0.20)
                );
            });
            stand.press(HotkeyAction::CloseActiveChart, HotkeyPress::POINTER);
            stand.visual.run_until_parked();
            stand.visual.read(|cx| {
                let b = backend.read(cx);
                assert_eq!(b.main_open_markets(GROUP), &[key(FIRST)]);
                assert_eq!(b.window_target(GROUP), WindowTarget::Market(key(FIRST)));
            });
            assert!(
                stand.active_chart().is_none(),
                "a close cannot transfer the rest"
            );
            stand.close();
        },
    );
}

/// A repin selects the original owner while it exists, then Main after its removal.
#[test]
fn repin_survives_an_owner_change_without_taking_a_siblings_tab() {
    with_cores(
        concat!(
            module_path!(),
            "::repin_survives_an_owner_change_without_taking_a_siblings_tab"
        ),
        |app, backend| {
            let mut stand = pair(app, backend.clone());
            for (number, destination) in [(7, COPY), (8, BARE)] {
                let panel = stand.visual.update(|_, cx| {
                    let view = backend.read(cx).preset_charts[GROUP].named(COPY).unwrap();
                    view.update(cx, |tabs, cx| {
                        let stack = tabs.restored_add_stack(number, ChartBucket::Shared, cx);
                        stack.update(cx, |s, c| {
                            s.origin_host = COPY.to_owned();
                            s.set_detached(true, c);
                            fill(s, &[THIRD], c);
                        });
                        tabs.detached
                            .push((number, ChartBucket::Shared, stack.clone()));
                        stack
                    })
                });
                if destination == BARE {
                    order(&mut stand, &[BARE]);
                }
                stand.visual.update(|_, cx| {
                    backend.update(cx, |b, c| {
                        b.chart_repin_request.push((
                            GROUP.into(),
                            COPY.into(),
                            number,
                            ChartBucket::Shared,
                        ));
                        c.notify();
                    });
                });
                stand.visual.run_until_parked();
                stand.visual.read(|cx| {
                    let b = backend.read(cx);
                    assert!(b.chart_repin_request.is_empty());
                    let host = b.preset_charts[GROUP].named(destination).unwrap();
                    assert_eq!(
                        host.read(cx).add_stack(number, &ChartBucket::Shared),
                        Some(panel)
                    );
                });
            }
            stand.close();
        },
    );
}

/// An explicit tab can be placed in either host without changing the order of the dock.
fn entry(kind: TabKind, set: Option<u32>, coin: CoinRef) -> BlockSettings {
    BlockSettings::Chart(ChartBlock {
        tabs: vec![ChartTab {
            id: "local".into(),
            kind,
            set,
            coin,
            core: CoreRef::Uid(3),
            view: None,
            main_detects: None,
        }],
        shown: Some("local".into()),
        strip: Some(false),
    })
}

/// A numbered detect belongs to its named host, and a table open follows Main instead of focus.
#[test]
fn numbered_detect_and_external_open_have_distinct_owners() {
    with_cores(
        concat!(
            module_path!(),
            "::numbered_detect_and_external_open_have_distinct_owners"
        ),
        |app, backend| {
            let mut stand = pair(app, backend.clone());
            stand.visual.update(|_, cx| {
                backend.update(cx, |b, c| {
                    b.edit_block(
                        GROUP,
                        COPY,
                        |e| e.settings = Some(entry(TabKind::Add, Some(7), CoinRef::Stack)),
                        c,
                    );
                });
            });
            stand.visual.run_until_parked();
            stand.visual.update(|_, cx| {
                backend.update(cx, |b, c| {
                    let source = fixtures::core_store(1, 1, 0, 0, 1);
                    for (n, coin) in [(7, THIRD), (8, MAIN)] {
                        let mut row = (**source.core(1).unwrap().detects.front().unwrap()).clone();
                        row.market = coin.1.into();
                        row.add_to_chart = n;
                        row.keep_in_chart_secs = 0;
                        b.session
                            .store_mut()
                            .core_mut(3)
                            .unwrap()
                            .apply(moon_core::feed::FeedMsg::Detects(vec![row]));
                    }
                    assert!(b.open_on_main_if_authorized(Some(GROUP), key(THIRD), false));
                    c.notify();
                });
            });
            stand.visual.run_until_parked();
            stand.visual.read(|cx| {
                let b = backend.read(cx);
                assert_eq!(b.main_chart_target(GROUP), Some(key(THIRD)));
                for (host, n, market) in [(BARE, 8, MAIN.1), (COPY, 7, THIRD.1)] {
                    let view = b.preset_charts[GROUP].named(host).unwrap();
                    let tabs = view.read(cx);
                    assert_eq!(tabs.add.len(), 1, "{host}");
                    assert_eq!(tabs.add[0].0, n);
                    assert_eq!(tabs.add[0].2.read(cx).coins(cx), vec![(3, market.into())]);
                }
            });
            stand.close();
        },
    );
}

/// A fixed chart survives external selection, and a navigation key addresses one strip.
#[test]
fn pointer_steps_only_one_hidden_strip_and_fixed_survives_table_selection() {
    with_cores(
        concat!(
            module_path!(),
            "::pointer_steps_only_one_hidden_strip_and_fixed_survives_table_selection"
        ),
        |app, backend| {
            let mut stand = pair(app, backend.clone());
            stand.visual.update(|_, cx| {
                backend.update(cx, |b, c| {
                    let BlockSettings::Chart(mut block) =
                        entry(TabKind::Main, None, CoinRef::Fixed(SECOND.1.into()))
                    else {
                        unreachable!()
                    };
                    block.tabs.push(ChartTab {
                        id: "later".into(),
                        kind: TabKind::Add,
                        set: Some(5),
                        core: CoreRef::All,
                        coin: CoinRef::Stack,
                        view: None,
                        main_detects: None,
                    });
                    b.edit_block(
                        GROUP,
                        COPY,
                        |e| e.settings = Some(BlockSettings::Chart(block)),
                        c,
                    );
                    assert!(b.open_on_main_if_authorized(Some(GROUP), key(THIRD), false));
                    c.notify();
                });
            });
            stand.draw();
            assert_eq!(stand.current(), Some(key(THIRD)));
            stand.point_at(SECOND);
            stand.rest();
            assert_eq!(stand.active_chart().unwrap().host, COPY);
            stand.press(
                HotkeyAction::StepChartTab { forward: true },
                HotkeyPress::POINTER,
            );
            stand.visual.run_until_parked();
            stand.visual.read(|cx| {
                let b = backend.read(cx);
                let hosts = &b.preset_charts[GROUP];
                assert_eq!(hosts.named(BARE).unwrap().read(cx).active, Tab::Main);
                let copy = hosts.named(COPY).unwrap();
                assert_eq!(copy.read(cx).active, Tab::Add(5, ChartBucket::Shared));
                assert_eq!(
                    copy.read(cx).main.read(cx).active_target(cx),
                    Some(key(SECOND))
                );
                let Some(BlockSettings::Chart(block)) = &b.block(GROUP, COPY).unwrap().settings
                else {
                    panic!("missing entry")
                };
                assert_eq!(block.shown.as_deref(), Some("later"));
            });
            stand.close();
        },
    );
}

/// Two persisted timeframes must survive restart, then a group apply must reach both.
#[test]
fn timeframes_survive_restart_and_apply_all_visits_both_hosts() {
    use crate::chart_tabs::apply_all::{ApplyAll, ApplyMode, KindTargets};
    use crate::chart_tabs::common::{LayoutPopupHost, StackSetting};
    use crate::persistence::chart_persist;
    use moon_core::config::presets::{LoadResult, PresetState};
    use moon_core::market::CandleViewCfg;

    with_cores(
        concat!(
            module_path!(),
            "::timeframes_survive_restart_and_apply_all_visits_both_hosts"
        ),
        |app, backend| {
            let mut stand = pair(app, backend.clone());
            stand.visual.update(|_, cx| {
                backend.update(cx, |b, c| {
                    for name in [BARE, COPY] {
                        b.edit_block(
                            GROUP,
                            name,
                            |e| {
                                e.settings = Some(entry(TabKind::Main, None, CoinRef::Stack));
                            },
                            c,
                        );
                    }
                });
            });
            stand.visual.run_until_parked();
            let view = |tf_min| {
                StackSetting::CandleView(CandleViewCfg {
                    tf_min,
                    ..Default::default()
                })
            };
            stand.visual.update(|_, cx| {
                for (name, tf) in [(BARE, 5), (COPY, 15)] {
                    let strip = backend.read(cx).preset_charts[GROUP].named(name).unwrap();
                    strip.update(cx, |t, c| t.apply_tab_setting(view(tf), c));
                }
            });
            stand.visual.run_until_parked();
            stand.visual.read(|cx| {
                let b = backend.read(cx);
                assert!(b.presets.save());
                assert!(chart_persist::save_all(&b.chart_specs));
            });
            stand.close();
            let restored = app.update(|cx| fixtures::backend_with_cores(4, cx));
            restored.update(app, |b, _| {
                let LoadResult::Loaded(state) = PresetState::load() else {
                    panic!("preset journal")
                };
                b.presets = *state;
                b.chart_specs = chart_persist::load_all();
            });
            let mut stand = pair(app, restored.clone());
            let frames = |cx: &gpui::App| {
                let hosts = &restored.read(cx).preset_charts[GROUP];
                [BARE, COPY].map(|name| {
                    let strip = hosts.named(name).unwrap();
                    strip.read(cx).main.read(cx).candle_view().unwrap().tf_min
                })
            };
            stand.visual.update(|_, cx| {
                assert_eq!(frames(cx), [5, 15]);
                let strip = restored.read(cx).preset_charts[GROUP].named(COPY).unwrap();
                strip.update(cx, |tabs, cx| {
                    let targets = KindTargets::only(tabs.main.read(cx).default_kind());
                    tabs.apply_all(
                        ApplyAll {
                            targets,
                            mode: ApplyMode::Tabs,
                            x_ppm: None,
                            values: vec![view(60)],
                        },
                        cx,
                    );
                });
            });
            stand.visual.run_until_parked();
            stand.visual.read(|cx| assert_eq!(frames(cx), [60, 60]));
            stand.close();
        },
    );
}
