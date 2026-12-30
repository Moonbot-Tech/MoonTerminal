//! Mounted controls with independent positive recipients. Require a live button for each send.

use crate::panels::{CoinsPanel, ReportPanel, instance::BlockCx, registry};
use crate::persistence::dock_persist;
use gpui::{Modifiers, MouseButton, Pixels, Point, point};
use moon_core::config::presets::ids::kind_of;
use moon_core::feed::{FeedMsg, RuntimeState};
use moon_core::figures::{DrawStyle, Figure, FigureKind, tools::HLine};
use moon_ui::DockItem;

use super::*;

/// A stopped synthetic runtime offers Restart. Both halves report a known value so the
/// two adjacent slots are real controls too, rather than a pair of placeholder cells.
pub(super) fn rail(t: &mut Terminal) {
    t.backend.update(&mut t.cx, |b, cx| {
        b.layout.workspace_rail_core_status = Some(true);
        b.layout.workspace_rail_trading_buttons = Some(true);
        b.layout.workspace_rail_auto_buttons = Some(true);
        b.set_auto_workspace_rail_width(300., cx);
        for (group, id) in [(GROUP, 1), (PEER, 11)] {
            let data = b.session.store_mut().core_mut(id).unwrap();
            data.apply(FeedMsg::RuntimeState(RuntimeState {
                is_started: false,
                auto_detect_active: true,
                prepared_release_version: None,
            }));
            data.apply(FeedMsg::StrategiesRunning(true, None));
            b.set_workspace_mode(group, WorkspaceMode::AutoTrading, cx);
            b.select_auto_workspace_core(group, Some(id), cx);
        }
        cx.notify();
    });
    t.settle();
    take_sent_core_commands();
}

/// The cell has three equally sized buttons with a small gap.
fn slot(view: &mut VisualTestContext, name: &'static str, index: usize) -> Point<Pixels> {
    let cell = view
        .debug_bounds(name)
        .unwrap_or_else(|| panic!("missing {name}"));
    point(
        cell.left() + cell.size.width * ((index as f32 + 0.5) / 3.),
        cell.center().y,
    )
}

/// Each button must actually send to the peer, and then to the original core after release.
#[test]
fn auto_rail_restart_trading_and_detect_follow_their_window() {
    run(
        concat!(
            module_path!(),
            "::auto_rail_restart_trading_and_detect_follow_their_window"
        ),
        true,
        |t| {
            let own = t.window;
            let peer = t.peer.as_ref().unwrap().1;
            rail(t);
            edit(t, own, true);
            let mut view = visual(t, own);
            let mut other = visual(t, peer);
            let actions = ["RestartNow", "StrategiesAction", "SetAutoDetect"];
            for (index, command) in actions.iter().enumerate() {
                let at = slot(&mut view, "run-Core(1)", index);
                inert(t, |_| pointer::gestures(&mut view, at, command));
                let at = slot(&mut other, "run-Core(11)", index);
                other.simulate_click(at, Modifiers::none());
                accepted(11, "", command);
                t.settle();
            }
            edit(t, own, false);
            for (index, command) in actions.iter().enumerate() {
                let at = slot(&mut view, "run-Core(1)", index);
                view.simulate_click(at, Modifiers::none());
                accepted(1, "", command);
                t.settle();
            }
        },
    );
}

/// Manual mode is local state. The recorder alone could never catch this toggle.
#[test]
fn manual_strategy_switch_waits_for_the_first_unlocked_press() {
    run(
        concat!(
            module_path!(),
            "::manual_strategy_switch_waits_for_the_first_unlocked_press"
        ),
        true,
        |t| {
            let own = t.window;
            let peer = t.peer.as_ref().unwrap().1;
            t.backend.update(&mut t.cx, |b, cx| {
                for id in [1, 11] {
                    let mut row = fixtures::strategy_row(0);
                    row.kind = "Manual".into();
                    row.kind_ordinal = crate::backend::MANUAL_STRATEGY_KIND;
                    b.session
                        .store_mut()
                        .core_mut(id)
                        .unwrap()
                        .apply(FeedMsg::Strategies(vec![row]));
                    b.set_manual_strat(id, false, 0);
                }
                cx.notify();
            });
            t.settle();
            edit(t, own, true);
            let button = |view: &mut VisualTestContext| {
                view.debug_bounds("manual-strategies").unwrap().center()
            };
            let mut view = visual(t, own);
            let mut other = visual(t, peer);
            let at = button(&mut view);
            inert(t, |_| pointer::gestures(&mut view, at, "manual strategy"));
            let peer_button = button(&mut other);
            other.simulate_click(peer_button, Modifiers::none());
            t.settle();
            t.backend.read_with(&t.cx, |b, _| {
                assert!(b.manual_strat_state(11).0);
                assert!(!b.manual_strat_state(1).0);
            });
            edit(t, own, false);
            view.simulate_click(at, Modifiers::none());
            assert!(t.backend.read_with(&t.cx, |b, _| b.manual_strat_state(1).0));
        },
    );
}

