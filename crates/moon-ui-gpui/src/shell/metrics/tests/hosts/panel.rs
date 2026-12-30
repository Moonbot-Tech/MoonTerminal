//! A panel may be a tab, a second copy, or a separate window. Only the group owns the account.

use super::*;
use crate::window::detached;
use controls::{GEAR, OWN_TRADE, SELLS, STRATEGY, TIMEFRAMES};
use moon_core::feed::ClientSettingsEdit as Edit;

pub(super) const COPY: &str = "Buttons~copy";

/// Put the panel behind another real tab on demand. No synthetic shell stands in for a panel.
fn tabbed(t: &mut Terminal) {
    seed(t);
    let mut dock = copies::row(&[CHART, PANEL]);
    let PresetNode::Split { children, .. } = &mut dock.center else {
        unreachable!()
    };
    children[1].0 = PresetNode::Tabs {
        panels: vec!["Orders".into(), PANEL.into()],
        active: Some(PANEL.into()),
    };
    let mut blocks = copies::charts(PresetMode::Manual);
    blocks.entries.retain(|name, _| name == CHART);
    copies::choose(t, PresetMode::Manual, &dock, blocks);
}

/// Each sequence has separate anchors but addresses the same chart, trade core and exit.
fn repeated(t: &mut Terminal) -> BarsSection {
    let mut rows = empty();
    let row = BarId::Panel(PANEL.into());
    for _ in 0..2 {
        let place = append(&mut rows, &row, SELLS);
        edit::apply(&mut rows, &BarOp::SetCount { place, count: 2 }, 0).unwrap();
        for key in [TP, GEAR, OWN_TRADE, TIMEFRAMES, "chart.layout"] {
            append(&mut rows, &row, key);
        }
    }
    edit::apply(
        &mut rows,
        &BarOp::DuplicatePanel {
            source: PANEL.into(),
            name: COPY.into(),
        },
        60,
    )
    .unwrap();
    t.backend.update(&mut t.cx, |b, _| {
        assert!(b.edit_group_exit(GROUP, Edit::SetFixedSellPct { slot: 2, pct: 3. }));
        b.edit_group_exit(GROUP, Edit::EngageMainTakeProfit);
    });
    install(t, &rows);
    rows
}

/// Measure exactly the requested copy. A second panel must have its own placement ids.
fn face(
    t: &Terminal,
    v: &mut VisualTestContext,
    rows: &BarsSection,
    panel: &str,
    key: &str,
    index: usize,
) -> Bounds<Pixels> {
    let row = BarId::Panel(panel.into());
    let item = rows
        .row(&row)
        .unwrap()
        .iter()
        .filter(|item| item.key() == key)
        .nth(index)
        .unwrap();
    painted(t, v, &row, item.place()).unwrap_or_else(|| panic!("missing {panel} {key} {index}"))
}

/// The last segment is S2 on both copies and the daily candle on the full timeframe picker.
fn last(rect: Bounds<Pixels>) -> Point<Pixels> {
    point(rect.right() - px(12.), rect.center().y)
}

/// Inspect the actual generation used for the next order, not a local fallback.
fn exit(t: &Terminal) -> (Option<usize>, [f64; 6]) {
    t.backend.read_with(&t.cx, |b, _| {
        let exit = b.write_aligned_group_exit(GROUP);
        (exit.fixed_sell_slot, exit.fixed_sell_pcts)
    })
}

