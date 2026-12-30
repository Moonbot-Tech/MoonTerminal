//! A visible strip and a tradeable pane are independent destinations.

use super::{
    ControlHost, FIRST, GROUP, SECOND, Stand, Tab, anchors, install, other_row, with_cores,
};
use crate::chrome::controls::{Facts, draw, facts};
use gpui::{Modifiers, point, px, size};
use moon_core::config::{
    ChartBucket,
    presets::sections::bars::{BarId, controls},
};
use moon_ui::MoonPalette;

/// An empty Main must be usable without an initial market or a second search field in its strip.
#[test]
fn empty_main_offers_the_first_market_in_a_borrowed_field() {
    with_cores(
        concat!(
            module_path!(),
            "::empty_main_offers_the_first_market_in_a_borrowed_field"
        ),
        |app, backend| {
            let (mut s, row) = other_row(app, backend, &["chart.coin_search"]);
            install(&mut s, &[]);
            assert!(s.active_chart().is_none());
            let fields = anchors(&s, &row);
            assert_eq!(
                fields.len(),
                1,
                "the only way to open the first market disappeared"
            );
            s.visual
                .simulate_click(fields[0].center(), Modifiers::none());
            s.draw();
            let popup = s
                .visual
                .debug_bounds("chart-coin-list")
                .expect("market search");
            assert!((popup.right() - fields[0].right()).abs() < px(3.));
            s.close();
        },
    );
}

/// Disabled previews keep the geometry of the real control but cannot open even an uncontrolled menu.
#[test]
fn covered_strip_keeps_every_button_inert_at_its_original_width() {
    const BUTTONS: &[&str] = &[
        "chart.coin_search",
        "chart.scale",
        "chart.layout",
        "chart.timeframes",
        "chart.fig_tools",
    ];
    with_cores(
        concat!(
            module_path!(),
            "::covered_strip_keeps_every_button_inert_at_its_original_width"
        ),
        |app, backend| {
            let (mut s, row) = other_row(app, backend.clone(), BUTTONS);
            s.visual.simulate_resize(size(px(2600.), px(900.)));
            let stack = s.add_tab(4, &[FIRST]);
            let before = anchors(&s, &row);
            assert_eq!(before.len(), BUTTONS.len());
            let candles = stack.read_with(app, |chart, _| chart.candle_view());
            backend.update(app, |b, _| b.fig_draw_mode = true);
            s.visual.update(|window, cx| {
                let view = s.backend.read(cx).preset_charts[GROUP].upgrade().unwrap();
                view.update(cx, |t, cx| moon_ui::Panel::set_active(t, false, window, cx));
            });
            s.draw();
            assert!(s.active_chart().is_none());
            let after = anchors(&s, &row);
            assert_eq!(
                after.len(),
                before.len(),
                "covered controls must not leave holes"
            );
            for (i, (live, disabled)) in before.iter().zip(after).enumerate() {
                assert!(
                    (live.left() - disabled.left()).abs() <= px(1.)
                        && (live.right() - disabled.right()).abs() <= px(1.),
                    "{} moved from {live:?} to {disabled:?}",
                    BUTTONS[i]
                );
                let click = match i {
                    3 => point(disabled.right() - px(8.), disabled.center().y),
                    4 => point(disabled.left() + px(8.), disabled.center().y),
                    _ => disabled.center(),
                };
                s.visual.simulate_click(click, Modifiers::none());
                s.draw();
                for id in [
                    "chart-coin-list",
                    "tabs-scale-dropdown:menu:item:1",
                    "chart-layout-popover:popup",
                ] {
                    assert!(s.visual.debug_bounds(id).is_none(), "{id} opened");
                }
            }
            assert_eq!(
                candles,
                stack.read_with(app, |chart, _| chart.candle_view())
            );
            assert!(
                backend.read_with(app, |b, _| b.fig_draw_mode),
                "preview changed the drawing tool"
            );
            s.close();
        },
    );
}

/// Read through the cache boundary used by a visiting chart control in a header.
fn snapshot(s: &mut Stand, key: &str) -> Option<Facts> {
    s.visual.update(|w, cx| {
        let host = ControlHost {
            window: w.window_handle(),
            group: GROUP,
            row: &BarId::Header,
            host: "header",
            place: key,
            count: None,
            tab: None,
        };
        facts(key, &host, &s.backend, cx)
    })
}

