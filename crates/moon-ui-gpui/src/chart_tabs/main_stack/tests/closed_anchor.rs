//! Main ends a comparison with its lead chart by the same rule as the other tabs.

use crate::backend::ChartHistoryScope;
use crate::chart_tabs::tests::host::with_tabs;
use crate::persistence::chart_persist::StackOrientation;
use crate::test_support::fixtures::in_own_data_dir;

/// Main's stack is emptied from three sides: the chart's own ×, Escape, and Shift+Escape. Each
/// must take the lock, the shared scale and the books-only mode along.
#[test]
fn main_ends_the_comparison_with_its_lead_chart() {
    in_own_data_dir(
        concat!(
            module_path!(),
            "::main_ends_the_comparison_with_its_lead_chart"
        ),
        || {
            for way in ["the chart's own close", "Escape", "Shift+Escape"] {
                with_tabs(Vec::new(), move |tabs, visual| {
                    let main = visual.update(|_, cx| tabs.read(cx).main.clone());
                    visual.update(|_, cx| {
                        main.update(cx, |m, c| {
                            m.set_orientation(Some(StackOrientation::Horizontal), c);
                            for core in [2, 1] {
                                m.open_or_focus(
                                    core,
                                    "XALPHAUSDT".into(),
                                    ChartHistoryScope::Default,
                                    c,
                                );
                            }
                            m.compare_anchor = Some((1, "XALPHAUSDT".into()));
                            m.compare_orderbook_only = true;
                            m.sync_compare(c);
                            let window = m
                                .charts
                                .iter()
                                .find(|e| e.core == 1)
                                .unwrap()
                                .panel
                                .read(c)
                                .y_window();
                            assert!(window.is_some());
                            let other = m.charts.iter().find(|e| e.core == 2).unwrap();
                            assert_eq!(other.panel.read(c).comparison_window(), window);
                            match way {
                                "Escape" => assert!(m.close_active(c)),
                                "Shift+Escape" => assert!(m.close_all(c)),
                                _ => {
                                    let lead = m.active.expect("the lead was opened last");
                                    let panel = m.charts[lead].panel.clone();
                                    panel.update(c, |p, c| p.close_all_panes(c));
                                }
                            }
                        });
                    });
                    visual.run_until_parked();
                    visual.update(|_, cx| {
                        let m = main.read(cx);
                        assert_eq!(m.compare_anchor, None, "{way}");
                        assert!(!m.compare_orderbook_only, "{way}");
                        for panel in m.chart_panels() {
                            assert!(!panel.read(cx).follows_comparison(), "{way}");
                        }
                        let left = (way != "Shift+Escape").then(|| (2, "XALPHAUSDT".to_string()));
                        assert_eq!(m.active_target(cx), left, "{way}");
                    });
                });
            }
        },
    );
}