/// Covering the dock tab must terminate the mounted copy without moving the editor to
/// its twin, committing unfinished text or reopening the popup when the tab returns.
#[test]
fn repeated_controls_in_a_tab_release_the_pressed_copy_on_cover() {
    run(
        concat!(
            module_path!(),
            "::repeated_controls_in_a_tab_release_the_pressed_copy_on_cover"
        ),
        |t, v| {
            let _locale = crate::test_locale::force("en");
            tabbed(t);
            let rows = repeated(t);
            let trigger =
                |t: &Terminal, v: &mut VisualTestContext, key, i| face(t, v, &rows, PANEL, key, i);
            let one = trigger(t, v, SELLS, 0);
            let two = trigger(t, v, SELLS, 1);
            assert!(!one.contains(&two.center()));
            double_click(t, v, last(two));
            let old = exit(t);
            assert_eq!(old.0, Some(2));
            let focus = t.with_shell(|s, w, cx| {
                let editing = &s.sell_edit.as_ref().expect("S2").1;
                let panel = rows.row(&BarId::Panel(PANEL.into())).unwrap();
                let copy = panel
                    .iter()
                    .filter(|item| item.key() == SELLS)
                    .nth(1)
                    .unwrap();
                assert_eq!(editing.place.as_ref().unwrap().id(), copy.place());
                let focus = s.sell_input.read(cx).focus_handle(cx);
                assert!(focus.is_focused(w));
                focus
            });
            v.simulate_input("37");
            t.settle();
            assert!(t.activate_panel("Orders"));
            t.with_shell(|s, w, _| assert!(s.sell_edit.is_none() && !focus.is_focused(w)));
            assert_eq!(exit(t), old);
            assert!(t.activate_panel(PANEL));
            let at = last(trigger(t, v, SELLS, 0));
            step(v, at);
            t.settle();
            let mut expected = old;
            expected.1[1] = 3.5;
            assert_eq!(exit(t), expected);

            assert_eq!(timeframe(t), 5);
            let day = last(trigger(t, v, TIMEFRAMES, 1));
            v.simulate_click(day, Modifiers::none());
            t.settle();
            assert_eq!(timeframe(t), 1440);
            for (key, popup) in [
                (GEAR, "core-gear-popover:popup"),
                (TP, "toolbar-tp-popover:popup"),
                ("chart.layout", "chart-layout-popover:popup"),
            ] {
                let at = trigger(t, v, key, 1);
                v.simulate_click(at.center(), Modifiers::none());
                t.settle();
                assert!(v.debug_bounds(popup).is_some(), "{key} did not open");
                assert!(t.activate_panel("Orders"));
                assert!(v.debug_bounds(popup).is_none());
                assert!(t.activate_panel(PANEL));
                assert!(v.debug_bounds(popup).is_none(), "{key} reopened");
            }
        },
    );
}

/// A command on a detached panel keeps the owner's slot and follows the owner's edit lock.
#[test]
fn a_detached_own_sell_button_in_more_uses_the_original_group_and_lock() {
    use moon_core::config::KeySlot;
    run(
        concat!(
            module_path!(),
            "::a_detached_own_sell_button_in_more_uses_the_original_group_and_lock"
        ),
        |t, main| {
            let _locale = crate::test_locale::force("en");
            tabbed(t);
            let id = super::own::insert(t, KeySlot::SellPreset(4));
            let mut rows = empty();
            let original = BarId::Panel(PANEL.into());
            let sell = append(&mut rows, &original, SELLS);
            edit::apply(
                &mut rows,
                &BarOp::SetCount {
                    place: sell,
                    count: 3,
                },
                0,
            )
            .unwrap();
            place(&mut rows, Source::Button(id), original, 1);
            edit::apply(
                &mut rows,
                &BarOp::DuplicatePanel {
                    source: PANEL.into(),
                    name: COPY.into(),
                },
                52,
            )
            .unwrap();
            let row = BarId::Panel(COPY.into());
            let key = rows.row(&row).unwrap().last().unwrap().place().clone();
            let other = rows.row(&BarId::Panel(PANEL.into())).unwrap()[1]
                .place()
                .clone();
            edit::apply(&mut rows, &BarOp::Remove(other), 0).unwrap();
            install(t, &rows);
            t.backend
                .update(&mut t.cx, crate::panels::instance::own::slots::republish);
            let mut v = spawn(t);
            v.simulate_resize(size(px(115.), px(670.)));
            v.run_until_parked();
            v.simulate_frame();
            let open = |t: &Terminal, v: &mut VisualTestContext| {
                if painted(t, v, &row, &key).is_none() {
                    let trigger = bounds(v, "button-panel-more");
                    v.simulate_click(trigger.center(), Modifiers::none());
                    v.run_until_parked();
                    v.simulate_frame();
                }
                painted(t, v, &row, &key)
                    .expect("detached own button in More")
                    .center()
            };
            let at = open(t, &mut v);
            let before = exit(t);
            lock(t, main, true);
            v.simulate_click(at, Modifiers::none());
            v.run_until_parked();
            assert_eq!(exit(t), before);
            lock(t, main, false);
            v.update(|w, _| w.activate_window());
            v.simulate_frame();
            let at = open(t, &mut v);
            v.simulate_click(at, Modifiers::none());
            v.run_until_parked();
            t.backend.update(&mut t.cx, |b, _| {
                b.bound_bar_selection(GROUP);
            });
            assert_eq!(exit(t), (Some(5), before.1));
            v.update(|w, _| w.remove_window());
        },
    );
}

