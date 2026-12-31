//! Compare the core projection with the independent registry and the live shortcut policy.

use moon_core::config::presets::{
    PresetMode, Sections,
    sections::{
        bars::{self, BarId, RowState, controls},
        lite::LiteSectionPayload,
    },
};
use moon_core::config::{LiteCfg, WindowLayout, lite};
use moon_core::figures::FigureTool;

use crate::Backend;
use crate::chrome::lite::{LiteControl, LiteSection, LiteView};
use crate::hotkeys::HotkeyAction;
use crate::presets::builtin::BUILTINS;

const GROUP: &str = "UNIT_01";

/// A new control must acquire its default from the UI, never an independent core list.
fn registered(key: &str) -> LiteControl {
    LiteControl::ALL
        .into_iter()
        .find(|c| c.key() == key)
        .unwrap_or_else(|| panic!("missing registry control {key}"))
}

/// Expand the same pre-fit Lite view that the original renderer sees.
pub(super) fn project(view: &LiteView) -> bars::BarsSection {
    bars::derive(
        &|key| view.shows(registered(key)),
        view.size_buttons(),
        view.sell_buttons(),
    )
}

/// Compare placement order before responsive folding and the slots the keyboard can still reach.
fn compare(layout: &WindowLayout, mode: PresetMode, sections: &Sections) {
    let choice = layout.lite_for(GROUP);
    let view = LiteView::for_group(layout, GROUP);
    let bars = bars::effective(sections, mode, choice, &|key| {
        registered(key).lite_default()
    })
    .expect("legacy layout");
    assert!(!bars.stored);
    assert_eq!(bars.rows, project(&view));
    for (section, row) in [
        (LiteSection::Header, BarId::Header),
        (LiteSection::Toolbar, BarId::Trading),
        (LiteSection::ChartStrip, BarId::Chart),
        (LiteSection::Panels, BarId::Detects),
    ] {
        let expected: Vec<_> = LiteControl::ALL
            .into_iter()
            .filter(|&c| c.section() == section && view.shows(c))
            .map(LiteControl::key)
            .collect();
        let actual: Vec<_> = bars
            .rows
            .row(&row)
            .unwrap()
            .iter()
            .filter(|item| item.shown())
            .map(|item| item.key())
            .filter(|key| LiteControl::ALL.iter().any(|c| c.key() == *key))
            .collect();
        assert_eq!(actual, expected, "{row:?} {choice:?}");
    }
    let chart = bars.rows.row(&BarId::Chart).unwrap();
    assert_eq!(
        chart
            .first()
            .is_some_and(|item| item.key() == controls::TIMEFRAMES),
        view.shows(LiteControl::ChartCandles)
    );
    let shown = |_: &BarId| RowState::Shown;
    let chart_off = |row: &BarId| {
        if *row == BarId::Chart {
            RowState::Off
        } else {
            RowState::Shown
        }
    };
    let hosts: [&dyn Fn(&BarId) -> RowState; 2] = [&shown, &chart_off];
    for state in hosts {
        assert_eq!(
            bars::bounds(&bars, state),
            lite::lite_limits(choice).unwrap_or((6, 6))
        );
    }
    let check = |action, key, slot| {
        for state in hosts {
            assert_eq!(
                bars::hotkey_silenced(&bars, layout.lite_silences(GROUP), key, slot, state),
                Backend::layout_hotkey_silenced(layout, GROUP, action),
                "{action:?} {choice:?}"
            );
        }
    };
    for i in 0..6 {
        check(HotkeyAction::OrderSize(i), controls::SIZES, i);
        check(HotkeyAction::SellPreset(i), controls::SELLS, i);
        check(HotkeyAction::ManualStrategy(i), controls::STRATEGY, i);
    }
    for action in [
        HotkeyAction::SwitchFigure,
        HotkeyAction::SellsToRect,
        HotkeyAction::FigTool(FigureTool::HLine),
    ] {
        check(action, controls::FIGURES, 0);
    }
    check(HotkeyAction::CancelBuy, "unrelated", 0);
}

/// Missing overrides in a shipped file must pick up the same newcomer defaults as the toolbar.
#[test]
fn every_shipped_preset_projects_the_live_registry() {
    assert!(!BUILTINS.is_empty());
    for preset in BUILTINS.iter() {
        let value = preset.sections.get("lite").expect("shipped controls");
        let lite: LiteSectionPayload = serde_json::from_value(value.clone()).expect("Lite section");
        let mut layout = WindowLayout::default();
        layout.lite_by_group.insert(GROUP.into(), lite.cfg);
        layout
            .lite_silence_by_group
            .insert(GROUP.into(), lite.silence_hidden_hotkeys);
        compare(&layout, preset.mode, &preset.sections);
    }
}

/// Cover all counts, both policy flags and every hidden shortcut combination with varied neighbours.
#[test]
fn every_legacy_slot_limit_and_hotkey_policy_survives_derivation() {
    let mut seed = 173_u64;
    let mut layout = WindowLayout::default();
    let sections = Sections::new();
    for on in [false, true] {
        for silence in [false, true] {
            layout.lite_silence_by_group.insert(GROUP.into(), silence);
            for size_buttons in 1..=6 {
                for sell_buttons in 0..=6 {
                    for mask in 0..4 {
                        let mut cfg = LiteCfg {
                            on,
                            size_buttons,
                            sell_buttons,
                            ..LiteCfg::default()
                        };
                        for control in LiteControl::ALL {
                            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                            let shown = match control {
                                LiteControl::ManualStrategy => mask & 1 != 0,
                                LiteControl::ChartFigTools => mask & 2 != 0,
                                _ => seed >> 63 != 0,
                            };
                            cfg.controls.insert(control.key().into(), shown);
                        }
                        layout.lite_by_group.clear();
                        layout.lite = Some(cfg.clone());
                        compare(&layout, PresetMode::Manual, &sections);
                        layout.lite.as_mut().unwrap().on = !on;
                        layout.lite_by_group.insert(GROUP.into(), cfg);
                        compare(&layout, PresetMode::Auto, &sections);
                    }
                }
            }
        }
    }
}
