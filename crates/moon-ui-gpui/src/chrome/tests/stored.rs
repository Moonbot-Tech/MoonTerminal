//! The painter is the oracle for stored visibility. Exercise the same probes as the legacy frames.

use gpui::VisualTestContext;
use moon_core::config::{
    LiteCfg, WorkspaceMode,
    presets::{PresetMode, sections::bars},
};

use super::record;
use crate::{
    Backend,
    chrome::lite::{LiteControl, LiteSection, LiteView},
    hotkeys::HotkeyAction,
    shell::presets::tests::terminal::Terminal,
    test_support::fixtures,
};

const GROUP: &str = "UNIT_01";

/// Keep every cell on screen so width-dependent omission cannot mask a bad slot count.
fn wide() -> Terminal {
    let mut cx = Terminal::app();
    let backend = cx.update(|app| fixtures::backend_with_cores(1, app));
    backend.update(&mut cx, |b, _| {
        b.layout
            .workspace_mode_by_group
            .insert(GROUP.into(), WorkspaceMode::Classic);
        b.presets.group_mut(GROUP);
        b.presets_writable = true;
    });
    Terminal::open(cx, backend, GROUP, [2560., 900.], None)
}

/// Compute the oracle directly from raw choices. Neither the old row projection nor its
/// replacement may supply the expected count or decide which key the test should consume.
#[test]
fn every_count_matches_the_painted_strip_and_the_live_shortcut_policy() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::every_count_matches_the_painted_strip_and_the_live_shortcut_policy"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut t = wide();
                let mut visual = VisualTestContext::from_window(t.window.into(), &t.cx);
                for sizes in 1_usize..=6 {
                    for sells in 0_usize..=6 {
                        let strategy = sizes.is_multiple_of(2);
                        let tools = sells.is_multiple_of(2);
                        let visible = |key: &str| match key {
                            "header.manual_strategy" | "header.clock" => strategy,
                            "chart.fig_tools" | "toolbar.take_profit" => tools,
                            _ => false,
                        };
                        for (full, stored) in [(true, false), (false, false), (false, true)] {
                            let expected = if full { (6, 6) } else { (sizes, sells) };
                            t.backend.update(&mut t.cx, |b, cx| {
                                // An explicit choice must defeat a dormant Full-mode fallback.
                                b.edit_lite(
                                    GROUP,
                                    |cfg| {
                                        *cfg = LiteCfg {
                                            on: !full && !stored,
                                            size_buttons: sizes,
                                            sell_buttons: sells,
                                            ..LiteCfg::default()
                                        };
                                        for control in LiteControl::ALL {
                                            cfg.controls.insert(
                                                control.key().into(),
                                                visible(control.key()),
                                            );
                                        }
                                    },
                                    cx,
                                );
                                let rows = stored.then(|| bars::derive(&visible, sizes, sells));
                                b.install_bars(GROUP, PresetMode::Manual, rows, cx);
                                let view = LiteView::resolve(b, GROUP, t.window.into(), cx);
                                for control in LiteControl::ALL {
                                    let shown = match control {
                                        LiteControl::WorkspaceMode | LiteControl::SizeButtons => {
                                            true
                                        }
                                        LiteControl::SellButtons => expected.1 != 0,
                                        _ => full || visible(control.key()),
                                    };
                                    assert_eq!(
                                        view.shows(control),
                                        shown,
                                        "{control:?} full={full} stored={stored}"
                                    );
                                }
                                for silent in [true, false] {
                                    b.layout.lite_silence_by_group.insert(GROUP.into(), silent);
                                    let muted = |key| Backend::hotkey_silenced(b, GROUP, key);
                                    for slot in 0..6 {
                                        assert_eq!(
                                            muted(HotkeyAction::OrderSize(slot)),
                                            silent && slot >= expected.0
                                        );
                                        assert_eq!(
                                            muted(HotkeyAction::SellPreset(slot)),
                                            silent && slot >= expected.1
                                        );
                                        assert_eq!(
                                            muted(HotkeyAction::ManualStrategy(slot)),
                                            silent && !full && !strategy
                                        );
                                    }
                                    assert_eq!(
                                        muted(HotkeyAction::SwitchFigure),
                                        silent && !full && !tools
                                    );
                                    assert_eq!(
                                        muted(HotkeyAction::SellsToRect),
                                        silent && !full && !tools
                                    );
                                    assert!(!muted(HotkeyAction::CancelBuy));
                                }
                            });
                            let painted = record::capture(&mut visual);
                            let row = &painted.rows[&LiteSection::Toolbar];
                            assert_eq!(
                                (row.sizes, row.sells),
                                expected,
                                "full={full} stored={stored}"
                            );
                            assert_eq!(
                                row.controls
                                    .iter()
                                    .any(|(key, _)| *key == "toolbar.take_profit"),
                                full || tools
                            );
                        }
                    }
                }
            });
        },
    );
}

/// A hidden header control and changes to both counts must reach the mounted toolbar.
#[test]
fn stored_rows_reach_the_real_painted_controls() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::stored_rows_reach_the_real_painted_controls"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut t = wide();
                let mut visual = VisualTestContext::from_window(t.window.into(), &t.cx);
                for (clock, sizes, sells) in [(true, 2, 0), (false, 4, 3)] {
                    t.backend.update(&mut t.cx, |b, cx| {
                        let rows = bars::derive(&|k| k == "header.clock" && clock, sizes, sells);
                        b.install_bars(GROUP, PresetMode::Manual, Some(rows), cx);
                    });
                    t.settle();
                    let painted = record::capture(&mut visual);
                    let header = &painted.rows[&LiteSection::Header].controls;
                    assert_eq!(header.iter().any(|(key, _)| *key == "header.clock"), clock);
                    assert!(header.iter().all(|(key, _)| *key != "header.quiet"));
                    let row = &painted.rows[&LiteSection::Toolbar];
                    assert_eq!((row.sizes, row.sells), (sizes, sells));
                    assert!(
                        row.controls
                            .iter()
                            .all(|(key, _)| *key != "toolbar.take_profit")
                    );
                }
            });
        },
    );
}
