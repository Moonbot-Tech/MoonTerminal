//! Compare the actual MoonUI size items before and after each row contraction.

use super::*;
use crate::backend::bars::TradeSlots;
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
        let widths = std::array::from_fn::<_, 6, _>(|slot| {
            expected_size(app, &labels, slot, 0).resolved_width()
        });
        let widest = widths.iter().copied().fold(0., f32::max);
        // A wide, refused B6 must not push a fixed sell off the row. Enabling only
        // B5 should reserve its own width even when B1 is selected.
        let mut slots = TradeSlots {
            sizes: [true, true, true, false, false, false],
            ..TradeSlots::ALL
        };
        let narrow = full.for_size(3, SizeFocus::new(0, None, slots));
        assert_eq!(narrow.replacement_width, 0.);
        assert_eq!(narrow.total_width(), widths[..3].iter().sum::<f32>());
        slots.first_size_button = Some(4);
        slots.sizes[4] = true;
        for selected in [0, 4] {
            let extended = full.for_size(3, SizeFocus::new(selected, None, slots));
            assert_eq!(extended.replacement_width, (widths[4] - widths[2]).max(0.));
            assert_eq!(
                extended.total_width(),
                widths[0] + widths[1] + widths[2].max(widths[4])
            );
        }
        // Force a four-pixel shortfall at the last launcher fold. Neither the edge
        // nor the sell strip may move when a different key supplies the last label.
        let tight = |selected, width| {
            let cells = full.for_size(3, SizeFocus::new(selected, None, TradeSlots::ALL));
            super::super::row_fit(
                app,
                width,
                &cells,
                &narrow,
                &Captions::measure(app, [100.; 4], "MAX"),
                super::super::caption_width(app, "100"),
                FULL_ROW,
                super::super::RowBudget {
                    rule_gap: 0.,
                    inner_gap: 0.,
                    hide: TailHide::none(),
                    size_n: 3,
                    sell_n: 3,
                },
            )
        };
        let width = tight(0, 0.).launchers.width - 4.;
        let expected = design::ui_px(app, design::HEADER_PAD_X) - px(2.);
        for selected in 0..6 {
            let row = tight(selected, width);
            assert!(!row.launchers.pinned);
            assert_eq!(row.inset, expected);
            assert_eq!(row.launchers.width, width);
            for count in 1..=6 {
                for editing in [None, Some(0), Some(4), Some(5)] {
                    let cells =
                        full.for_size(count, SizeFocus::new(selected, editing, TradeSlots::ALL));
                    let last = count - 1;
                    let tail = editing
                        .filter(|&index| index >= last)
                        .unwrap_or(selected.max(last));
                    let mut expected = (0..last)
                        .map(|slot| expected_size(app, &labels, slot, selected))
                        .collect::<Vec<_>>();
                    let reserved = widths[last..].iter().copied().fold(0., f32::max);
                    expected.push(expected_size(app, &labels, tail, selected).width(reserved));
                    let items = cells.size_items(selected, true, true).collect::<Vec<_>>();
                    // MoonSegmentItem deliberately keeps its text and tooltip private.
                    assert_eq!(format!("{items:?}"), format!("{expected:?}"));
                    assert_eq!(
                        cells.total_width(),
                        expected.iter().map(|i| i.resolved_width()).sum::<f32>()
                    );
                }
            }
            let focus = SizeFocus::new(selected, None, TradeSlots::ALL);
            let floor = super::super::minimum_width(app, labels.clone(), focus, FULL_ROW);
            let resolve = |width| {
                resolve_row(
                    app,
                    width,
                    labels.clone(),
                    size_labels(amounts),
                    6,
                    true,
                    6,
                    focus,
                    &Captions::measure(
                        app,
                        ["A", "B", "C", "D"].map(|label| launcher_label_width(app, label)),
                        "MAX",
                    ),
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
                format!(
                    "{:?}",
                    expected_size(app, &labels, selected, selected).width(widest)
                )
            );
            assert!(resolve(floor - 1.).fit.launchers.pinned);
        }
    });
}