/// Keep Main mounted alongside the real table so that navigation can be checked.
pub(super) fn mount(t: &mut Terminal, peer: bool, name: &str) {
    let (shell, window, group, core) = if peer {
        let (shell, window) = t.peer.as_ref().unwrap();
        (shell.clone(), *window, PEER, 11)
    } else {
        (t.shell.clone(), t.window, GROUP, 1)
    };
    let panel = window
        .update(&mut t.cx, |_, w, cx| {
            let dock = shell.read(cx).dock.clone();
            let block = BlockCx {
                preview: None,
                group: group.into(),
                name: name.into(),
            };
            let info = dock_persist::panel_state_with_group(name, group).info;
            let copy = registry::build_copy(
                kind_of(name).unwrap(),
                &t.backend,
                &block,
                &info,
                false,
                w,
                cx,
            );
            let charts = dock
                .update(cx, |d, cx| d.take_panel_by_name("ChartTabs", w, cx))
                .expect("live Main");
            let weak = dock.downgrade();
            charts.on_added_to(weak.clone(), w, cx);
            copy.panel.on_added_to(weak, w, cx);
            let center = DockItem::split(
                false,
                vec![DockItem::panel(charts), DockItem::panel(copy.panel)],
            );
            dock.update(cx, |d, cx| d.set_center(center, w, cx));
            copy.content.view
        })
        .unwrap();
    t.settle();
    match name {
        "Coins" => panel
            .downcast::<CoinsPanel>()
            .ok()
            .unwrap()
            .update(&mut t.cx, |p, cx| p.publish_lock_coin(core, cx)),
        "Report" => panel
            .downcast::<ReportPanel>()
            .ok()
            .unwrap()
            .update(&mut t.cx, |p, cx| p.publish_lock_report(cx)),
        _ => {}
    }
    t.settle();
}

/// Measure the live column and its first record separately so a hidden column or an empty table fails.
pub(super) fn cell(view: &mut VisualTestContext, header: &'static str) -> Point<Pixels> {
    let column = view
        .debug_bounds(header)
        .unwrap_or_else(|| panic!("no {header}"));
    let row = view
        .debug_bounds("moon-table-cell-0-0")
        .unwrap_or_else(|| panic!("no row for {header}"));
    assert!(!column.is_empty() && !row.is_empty(), "{header}");
    point(column.center().x, row.center().y)
}

/// Each real row either navigates Main or opens a menu over an identified record.
#[test]
fn every_command_table_is_under_the_capture_listener() {
    run(
        concat!(
            module_path!(),
            "::every_command_table_is_under_the_capture_listener"
        ),
        true,
        |t| {
            t.backend.update(&mut t.cx, |b, cx| {
                *b.session.store_mut() = fixtures::core_store(11, 1, 44, 44, 0);
                for core in [1, 11] {
                    b.figures.borrow_mut().add(
                        core,
                        FIXED,
                        Figure::new(
                            FigureKind::HLine(HLine { price: 99. }),
                            DrawStyle::default(),
                            fixtures::EPOCH_MS as f64,
                        ),
                    );
                }
                cx.notify();
            });
            let own = t.window;
            let peer = t.peer.as_ref().unwrap().1;
            let mut view = visual(t, own);
            let mut other = visual(t, peer);
            let menu = |t: &Terminal, handle: WindowHandle<Root>| {
                handle
                    .read_with(&t.cx, |root, _| root.has_active_context_menu())
                    .unwrap()
            };
            for (panel, header, opens_menu) in [
                ("Orders", "orders-table:header-title:token", true),
                ("Assets", "assets-table:header-title:coin", true),
                ("Report", "report-table:header-title:coin", true),
                ("CoreStatus", "core-status-table:header-title:core", true),
                ("Coins", "coins-table:header-title:coin", false),
                ("Alerts", "alerts-table:header-title:coin", false),
            ] {
                if !opens_menu {
                    t.backend.update(&mut t.cx, |b, cx| {
                        assert!(b.open_on_main_if_authorized(
                            Some(PEER),
                            (11, CHART.into()),
                            false
                        ));
                        cx.notify();
                    });
                    t.settle();
                }
                mount(t, false, panel);
                mount(t, true, panel);
                edit(t, own, true);
                let at = cell(&mut view, header);
                inert(t, |_| pointer::gestures(&mut view, at, panel));
                assert!(!menu(t, own) && !menu(t, peer), "{panel}");
                let at = cell(&mut other, header);
                if opens_menu {
                    other.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
                    other.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
                    t.settle();
                    assert!(menu(t, peer), "peer {panel}");
                    edit(t, peer, true);
                    assert!(!menu(t, peer), "peer {panel}");
                    edit(t, peer, false);
                } else {
                    let target =
                        |t: &Terminal| t.backend.read_with(&t.cx, |b, _| b.main_chart_target(PEER));
                    assert_eq!(target(t), Some((11, CHART.into())), "before {panel}");
                    other.simulate_click(at, Modifiers::none());
                    t.settle();
                    assert_eq!(target(t), Some((11, FIXED.into())), "peer {panel}");
                }
                edit(t, own, false);
            }
        },
    );
}
