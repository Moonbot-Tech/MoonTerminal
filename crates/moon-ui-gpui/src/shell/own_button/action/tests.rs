//! Button coverage against dispatch, window ownership and native state.

use super::{Description, Reach, Route, Toggle};
use crate::hotkeys;
use moon_core::config::presets::actions::{ButtonAction, WindowAction};
use moon_core::config::{HotkeysConfig, KeySlot, Language};

/// The picker has a narrower vocabulary than the key editor. Keep an independent decision
/// about each slot, including every excluded command, its reach and the observable state.
fn expected(slot: KeySlot) -> Option<(Reach, Option<Toggle>)> {
    use KeySlot as K;
    Some(match slot {
        K::ManualStrategy(_)
        | K::ReportProblem
        | K::DrawHline
        | K::DrawHorizontalRay
        | K::DrawSegment
        | K::DrawTriangle
        | K::DrawChannel
        | K::ToggleLive
        | K::CenterChart
        | K::SuperZoomIn
        | K::SuperZoomOut
        | K::FigDelete
        | K::FigAlert
        | K::FigUndo
        | K::ImmuneAll
        | K::ImmuneClear => return None,
        K::OrderSize(i) => (Reach::Group, Some(Toggle::Size(i))),
        K::SellPreset(i) => (Reach::Group, Some(Toggle::Sell(i))),
        K::SellsToRect => (Reach::Terminal, Some(Toggle::SellsToRect)),
        K::PanicSell => (Reach::Coin, Some(Toggle::Panic)),
        K::CancelAllBuys => (Reach::Core, None),
        K::CancelAllBuysAllCores => (Reach::AllCores, None),
        K::CancelBuy
        | K::PanicSellOne
        | K::JoinSells
        | K::NewLong
        | K::NewShort
        | K::SplitOrder
        | K::SplitOrderX
        | K::ShiftBuyUp
        | K::ShiftBuyDown
        | K::ShiftSellUp
        | K::ShiftSellDown => (Reach::Coin, None),
        K::SwitchCharts
        | K::PreviousChartTab
        | K::NextChartTab
        | K::ScalePlus
        | K::ScaleMinus
        | K::ChartShot => (Reach::Chart, None),
        K::SwitchFigure => (Reach::Terminal, Some(Toggle::Drawing)),
    })
}

/// The dispatcher is the independent inventory. A new action needs an explicit decision here.
#[test]
fn every_dispatch_action_has_a_localized_button_or_an_explicit_exclusion() {
    let keys = HotkeysConfig {
        split_parts: 7,
        ..Default::default()
    };
    let allowed: Vec<_> = ButtonAction::all().collect();
    for language in Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        for slot in hotkeys::slots_in_dispatch_order() {
            let action = ButtonAction::Key(slot);
            let resolved = hotkeys::action_of(slot, &keys);
            let expected = expected(slot);
            assert_eq!(allowed.contains(&action), expected.is_some(), "{slot:?}");
            let description = Description::read(action, "UNIT_01", &keys);
            assert_eq!(
                description.as_ref().map(|d| (d.reach, d.toggle)),
                expected,
                "{slot:?}"
            );
            if let Some(info) = description {
                assert_eq!(info.route, Route::Key(resolved));
                assert_resolved(&info.name);
            }
        }
        for window in WindowAction::ALL {
            let info = Description::read(ButtonAction::Window(window), "UNIT_01", &keys).unwrap();
            let grouped = matches!(window, WindowAction::Strategies | WindowAction::Analytics);
            assert_eq!(
                info.reach,
                if grouped {
                    Reach::Group
                } else {
                    Reach::Terminal
                }
            );
            assert_eq!(
                info.route,
                Route::Window {
                    window,
                    owner: grouped.then(|| "UNIT_01".into())
                }
            );
            assert_eq!(info.toggle, None);
            assert_resolved(&info.name);
        }
        let describe = |slot| Description::read(ButtonAction::Key(slot), "UNIT_01", &keys).unwrap();
        let fixed = describe(KeySlot::SplitOrder);
        let variable = describe(KeySlot::SplitOrderX);
        assert!(fixed.name.contains('3'));
        assert!(variable.name.ends_with("(7)"));
        assert_ne!(fixed.name, variable.name);
        assert_eq!(describe(KeySlot::CancelAllBuys).reach, Reach::Core);
        assert_eq!(
            describe(KeySlot::CancelAllBuysAllCores).reach,
            Reach::AllCores
        );
        assert_eq!(describe(KeySlot::SellsToRect).reach, Reach::Terminal);
        assert_eq!(describe(KeySlot::PanicSellOne).toggle, None);
        let panic = describe(KeySlot::PanicSell);
        assert_ne!(panic.name, panic.command_name(true));
        assert_resolved(&panic.command_name(true));
    }
}

