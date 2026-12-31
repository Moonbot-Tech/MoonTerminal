//! Pointer ordering and temporary reveals in configured chart strips.

use gpui::{Focusable as _, Modifiers, point, px, size};
use moon_core::config::{
    WorkspaceMode,
    presets::sections::bars::{BarId, BarsSection, controls},
};

use super::super::{MAIN, key};
use super::{FIRST, GROUP, Keys, Stand, anchors, install, other_row, with_cores};
use crate::{
    chart_tabs::{
        common::{CoinPopupHost as _, LayoutPopupHost as _},
        graphics_popup::GraphicsPopupHost as _,
        popup_slot::ChartPopup,
    },
    window::group_window::GROUP_WINDOW_MIN_W,
};

/// Keep several live controls below search. An overlapped result must receive the press even
/// where both the list and the underlying More popup have real hitboxes.
fn open_more(s: &mut Stand) {
    s.visual
        .simulate_resize(size(px(GROUP_WINDOW_MIN_W), px(1100.)));
    super::after_scales(
        s,
        20,
        &[
            "chart.coin_search",
            "chart.timeframes~eehh",
            "chart.timeframes~ffff",
            "chart.timeframes~gggg",
            "chart.timeframes~hhhh",
            "chart.timeframes~iiii",
            "chart.timeframes~jjjj",
        ],
    );
    assert!(s.visual.debug_bounds("coin-field").is_none());
    let more = s.visual.debug_bounds("chart-more").expect("More");
    s.visual.simulate_click(more.center(), Modifiers::none());
    s.draw();
    assert!(s.visual.debug_bounds("placed-controls").is_some());
}

/// More only needs outside-press protection while a nested editor owns input.
#[test]
fn an_outside_press_dismisses_idle_more() {
    with_cores(
        concat!(module_path!(), "::an_outside_press_dismisses_idle_more"),
        |app, backend| {
            let (mut s, _) = Stand::detached(app, backend, &[FIRST]);
            open_more(&mut s);
            let at = point(px(7.), px(1000.));
            assert!(
                !s.visual
                    .debug_bounds("placed-controls")
                    .unwrap()
                    .contains(&at)
            );
            s.visual.simulate_click(at, Modifiers::none());
            s.draw();
            assert!(
                s.visual.debug_bounds("placed-controls").is_none(),
                "idle More consumed the outside press"
            );
            s.close();
        },
    );
}

/// A real result hanging below the folded field must paint and receive input above More.
#[test]
fn a_folded_coin_list_receives_hits_over_the_remaining_controls() {
    with_cores(
        concat!(
            module_path!(),
            "::a_folded_coin_list_receives_hits_over_the_remaining_controls"
        ),
        |app, backend| {
            backend.update(app, |b, _| b.push_recent_coin(MAIN.0, MAIN.1));
            let (mut s, stack) = Stand::detached(app, backend, &[FIRST]);
            open_more(&mut s);
            let field = s.visual.debug_bounds("coin-field").expect("a folded field");
            s.visual.simulate_click(field.center(), Modifiers::none());
            s.draw();
            let menu = s
                .visual
                .debug_bounds("placed-controls")
                .expect("parent menu");
            let hit = s.visual.debug_bounds("coin-row").expect("recent coin");
            let at = point(hit.right() - px(6.), hit.center().y);
            assert!(
                hit.contains(&at) && menu.contains(&at),
                "overlap required {hit:?} vs {menu:?}"
            );
            s.visual.simulate_click(at, Modifiers::none());
            s.draw();
            assert!(
                stack.read_with(app, |stack, cx| stack
                    .chart_panels()
                    .any(|panel| panel.read(cx).active_target() == Some(key(MAIN)))),
                "the covered result did not reach the chart"
            );
            assert!(s.visual.debug_bounds("chart-coin-list").is_none());
            s.close();
        },
    );
}