/// A detached suffix must use the detached window's coordinates but the owning group.
#[test]
fn detached_more_routes_the_folded_live_button_to_its_owner() {
    run(
        concat!(
            module_path!(),
            "::detached_more_routes_the_folded_live_button_to_its_owner"
        ),
        |t, main| {
            let _locale = crate::test_locale::force("en");
            tabbed(t);
            let mut rows = empty();
            let original = BarId::Panel(PANEL.into());
            append(&mut rows, &original, SELLS);
            append(&mut rows, &original, "toolbar.live");
            edit::apply(
                &mut rows,
                &BarOp::DuplicatePanel {
                    source: PANEL.into(),
                    name: COPY.into(),
                },
                60,
            )
            .unwrap();
            let row = BarId::Panel(COPY.into());
            let live = rows.row(&row).unwrap().last().unwrap().place();
            install(t, &rows);
            let mut v = spawn(t);
            v.simulate_resize(size(px(115.), px(540.)));
            v.run_until_parked();
            v.simulate_frame();
            assert!(painted(t, &mut v, &row, live).is_none());
            let at = bounds(&mut v, "button-panel-more").center();
            v.simulate_click(at, Modifiers::none());
            v.run_until_parked();
            v.simulate_frame();
            let at = painted(t, &mut v, &row, live)
                .expect("detached Live in More")
                .center();
            assert!(painted(t, main, &row, live).is_none());
            let before = t.backend.read_with(&t.cx, |b, _| b.follow);
            v.simulate_click(at, Modifiers::none());
            v.run_until_parked();
            v.simulate_frame();
            assert_ne!(before, t.backend.read_with(&t.cx, |b, _| b.follow));
            v.update(|w, _| w.remove_window());
        },
    );
}

/// Create the actual detached host with its own Root and focus tree.
pub(super) fn spawn(t: &mut Terminal) -> VisualTestContext {
    let mut spec = detached::DetachedSpec::new(GROUP.into(), COPY.into());
    let handle =
        t.cx.update(|app| detached::spawn(app, &t.backend, &mut spec, None, None).unwrap());
    let mut v = VisualTestContext::from_window(handle.into(), &t.cx);
    v.simulate_resize(size(px(1400.), px(720.)));
    v.update(|w, _| w.activate_window());
    v.run_until_parked();
    v.simulate_frame();
    v
}

/// Hover long enough to show the actual MoonUI tooltip view. An idle overlay with no body
/// is not evidence that the disabled action told the user where to edit it.
pub(super) fn assert_tip(t: &mut Terminal, v: &mut VisualTestContext, at: Point<Pixels>) {
    v.simulate_mouse_move(point(px(10.), px(600.)), None, Modifiers::none());
    v.simulate_frame();
    v.run_until_parked();
    v.update(|_, cx| {
        cx.set_view_render_tracking(true);
        cx.take_view_render_counts();
    });
    v.simulate_mouse_move(at, None, Modifiers::none());
    v.simulate_frame();
    t.cx.run_until_parked();
    t.cx.executor()
        .advance_clock(std::time::Duration::from_millis(850));
    t.cx.run_until_parked();
    v.simulate_frame();
    v.update(|_, cx| {
        let draws = cx.take_view_render_counts();
        cx.set_view_render_tracking(false);
        assert!(
            draws.iter().any(|(name, n)| {
                (name.ends_with("::tooltip::Tooltip") || name.ends_with("::common::TooltipFace"))
                    && *n > 0
            }),
            "no tooltip at {at:?}: {draws:?}"
        );
    });
}

