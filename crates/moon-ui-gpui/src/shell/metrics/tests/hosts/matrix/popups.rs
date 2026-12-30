//! Exercise the real child controls. Opening a popover alone says nothing about whether
//! its parent steals the next press or whether it still targets the right chart.

use super::*;
use moon_core::config::ChartTabKind;

/// Press the same measured child inside a row or inside its overflow menu.
fn press(t: &mut Terminal, v: &mut VisualTestContext, id: &'static str) {
    let at = bounds(v, id).center();
    v.simulate_mouse_move(at, None, Modifiers::none());
    v.simulate_click(at, Modifiers::none());
    t.settle();
}

/// Read through the live chart stacks, independently of popup and button state.
fn chart(t: &Terminal, key: &str) -> bool {
    t.backend.read_with(&t.cx, |b, cx| {
        let host = b.preset_charts[GROUP].named(CHART).expect("live chart");
        let chart = host.read(cx);
        let main = chart.preset_view(cx).main.expect("Main view");
        match key {
            "chart.candles" => main.candle_view.wicks_in_zone,
            "chart.graphics" => main.chart_graphics.last_price_line,
            "chart.history" => main.chart_graphics.show_real_trades,
            "chart.labels" => main.chart_labels.rows.first().unwrap().visible,
            "chart.auto_figures" => b.layout.auto_figures_of(ChartTabKind::Main.into()).enabled,
            "chart.volumes" => moon_chart::volume_bars::volume_band_on(
                main.chart_graphics.candle_volume_style,
                main.chart_graphics.candle_volume_sides,
            ),
            "chart.layout" => crate::chart_tabs::tests::active_axis_and_scale(chart, cx).0,
            FIGURES => b.tool_in_cycle(b.fig_tool),
            _ => panic!("register a toggle for {key}"),
        }
    })
}

/// Flip a setting whose effects can be observed through the intended owner.
fn toggle(t: &mut Terminal, v: &mut VisualTestContext, key: &str) -> bool {
    let id = match key {
        "chart.candles" => "chart-candles-wicks:box",
        "chart.graphics" => "chart-graphics-last-price-line:box",
        "chart.history" => "chart-history-real:box",
        "chart.labels" => "chart-label-eye:0",
        "chart.auto_figures" => "chart-auto-figures-enabled:box",
        "chart.volumes" => "chart-volumes-volumes-enabled:box",
        "chart.layout" => "chart-layout-time-axis:box",
        FIGURES => "figset-hotkey-cb:box",
        _ => panic!("register a press for {key}"),
    };
    let before = chart(t, key);
    press(t, v, id);
    chart(t, key) != before
}

/// Use the other core, edit the gear draft without submitting it, or change a stored field.
pub(super) fn change(t: &mut Terminal, v: &mut VisualTestContext, key: &str) -> bool {
    match key {
        CORE => {
            let active = |t: &Terminal| {
                t.backend
                    .read_with(&t.cx, |b, _| b.active_trade_core(GROUP))
            };
            assert_eq!(active(t), Some(1));
            // The two synthetic cores use separate venues. Their section labels take
            // the first and third menu rows and never change the selected account.
            press(t, v, "header-core-menu:item:2");
            assert_eq!(active(t), Some(1));
            assert!(v.debug_bounds("header-core-selector:popup").is_some());
            press(t, v, "header-core-menu:item:3");
            active(t) == Some(2)
        }
        GEAR => {
            let flag = |t: &mut Terminal| {
                t.with_shell(|s, _, _| {
                    s.core_settings_draft
                        .as_ref()
                        .expect("gear draft")
                        .general
                        .blacklist_on
                })
            };
            let before = flag(t);
            press(t, v, "core-bl:box");
            let changed = flag(t) != before;
            press(t, v, "core-settings-cancel");
            changed
                && t.with_shell(|s, _, _| !s.core_settings_open && s.core_settings_draft.is_none())
        }
        "header.ticker" => {
            // The seeded quote source has no connected search catalogue. Exercise the real
            // filter immediately above the list, including its keyboard capture, in each host.
            let list = bounds(v, "header-ticker-list");
            let field = point(list.center().x, list.top() - px(16.));
            assert!(bounds(v, "header-ticker-frame").contains(&field));
            v.simulate_click(field, Modifiers::none());
            t.settle();
            t.with_shell(|s, w, cx| {
                assert!(s.ticker_input.read(cx).value().is_empty());
                assert!(s.ticker_input.read(cx).focus_handle(cx).is_focused(w));
            });
            v.simulate_input("xa");
            t.settle();
            t.with_shell(|s, _, cx| {
                s.ticker_popup_open && s.ticker_input.read(cx).value().as_ref() == "xa"
            })
        }
        "header.quiet" => {
            let local = |t: &Terminal| {
                t.backend
                    .read_with(&t.cx, |b, _| b.quiet_cfg().use_local_time)
            };
            let before = local(t);
            press(t, v, "header-quiet-local-time:box");
            local(t) != before
        }
        STOP => {
            let stop = |t: &Terminal| {
                t.backend.read_with(&t.cx, |b, _| {
                    b.write_aligned_group_exit(GROUP).stop_loss_pct
                })
            };
            let expected = if stop(t) == -2. { -3. } else { -2. };
            press(t, v, "toolbar-sl-field");
            v.simulate_keystrokes("ctrl-a");
            v.simulate_input(&expected.to_string());
            v.simulate_keystrokes("enter");
            t.settle();
            stop(t) == expected
        }
        "chart.scale" => {
            let scale = |t: &Terminal| {
                t.backend.read_with(&t.cx, |b, cx| {
                    let host = b.preset_charts[GROUP].named(CHART).unwrap();
                    crate::chart_tabs::tests::active_axis_and_scale(host.read(cx), cx).1
                })
            };
            let (id, value) = if scale(t) == Some(0.5) {
                ("tabs-scale-dropdown:menu:item:2", 0.2)
            } else {
                ("tabs-scale-dropdown:menu:item:1", 0.5)
            };
            press(t, v, id);
            scale(t) == Some(value) && v.debug_bounds(id).is_none()
        }
        _ => toggle(t, v, key),
    }
}