/// A tool editor extends left of the folded list. A press on its colour label belongs to
/// the editor even there. Closing the editor first must make More dismissible again.
#[test]
fn the_folded_tool_editor_outlives_a_press_beyond_more() {
    with_cores(
        concat!(
            module_path!(),
            "::the_folded_tool_editor_outlives_a_press_beyond_more"
        ),
        |app, backend| {
            backend.update(app, |b, _| b.fig_draw_mode = true);
            let (mut s, _) = Stand::detached(app, backend.clone(), &[FIRST]);
            s.visual
                .simulate_resize(size(px(GROUP_WINDOW_MIN_W), px(1100.)));
            // A single gear behind More, alongside other controls narrower than its editor.
            install(
                &mut s,
                &[
                    "chart.coin_search",
                    "chart.coin_search~aaaa",
                    "chart.coin_search~bbbb",
                    "chart.coin_search~cccc",
                    "chart.coin_search~dddd",
                    "chart.coin_search~eeee",
                    "chart.coin_search~ffff",
                    "chart.coin_search~gggg",
                    "chart.coin_search~hhhh",
                    "chart.coin_search~iiii",
                    "chart.coin_search~jjjj",
                    "chart.coin_search~kkkk",
                    "chart.coin_search~llll",
                    "chart.coin_search~mmmm",
                    "chart.coin_search~nnnn",
                    "chart.fig_tools",
                ],
            );
            assert!(s.visual.debug_bounds("chart-style-gear").is_none());
            let more = s.visual.debug_bounds("chart-more").expect("More");
            s.visual.simulate_click(more.center(), Modifiers::none());
            s.draw();
            let menu = s.visual.debug_bounds("placed-controls").expect("open tail");
            let gear = s
                .visual
                .debug_bounds("chart-style-gear")
                .expect("folded gear");
            assert!(menu.contains(&gear.center()));
            s.visual.simulate_click(gear.center(), Modifiers::none());
            s.draw();
            let Keys::Detached(view) = &s.keys else {
                unreachable!()
            };
            let view = view.clone();
            assert!(view.read_with(app, |h, _| h.popup_shows(ChartPopup::FigStyle)));
            let width = s.visual.update(|_, cx| crate::design::font_w_px(cx, 232.));
            // Layout rounds the authored width to physical pixels before painting the frame.
            let painted_width = s.visual.update(|window, _| window.pixel_snap(width));
            let label = point(gear.right() - width + px(25.), gear.bottom() + px(22.));
            assert!(
                label.x > px(0.) && !menu.contains(&label),
                "{label:?} vs {menu:?}"
            );
            s.visual.simulate_click(label, Modifiers::none());
            s.draw();
            assert!(
                s.visual.debug_bounds("placed-controls").is_some(),
                "More dropped the tool editor on its own press"
            );
            assert!(view.read_with(app, |h, _| h.popup_shows(ChartPopup::FigStyle)));
            let panel = s
                .visual
                .debug_bounds("detached-fig-settings-popover:popup")
                .expect("tool editor");
            assert!(panel.contains(&label), "{label:?} outside {panel:?}");
            assert_eq!(panel.size.width, painted_width);
            let body = point(px(7.), px(1000.));
            assert!(!menu.contains(&body) && !panel.contains(&body));
            s.visual.simulate_click(body, Modifiers::none());
            s.draw();
            assert!(!view.read_with(app, |h, _| h.popup_shows(ChartPopup::FigStyle)));
            assert!(s.visual.debug_bounds("placed-controls").is_some());
            s.visual.simulate_click(body, Modifiers::none());
            s.draw();
            assert!(s.visual.debug_bounds("placed-controls").is_none());

            // Restore the untouched strip. The frame stays below the same gear at its
            // original outer width, and a second press on the gear closes it.
            backend.update(app, |b, cx| {
                assert!(b.install_bars(GROUP, b.workspace_mode(GROUP).into(), None, cx));
            });
            s.visual.simulate_resize(size(px(1900.), px(1100.)));
            s.draw();
            let native = s
                .visual
                .debug_bounds("chart-style-gear")
                .expect("native gear");
            s.visual.simulate_click(native.center(), Modifiers::none());
            s.draw();
            let frame = s
                .visual
                .debug_bounds("detached-fig-settings-popover:popup")
                .expect("native editor");
            assert_eq!(frame.size.width, painted_width);
            assert!(
                (frame.right() - native.right()).abs() <= px(1.),
                "{frame:?} vs {native:?}"
            );
            assert!(
                (px(0.)..=px(12.)).contains(&(frame.top() - native.bottom())),
                "{frame:?} vs {native:?}"
            );
            s.visual.simulate_click(native.center(), Modifiers::none());
            s.draw();
            assert!(!view.read_with(app, |h, _| h.popup_shows(ChartPopup::FigStyle)));
            s.close();
        },
    );
}