/// The hotkey editor's full description is too long for a button. A short localized
/// name must retain both the slot family and its one-based number in all eight locales.
#[test]
fn all_twelve_slot_labels_are_distinct_and_fit_the_preferred_face() {
    use crate::{design, test_support::fixtures};
    fixtures::on_visual_stack(|| {
        let app = fixtures::visual_app();
        let keys = HotkeysConfig::default();
        for language in Language::ALL {
            let _locale = crate::test_locale::force(language.code());
            let mut labels = std::collections::HashSet::new();
            for index in 0..6 {
                for (slot, family) in [
                    (KeySlot::OrderSize(index), 'B'),
                    (KeySlot::SellPreset(index), 'S'),
                ] {
                    let name = Description::read(ButtonAction::Key(slot), "UNIT_01", &keys)
                        .unwrap()
                        .name;
                    assert!(name.contains(&format!("{family}{}", index + 1)), "{name}");
                    let width =
                        app.update(|cx| design::ui_text_width_zoomed(cx, &name, 13., 600., false));
                    assert!(width < 136., "{language:?}: {name} {width}");
                    assert!(labels.insert(name));
                }
            }
        }
    });
}

/// A missing translation can echo a key or leave an interpolation marker on the button.
fn assert_resolved(s: &str) {
    assert!(!s.trim().is_empty());
    assert!(
        !["hotkeys.", "shell.", "toolbar.", "chart_labels.", "%{"]
            .iter()
            .any(|marker| s.contains(marker)),
        "{s}"
    );
}

/// Size, sell, zone and panic indicators read existing state without dispatching a key.
#[test]
fn toggles_read_the_existing_backend_without_sending_a_command() {
    crate::test_support::fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::toggles_read_the_existing_backend_without_sending_a_command"
        ),
        1,
        |backend, cx| {
            backend.update(cx, |b, _| {
                let read = |b: &crate::Backend, slot| {
                    let info =
                        Description::read(ButtonAction::Key(slot), "UNIT_01", &b.config.hotkeys)
                            .unwrap();
                    info.toggle
                        .unwrap()
                        .pressed(b, "UNIT_01", Some((1, "XALPHAUSDT")))
                };
                b.set_order_size_sel("UNIT_01", 3);
                assert_eq!(read(b, KeySlot::OrderSize(3)), Some(true));
                assert_eq!(read(b, KeySlot::OrderSize(2)), Some(false));
                assert!(b.edit_group_exit(
                    "UNIT_01",
                    moon_core::feed::ClientSettingsEdit::SelectFixedSellSlot(3)
                ));
                assert_eq!(read(b, KeySlot::SellPreset(2)), Some(true));
                assert_eq!(read(b, KeySlot::SellPreset(3)), Some(false));
                assert_eq!(read(b, KeySlot::SellsToRect), Some(false));
                b.toggle_sells_zone_arm();
                assert_eq!(read(b, KeySlot::SellsToRect), Some(true));
                assert_eq!(read(b, KeySlot::PanicSell), Some(false));
                assert_eq!(Toggle::Panic.pressed(b, "UNIT_01", None), None);
            });
        },
    );
}