/// A list revision alone cannot observe changes to the drawing tool, scale or current timeframe.
#[test]
fn foreign_chart_facts_follow_the_visible_tab_and_its_values() {
    with_cores(
        concat!(
            module_path!(),
            "::foreign_chart_facts_follow_the_visible_tab_and_its_values"
        ),
        |app, backend| {
            let (mut s, row) = other_row(
                app,
                backend.clone(),
                &[controls::TIMEFRAMES, "chart.scale", "chart.layout"],
            );
            let main = snapshot(&mut s, "chart.layout").expect("idle Main can replay");
            s.add_tab(3, &[FIRST, SECOND]);
            let tab = snapshot(&mut s, "chart.layout").expect("tiled settings can replay");
            assert!(main != tab, "identical icons must not retain an old stack");
            let fields = anchors(&s, &row);
            let tf = snapshot(&mut s, controls::TIMEFRAMES).expect("timeframe");
            let scale = snapshot(&mut s, "chart.scale").expect("scale");
            let tools = snapshot(&mut s, controls::FIGURES).expect("tools");
            assert!(snapshot(&mut s, controls::TIMEFRAMES).as_ref() == Some(&tf));
            s.visual.simulate_click(
                point(fields[0].right() - px(8.), fields[0].center().y),
                Modifiers::none(),
            );
            s.draw();
            assert!(tf != snapshot(&mut s, controls::TIMEFRAMES).unwrap());
            assert!(scale == snapshot(&mut s, "chart.scale").unwrap());
            s.visual
                .simulate_click(fields[1].center(), Modifiers::none());
            s.draw();
            let item = s
                .visual
                .debug_bounds("tabs-scale-dropdown:menu:item:2")
                .expect("20%");
            s.visual.simulate_click(item.center(), Modifiers::none());
            s.draw();
            assert!(scale != snapshot(&mut s, "chart.scale").unwrap());
            backend.update(app, |b, _| b.fig_draw_mode = !b.fig_draw_mode);
            assert!(tools != snapshot(&mut s, controls::FIGURES).unwrap());
            s.visual
                .simulate_click(fields[2].center(), Modifiers::none());
            s.draw();
            assert!(
                s.visual
                    .debug_bounds("chart-layout-popover:popup")
                    .is_some()
            );
            assert!(
                snapshot(&mut s, "chart.layout").is_none(),
                "an editor must keep drawing"
            );
            s.close();
        },
    );
}

/// A narrow strip should first compact its tools, leaving room for the next settings button.
#[test]
fn tools_expose_all_three_widths_and_fit_a_saved_row() {
    with_cores(
        concat!(
            module_path!(),
            "::tools_expose_all_three_widths_and_fit_a_saved_row"
        ),
        |app, backend| {
            let mut s = Stand::group(app, backend);
            s.register_group();
            let widths = s.visual.update(|w, cx| {
                let host = ControlHost {
                    window: w.window_handle(),
                    group: GROUP,
                    row: &BarId::Header,
                    host: "header",
                    place: controls::FIGURES,
                    count: None,
                    tab: None,
                };
                let face = draw(
                    controls::FIGURES,
                    host,
                    &s.backend,
                    None,
                    MoonPalette::active(cx),
                    cx,
                )
                .expect("tools");
                std::iter::once(face.width)
                    .chain(face.folded.iter().map(|(width, _)| *width))
                    .collect::<Vec<_>>()
            });
            assert_eq!(widths.len(), 3, "buttons, picker and mark");
            assert!(widths.windows(2).all(|pair| pair[0] > pair[1]));
            // A real dock cannot shrink past the group minimum. Place enough timeframes
            // ahead of the tools to need even the mark before folding the last gear.
            install(
                &mut s,
                &[
                    controls::TIMEFRAMES,
                    "chart.timeframes~abcd",
                    "chart.timeframes~bcde",
                    controls::FIGURES,
                    "chart.layout",
                ],
            );
            let mut seen = [false; 3];
            let minimum = crate::window::group_window::GROUP_WINDOW_MIN_W as usize;
            for width in (minimum..=2100).step_by(32) {
                s.visual.simulate_resize(size(px(width as f32), px(900.)));
                s.draw();
                let Some(tools) = s.visual.debug_bounds(controls::FIGURES) else {
                    continue;
                };
                let Some(gear) = s.visual.debug_bounds("chart.layout") else {
                    continue;
                };
                assert!(tools.right() <= gear.left());
                let form = widths
                    .iter()
                    .position(|&w| (tools.size.width - px(w)).abs() <= px(1.))
                    .unwrap_or_else(|| panic!("unexpected width {tools:?}, {widths:?}"));
                seen[form] = true;
                if seen.iter().all(|&x| x) {
                    break;
                }
            }
            assert_eq!(seen, [true; 3], "not all forms reached the saved strip");
            s.close();
        },
    );
}