/// The suggestion list can close before its field blurs. The adjacent popover must not
/// remember that field as the previous focus and give the keyboard back to it on close.
#[test]
fn a_configured_neighbour_ends_a_search_before_taking_focus() {
    with_cores(
        concat!(
            module_path!(),
            "::a_configured_neighbour_ends_a_search_before_taking_focus"
        ),
        |app, backend| {
            let (mut s, _) = Stand::detached(app, backend, &[FIRST]);
            install(&mut s, &["chart.layout", "chart.coin_search"]);
            let field = s.visual.debug_bounds("coin-field").expect("market");
            s.visual.simulate_click(field.center(), Modifiers::none());
            s.draw();
            let Keys::Detached(view) = &s.keys else {
                unreachable!()
            };
            let view = view.clone();
            let focus = s.visual.update(|_, cx| {
                view.update(cx, |host, cx| {
                    assert!(host.popup_shows(ChartPopup::Coin));
                    host.close_chart_popup(ChartPopup::Coin, cx);
                    host.coin_field().read(cx).focus_handle(cx)
                })
            });
            s.draw();
            assert!(s.visual.update(|w, _| focus.is_focused(w)));
            let gear = s.visual.debug_bounds("chart.layout").expect("gear");
            for open in [true, false] {
                s.visual.simulate_click(gear.center(), Modifiers::none());
                s.draw();
                assert_eq!(
                    view.read_with(app, |host, _| host.popup_shows(ChartPopup::Layout)),
                    open
                );
            }
            assert!(
                !s.visual.update(|w, _| focus.is_focused(w)),
                "the neighbour restored market focus"
            );
            assert!(s.visual.debug_bounds("chart-coin-list").is_none());
            s.close();
        },
    );
}

/// All-cores history has a way back even when Lite omitted its usual button. Editing the
/// header can store a row snapshot without changing the chart's membership or geometry.
#[test]
fn active_history_can_be_switched_off_after_a_header_edit() {
    with_cores(
        concat!(
            module_path!(),
            "::active_history_can_be_switched_off_after_a_header_edit"
        ),
        |app, backend| {
            backend.update(app, |b, cx| {
                assert!(b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, cx));
                b.select_auto_workspace_core(GROUP, None, cx);
                b.set_auto_workspace_tab(GROUP, "ChartTabs");
                b.edit_lite(
                    GROUP,
                    |cfg| {
                        cfg.on = true;
                        cfg.set_shown("header.clock", false, true);
                        cfg.set_shown(controls::ALL_CORES, false, false);
                    },
                    cx,
                );
            });
            let (mut s, row) = other_row(app, backend.clone(), &[controls::ALL_CORES]);
            let active = |s: &mut Stand| s.tabs(|tabs, cx| tabs.graphics_cfg(cx).history_all_cores);
            if !active(&mut s) {
                let at = anchors(&s, &row)[0].center();
                s.visual.simulate_click(at, Modifiers::none());
                s.draw();
            }
            assert!(active(&mut s));
            let before = s
                .visual
                .debug_bounds("strip-all-cores")
                .expect("native escape");
            backend.update(app, |b, cx| {
                let original = b.bars(GROUP);
                let mut rows = serde_json::to_value(&original.effective.rows).unwrap();
                let header = rows["header"].as_array_mut().unwrap();
                header.remove(
                    header
                        .iter()
                        .position(|place| place["key"] == "header.clock")
                        .expect("clock"),
                );
                let edited: BarsSection = serde_json::from_value(rows).unwrap();
                let chart = edited.row(&BarId::Chart).unwrap();
                assert_eq!(chart, original.row(&BarId::Chart));
                assert!(!chart.iter().any(|item| item.key() == controls::ALL_CORES));
                assert!(b.install_bars(GROUP, b.workspace_mode(GROUP).into(), Some(edited), cx));
            });
            s.draw();
            assert_eq!(
                s.visual.debug_bounds("strip-all-cores"),
                Some(before),
                "lost the way back to single-core history"
            );
            // Reverse the registry order so the custom painter, not native Lite, owns the row.
            install(&mut s, &["chart.layout", "chart.labels"]);
            assert!(!backend.read_with(app, |b, _| b.bars(GROUP).is_native(&BarId::Chart)));
            assert!(s.visual.debug_bounds("strip-all-cores").is_none());
            let escape = s
                .visual
                .debug_bounds(controls::ALL_CORES)
                .expect("custom row needs a way back");
            s.visual.simulate_click(escape.center(), Modifiers::none());
            s.draw();
            assert!(!active(&mut s));
            assert!(s.visual.debug_bounds(controls::ALL_CORES).is_none());
            assert!(s.visual.debug_bounds("strip-all-cores").is_none());
            s.close();
        },
    );
}
