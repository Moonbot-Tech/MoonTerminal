//! Compare the actual MoonUI size items before and after each row contraction.

use super::*;
use crate::controls::strips::{FittedCells, SizeFocus, size_labels};
use moon_ui::{MoonSegmentDensity, MoonSegmentItem};

/// Build the expected MoonUI item from the raw slot, independently of the strip's mapping.
fn expected_size(app: &App, labels: &[String; 6], slot: usize, selected: usize) -> MoonSegmentItem {
    MoonSegmentItem::new("", labels[slot].clone())
        .density(MoonSegmentDensity::Compact)
        .fit_width(app, 34., 104.)
        .selected(slot == selected)
        .tooltip(t!("toolbar.size_hint", n = slot + 1, unit = "USDT eq.").to_string())
}

/// Hiding another optional size must never lose the active amount or renumber the remaining cells.
#[gpui::test]
fn preset_look_size_contractions_keep_the_selected_amount(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    let _locale = crate::test_locale::force("en");
    cx.update(|app| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.),
            app,
        );
        let amounts = [15., 200., 950., 4000., 50000., 1200000.];
        let labels = size_labels(amounts);
        let full = FittedCells::fit_density(app, labels.clone(), 6, MoonSegmentDensity::Compact);
        for selected in 0..6 {
            for count in 1..=6 {
                for editing in [None, Some(0), Some(4), Some(5)] {
                    let cells = full.for_size(count, SizeFocus::selected(selected, editing));
                    let start = (0..=6 - count)
                        .filter(|&start| {
                            editing.is_none_or(|slot| (start..start + count).contains(&slot))
                        })
                        .min_by_key(|&start| {
                            selected.abs_diff(selected.clamp(start, start + count - 1))
                        })
                        .unwrap();
                    let expected: Vec<_> = (start..start + count)
                        .map(|slot| expected_size(app, &labels, slot, selected))
                        .collect();
                    let items = cells.size_items(selected, true, true).collect::<Vec<_>>();
                    // MoonSegmentItem deliberately keeps its text and tooltip private.
                    assert_eq!(format!("{items:?}"), format!("{expected:?}"));
                    assert_eq!(
                        cells.total_width(),
                        expected.iter().map(|i| i.resolved_width()).sum::<f32>()
                    );
                }
            }
            let floor = super::super::minimum_width(app, labels.clone(), selected, FULL_ROW);
            let resolve = |width| {
                resolve_row(
                    app,
                    width,
                    labels.clone(),
                    size_labels(amounts),
                    6,
                    true,
                    6,
                    SizeFocus::selected(selected, None),
                    LauncherLabels {
                        screener: "A",
                        analytics: "B",
                        strategies: "C",
                        settings: "D",
                    },
                    "MAX",
                    "100",
                    FULL_ROW,
                )
            };
            let last = resolve(floor);
            assert!(!last.fit.launchers.pinned);
            assert!(last.draws_sl() && last.draws_sl_toggle());
            assert_eq!(last.size.count(), 1);
            assert_eq!(
                format!(
                    "{:?}",
                    last.size.size_items(selected, true, true).next().unwrap()
                ),
                format!("{:?}", expected_size(app, &labels, selected, selected))
            );
            assert!(resolve(floor - 1.).fit.launchers.pinned);
        }
    });
}