/// The clock and manual strategy picker own their menus. Only the strategy settings and
/// assignment menu require the group's shell. A successful pick must change core 2 alone.
#[test]
fn detached_local_menus_work_and_shell_owned_strategy_actions_explain_the_refusal() {
    run(
        concat!(
            module_path!(),
            "::detached_local_menus_work_and_shell_owned_strategy_actions_explain_the_refusal"
        ),
        |t, main| {
            let _locale = crate::test_locale::force("en");
            tabbed(t);
            let mut rows = empty();
            for key in ["header.clock", STRATEGY] {
                append(&mut rows, &BarId::Panel(PANEL.into()), key);
            }
            edit::apply(
                &mut rows,
                &BarOp::DuplicatePanel {
                    source: PANEL.into(),
                    name: COPY.into(),
                },
                60,
            )
            .unwrap();
            t.backend.update(&mut t.cx, |b, _| {
                b.set_active_trade_core(GROUP, 2);
                b.set_manual_strat(1, false, 0);
                b.set_manual_strat(2, false, 0);
                b.set_strat_slot_show(2, 0, false);
                b.layout.header_clock_zone = Some("Australia/Eucla".into());
            });
            install(t, &rows);
            let mut v = spawn(t);
            let trigger =
                |t: &Terminal, v: &mut VisualTestContext, key| face(t, v, &rows, COPY, key, 0);
            let clock = trigger(t, &mut v, "header.clock");
            v.simulate_click(clock.center(), Modifiers::none());
            v.simulate_frame();
            let utc = bounds(&mut v, "header-clock-menu:item:1").center();
            v.simulate_mouse_move(utc, None, Modifiers::none());
            v.simulate_click(utc, Modifiers::none());
            t.settle();
            v.simulate_frame();
            t.backend
                .read_with(&t.cx, |b, _| assert_eq!(b.header_clock_zone(), Some("UTC")));
            let switch = trigger(t, &mut v, STRATEGY);
            v.simulate_click(switch.center(), Modifiers::none());
            t.settle();
            v.simulate_frame();
            t.backend.read_with(&t.cx, |b, _| {
                assert_eq!(b.scoped_trade_core(GROUP), Some(2));
                assert_eq!(b.manual_strat_state(2), (true, 0));
            });
            let row = trigger(t, &mut v, STRATEGY);
            let gear = bounds(&mut v, "detached-ms-settings").center();
            assert!(row.contains(&gear), "{row:?} {gear:?}");
            assert_tip(t, &mut v, gear);
            bounds(&mut v, "value-tooltip:Edit this value in the group window.");
            v.simulate_click(gear, Modifiers::none());
            v.simulate_frame();
            assert!(v.debug_bounds("ms-slots-popover:popup").is_none());
            let pill = last(trigger(t, &mut v, STRATEGY));
            v.simulate_click(pill, Modifiers::none());
            v.simulate_frame();
            let option = bounds(&mut v, "header-ms-menu:item:0");
            assert!(main.debug_bounds("header-ms-selector:popup").is_none());
            v.simulate_click(option.center(), Modifiers::none());
            t.settle();
            v.simulate_frame();
            t.backend.update(&mut t.cx, |b, cx| {
                assert_eq!(b.manual_strat_state(1), (false, 0));
                assert_eq!(b.manual_strat_state(2), (true, 1));
                b.set_strat_slot_strategy(2, 0, fixtures::strategy_row(0).name);
                b.set_strat_slot_show(2, 0, true);
                b.set_manual_strat(2, true, 0);
                cx.notify();
            });
            t.settle();
            v.simulate_frame();
            let at = bounds(&mut v, "ms-btn-wrap-0").center();
            assert_tip(t, &mut v, at);
            bounds(&mut v, "value-tooltip:Edit this value in the group window.");
            v.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
            v.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
            v.simulate_frame();
            assert!(v.debug_bounds("ms-slot-menu-0:popup").is_none());
            t.with_shell(|s, _, _| assert!(!s.strat_slots_open && s.strat_slot_menu.is_none()));
            v.simulate_click(at, Modifiers::none());
            t.settle();
            t.backend.read_with(&t.cx, |b, _| {
                assert_eq!(b.manual_strat_state(1), (false, 0));
                assert_eq!(b.manual_strat_state(2), (true, 1));
            });
            v.update(|w, _| w.remove_window());
        },
    );
}