/// The tool itself is global, but a pending selection from a vanished trigger cannot arm it.
#[test]
fn a_folded_tool_pick_expires_with_its_stack() {
    with_cores(
        concat!(
            module_path!(),
            "::a_folded_tool_pick_expires_with_its_stack"
        ),
        |app, backend| {
            let (mut s, row) = other_row(app, backend.clone(), &[controls::FIGURES]);
            s.add_tab(6, &[FIRST]);
            s.add_tab(7, &[SECOND]);
            row.update(app, |r, cx| {
                r.compact = true;
                cx.notify();
            });
            backend.update(app, |b, _| b.fig_draw_mode = true);
            s.draw();
            let tools = anchors(&s, &row)[0];
            let open = |s: &mut Stand| {
                s.visual.simulate_click(
                    point(tools.left() + px(12.), tools.center().y),
                    Modifiers::none(),
                );
                s.draw();
                s.visual
                    .debug_bounds("fig-tool:menu:item:0")
                    .expect("cursor")
                    .center()
            };
            let cursor = open(&mut s);
            s.visual.simulate_click(cursor, Modifiers::none());
            s.draw();
            assert!(
                !backend.read_with(app, |b, _| b.fig_draw_mode),
                "a live choice must work"
            );
            backend.update(app, |b, _| b.fig_draw_mode = true);
            let cursor = open(&mut s);
            // Change the tab between the down and up events. Changing it before mouse-down
            // lets GPUI retire the dispatch tree first and never exercises the pick callback.
            s.visual
                .simulate_mouse_down(cursor, gpui::MouseButton::Left, Modifiers::none());
            s.visual.update(|_, cx| {
                let view = backend.read(cx).preset_charts[GROUP].upgrade().unwrap();
                view.update(cx, |t, _| t.active = Tab::Add(6, ChartBucket::Shared));
            });
            s.visual
                .simulate_mouse_up(cursor, gpui::MouseButton::Left, Modifiers::none());
            s.draw();
            assert!(
                backend.read_with(app, |b, _| b.fig_draw_mode),
                "a stale menu changed the tool"
            );
            assert!(s.visual.debug_bounds("fig-tool:menu:item:0").is_none());
            s.show(Tab::Add(6, ChartBucket::Shared));
            open(&mut s);
            s.show(Tab::Add(7, ChartBucket::Shared));
            assert!(
                s.visual.debug_bounds("fig-tool:menu:item:0").is_none(),
                "a menu survived its tab"
            );
            s.close();
        },
    );
}

/// Ask the dispatcher through a foreign row. Overview's history switch belongs to the strip,
/// while single-account controls must stay suppressed even after the list has been moved.
#[test]
fn overview_keeps_only_the_shared_history_switch_over_empty_main() {
    use crate::chart_tabs::graphics_popup::GraphicsPopupHost as _;
    use moon_core::config::WorkspaceMode;

    const KEYS: &[&str] = &[
        controls::MARKET,
        controls::TRADE_MODE,
        controls::GEAR,
        controls::BALANCE,
        controls::STRATEGY,
        controls::ALL_CORES,
    ];
    with_cores(
        concat!(
            module_path!(),
            "::overview_keeps_only_the_shared_history_switch_over_empty_main"
        ),
        |app, backend| {
            backend.update(app, |b, cx| {
                assert!(b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, cx));
                b.select_auto_workspace_core(GROUP, None, cx);
                // Overview restores Report by default, covering the chart until it is selected.
                b.set_auto_workspace_tab(GROUP, "ChartTabs");
            });
            let (mut s, row) = other_row(app, backend.clone(), KEYS);
            assert!(backend.read_with(app, |b, _| b.is_auto_overview_scope(GROUP)));
            assert!(s.active_chart().is_none());
            s.visual.update(|w, cx| {
                let target = crate::chrome::controls::chart_target(
                    backend.read(cx),
                    GROUP,
                    w.window_handle(),
                    cx,
                )
                .expect("visible Overview strip");
                assert_eq!(target.tab, (0, ChartBucket::Shared));
                assert!(target.pane.is_none());
            });
            let shown = anchors(&s, &row);
            assert_eq!(shown.len(), 1, "exactly one control may draw");
            row.read_with(app, |r, _| {
                assert!(r.painted[0].key.ends_with(controls::ALL_CORES))
            });
            let old = s.tabs(|tabs, cx| tabs.graphics_cfg(cx).history_all_cores);
            let cached = snapshot(&mut s, controls::ALL_CORES).expect("idle switch");
            s.visual
                .simulate_click(shown[0].center(), Modifiers::none());
            s.draw();
            assert_ne!(
                old,
                s.tabs(|tabs, cx| tabs.graphics_cfg(cx).history_all_cores)
            );
            assert!(snapshot(&mut s, controls::ALL_CORES).is_some_and(|new| new != cached));
            s.close();
        },
    );
}
