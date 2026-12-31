//! Cross-row regressions for native chart geometry and nested controls inside More.

use gpui::{Modifiers, px, size};
use moon_core::config::presets::sections::bars::{BarId, BarsSection};

use super::{FIRST, GROUP, Stand, with_cores};

/// Persist precisely the same chart placements while removing the header clock. Both painters
/// should keep the original dividers and hitboxes at full and minimum group width.
fn header_only(test: &str, detached: bool) {
    with_cores(test, move |app, backend| {
        let mut s = if detached {
            Stand::detached(app, backend.clone(), &[FIRST]).0
        } else {
            let mut s = Stand::group(app, backend.clone());
            s.register_group();
            s
        };
        let measure = |s: &mut Stand| {
            [1900., crate::window::group_window::GROUP_WINDOW_MIN_W].map(|width| {
                s.visual.simulate_resize(size(px(width), px(900.)));
                s.draw();
                let field = s
                    .visual
                    .debug_bounds("coin-field")
                    .expect("visible market field");
                (field, s.visual.debug_bounds("chart-more"))
            })
        };
        let before = measure(&mut s);
        backend.update(app, |b, cx| {
            let original = b.bars(GROUP);
            let mut stored = serde_json::to_value(&original.effective.rows).unwrap();
            let header = stored["header"].as_array_mut().unwrap();
            let clock = header
                .iter()
                .position(|item| item["key"] == "header.clock")
                .expect("clock");
            header.remove(clock);
            let edited: BarsSection = serde_json::from_value(stored).unwrap();
            assert_eq!(edited.row(&BarId::Chart), Some(original.row(&BarId::Chart)));
            assert!(b.install_bars(GROUP, b.workspace_mode(GROUP).into(), Some(edited), cx));
        });
        let after = measure(&mut s);
        assert_eq!(
            before, after,
            "a header-only edit changed the chart's layout"
        );
        s.close();
    });
}

/// A header-only edit must preserve the original docked chart's market field at both widths.
#[test]
fn docked_strip_ignores_a_header_only_edit() {
    header_only(
        concat!(module_path!(), "::docked_strip_ignores_a_header_only_edit"),
        false,
    );
}

/// A header-only edit must preserve the detached frame's independent title and grouping.
#[test]
fn detached_strip_ignores_a_header_only_edit() {
    header_only(
        concat!(
            module_path!(),
            "::detached_strip_ignores_a_header_only_edit"
        ),
        true,
    );
}

/// Layout opens in a higher, wider layer than More. A press outside the original menu must
/// reach the actual Apply button and dispatch the request to this detached chart's group.
#[test]
fn a_folded_layout_can_apply_outside_more() {
    with_cores(
        concat!(module_path!(), "::a_folded_layout_can_apply_outside_more"),
        |app, backend| {
            let (mut s, _) = Stand::detached(app, backend.clone(), &[FIRST]);
            s.visual.simulate_resize(size(
                px(crate::window::group_window::GROUP_WINDOW_MIN_W),
                px(1100.),
            ));
            super::after_scales(&mut s, 20, &["chart.layout"]);
            assert!(s.visual.debug_bounds("chart.layout").is_none());
            let more = s.visual.debug_bounds("chart-more").expect("More");
            s.visual.simulate_click(more.center(), Modifiers::none());
            s.draw();
            let menu = s.visual.debug_bounds("placed-controls").expect("open tail");
            let gear = super::PopupAnchor::painted(&mut s.visual)
                .into_iter()
                .find(|(key, _)| key.ends_with(":chart.layout"))
                .expect("last folded control")
                .1;
            assert!(menu.contains(&gear.center()));
            s.visual.simulate_click(gear.center(), Modifiers::none());
            s.draw();
            let start = s
                .visual
                .debug_bounds("detached-chart-layout-apply-all")
                .expect("targets button");
            s.visual.simulate_click(start.center(), Modifiers::none());
            s.draw();
            let apply = s
                .visual
                .debug_bounds("detached-chart-layout-apply-go")
                .expect("Apply");
            assert!(
                !menu.contains(&apply.center()),
                "press must exercise the outside of More"
            );
            assert!(backend.read_with(app, |b, _| b.chart_apply_all.is_empty()));
            s.visual.simulate_click(apply.center(), Modifiers::none());
            s.draw();
            backend.read_with(app, |b, _| {
                assert_eq!(b.chart_apply_all.len(), 1);
                assert_eq!(b.chart_apply_all[0].group, GROUP);
            });
            assert!(s.visual.debug_bounds("placed-controls").is_some());
            s.close();
        },
    );
}

/// Overview leaves selection empty while a pointed chart can still have a private size and
/// strategy. A settings destination does not replace either established display resolver.
#[test]
fn overview_keeps_both_readouts_on_the_pointed_market() {
    use crate::controls::toolbar::{effective_chart_display_core, effective_manual_strategy_core};
    use moon_core::config::WorkspaceMode;

    with_cores(
        concat!(
            module_path!(),
            "::overview_keeps_both_readouts_on_the_pointed_market"
        ),
        |app, backend| {
            backend.update(app, |b, cx| {
                assert!(b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, cx));
                b.select_auto_workspace_core(GROUP, None, cx);
                b.set_auto_workspace_tab(GROUP, "ChartTabs");
            });
            let (mut s, _row) = super::other_row(app, backend.clone(), &["chart.scale"]);
            s.add_tab(8, &[FIRST, super::SECOND]);
            for market in [super::SECOND, FIRST] {
                s.point_at(market);
                s.rest();
                s.visual.update(|window, cx| {
                    let b = backend.read(cx);
                    assert!(b.is_auto_overview_scope(GROUP));
                    let tab =
                        crate::chrome::controls::chart_target(b, GROUP, window.window_handle(), cx)
                            .expect("chart");
                    assert_eq!(tab.pane.expect("rest").market, super::super::key(market));
                    assert_eq!(
                        effective_chart_display_core(&backend, GROUP, cx),
                        Some(market.0)
                    );
                    assert_eq!(
                        effective_manual_strategy_core(&backend, GROUP, cx),
                        Some(market.0)
                    );
                });
            }
            s.close();
        },
    );
}