/// Even a detached panel with two strips retains the real owner's selection, wheel steps,
/// toggle and chart. The editor lock is also the owner's and covers both copies.
#[test]
fn detached_controls_keep_the_owning_account_chart_and_edit_lock() {
    run(
        concat!(
            module_path!(),
            "::detached_controls_keep_the_owning_account_chart_and_edit_lock"
        ),
        |t, main| {
            let _locale = crate::test_locale::force("en");
            tabbed(t);
            let rows = repeated(t);
            let mut v = spawn(t);
            let trigger =
                |t: &Terminal, v: &mut VisualTestContext, key, i| face(t, v, &rows, COPY, key, i);
            let before = exit(t);
            let at = last(trigger(t, &mut v, SELLS, 1));
            double_click(t, &mut v, at);
            v.simulate_frame();
            assert_eq!(exit(t), (Some(2), before.1));
            let slot = last(trigger(t, &mut v, SELLS, 0));
            step(&mut v, slot);
            t.settle();
            v.simulate_frame();
            let mut expected = (Some(2), before.1);
            expected.1[1] = 3.5;
            assert_eq!(exit(t), expected);
            for (key, popup) in [
                (GEAR, "core-gear-popover:popup"),
                (TP, "toolbar-tp-popover:popup"),
            ] {
                let at = trigger(t, &mut v, key, 1);
                assert_tip(t, &mut v, at.center());
                if key == TP {
                    bounds(&mut v, "value-tooltip:Edit this value in the group window.");
                }
                v.simulate_click(at.center(), Modifiers::none());
                t.settle();
                v.simulate_frame();
                assert!(v.debug_bounds(popup).is_none() && main.debug_bounds(popup).is_none());
            }
            t.with_shell(|s, _, _| {
                assert!(
                    !s.core_settings_open && s.sell_edit.is_none() && s.open_metric_popup.is_none()
                );
            });
            let owner = |t: &Terminal| t.backend.read_with(&t.cx, |b, _| b.size_owner(GROUP));
            let original = owner(t);
            for i in [1, 0] {
                let toggle = trigger(t, &mut v, OWN_TRADE, i);
                v.simulate_click(toggle.center(), Modifiers::none());
                t.settle();
                v.simulate_frame();
                assert_eq!(owner(t) == original, i == 0);
            }
            let day = last(trigger(t, &mut v, TIMEFRAMES, 1));
            v.simulate_click(day, Modifiers::none());
            t.settle();
            v.simulate_frame();
            assert_eq!(timeframe(t), 1440);
            let layout = trigger(t, &mut v, "chart.layout", 1);
            v.simulate_click(layout.center(), Modifiers::none());
            t.settle();
            v.simulate_frame();
            assert!(v.debug_bounds("chart-layout-popover:popup").is_some());
            assert!(main.debug_bounds("chart-layout-popover:popup").is_none());
            lock(t, main, true);
            v.simulate_frame();
            assert!(v.debug_bounds("chart-layout-popover:popup").is_none());
            let current = exit(t);
            let slot = last(trigger(t, &mut v, SELLS, 1));
            step(&mut v, slot);
            let toggle = trigger(t, &mut v, OWN_TRADE, 0);
            v.simulate_click(toggle.center(), Modifiers::none());
            let frame = trigger(t, &mut v, TIMEFRAMES, 0);
            let minute = point(frame.left() + px(8.), frame.center().y);
            v.simulate_click(minute, Modifiers::none());
            t.settle();
            assert_eq!(owner(t), original);
            assert_eq!(exit(t), current);
            assert_eq!(timeframe(t), 1440);
            lock(t, main, false);
            v.simulate_frame();
            let frame = trigger(t, &mut v, TIMEFRAMES, 0);
            v.simulate_click(
                point(frame.left() + px(8.), frame.center().y),
                Modifiers::none(),
            );
            t.settle();
            assert_eq!(timeframe(t), 1);
            v.update(|w, _| w.remove_window());
        },
    );
}

/// The first line has room for a gear and More, but no second line below it.
#[test]
fn a_one_line_panel_reserves_more_before_wrapping_off_screen() {
    run(
        concat!(
            module_path!(),
            "::a_one_line_panel_reserves_more_before_wrapping_off_screen"
        ),
        |t, _| {
            let _locale = crate::test_locale::force("en");
            tabbed(t);
            let mut rows = empty();
            let row = BarId::Panel(COPY.into());
            edit::apply(
                &mut rows,
                &BarOp::CreatePanel {
                    name: COPY.into(),
                    source: None,
                },
                12,
            )
            .unwrap();
            let ids: Vec<_> = (0..6).map(|_| append(&mut rows, &row, GEAR)).collect();
            install(t, &rows);
            let mut v = spawn(t);
            v.simulate_resize(size(px(110.), px(80.)));
            v.run_until_parked();
            v.simulate_frame();
            let first = painted(t, &mut v, &row, &ids[0]).expect("first gear");
            let more = bounds(&mut v, "button-panel-more");
            assert!(first.right() <= more.left() && more.right() <= px(110.));
            assert!(first.center().y >= more.top() && first.center().y <= more.bottom());
            assert!(painted(t, &mut v, &row, &ids[5]).is_none());
            v.simulate_resize(size(px(110.), px(470.)));
            v.run_until_parked();
            v.simulate_frame();
            assert!(v.debug_bounds("button-panel-more").is_none());
            let last = painted(t, &mut v, &row, &ids[5]).expect("wrapped gear");
            assert!(last.top() >= first.bottom());
            v.update(|w, _| w.remove_window());
        },
    );
}

/// Wrapping a six-cell sell strip in More must preserve slot numbers for clicks and the wheel.
#[test]
fn a_narrow_detached_menu_reaches_the_last_real_sell_slot() {
    run(
        concat!(
            module_path!(),
            "::a_narrow_detached_menu_reaches_the_last_real_sell_slot"
        ),
        |t, _| {
            let _locale = crate::test_locale::force("en");
            tabbed(t);
            let mut rows = empty();
            let row = BarId::Panel(COPY.into());
            edit::apply(
                &mut rows,
                &BarOp::CreatePanel {
                    name: COPY.into(),
                    source: Some(Source::Add(SELLS)),
                },
                19,
            )
            .unwrap();
            let sell = rows.row(&row).unwrap()[0].place().clone();
            t.backend.update(&mut t.cx, |b, _| {
                b.edit_group_exit(GROUP, Edit::SetFixedSellPct { slot: 6, pct: 4. });
                b.edit_group_exit(GROUP, Edit::EngageMainTakeProfit);
            });
            install(t, &rows);
            let mut v = spawn(t);
            v.simulate_resize(size(px(115.), px(510.)));
            v.run_until_parked();
            v.simulate_frame();
            let more = bounds(&mut v, "button-panel-more");
            v.simulate_click(more.center(), Modifiers::none());
            v.run_until_parked();
            v.simulate_frame();
            let strip = painted(t, &mut v, &row, &sell).expect("six sells in More");
            assert!(
                strip.left() >= px(0.) && strip.right() <= px(115.),
                "{strip:?}"
            );
            let line = bounds(&mut v, "panel-sell-end-6");
            assert!(
                line.top() > strip.top() && line.right() <= px(115.) && line.bottom() <= px(510.),
                "{line:?} {strip:?}"
            );
            let before = exit(t);
            assert_eq!(before.0, None);
            v.simulate_click(last(line), Modifiers::none());
            v.run_until_parked();
            v.simulate_frame();
            assert_eq!(exit(t), (Some(6), before.1));
            let at = last(bounds(&mut v, "panel-sell-end-6"));
            step(&mut v, at);
            v.run_until_parked();
            v.simulate_frame();
            let mut expected = before.1;
            expected[5] += 0.5;
            assert_eq!(exit(t), (Some(6), expected));
            let at = last(bounds(&mut v, "panel-sell-end-6"));
            v.simulate_click(at, Modifiers::none());
            v.run_until_parked();
            assert_eq!(exit(t), (None, expected));
            v.update(|w, _| w.remove_window());
        },
    );
}
