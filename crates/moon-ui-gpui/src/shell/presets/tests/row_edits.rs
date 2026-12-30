//! Native shortcut, popup and journal readers must observe the very same placement changes.

use std::rc::Rc;

use moon_core::config::{
    WorkspaceMode,
    presets::{
        PresetMode,
        edit::bars::{self as edit, BarOp, Source},
        sections::bars::{self, BarId, Item, PlaceId, controls},
    },
};

use super::live_bars::{GROUP, run};
use crate::{
    Backend,
    chrome::lite::{LiteControl, LiteView},
    hotkeys::HotkeyAction,
};

/// Reordering an identical set of controls must invalidate a drawing, but merely reading it must not.
#[test]
fn moves_and_copies_keep_order_across_count_changes() {
    run(
        concat!(
            module_path!(),
            "::moves_and_copies_keep_order_across_count_changes"
        ),
        |t| {
            let window = t.window.into();
            t.backend.update(&mut t.cx, |b, cx| {
                let mode = PresetMode::Manual;
                let fallback = b.layout.lite_for(GROUP).cloned();
                let mut rows = bars::derive(
                    &|key| key == "header.clock" || key == controls::CANDLES,
                    4,
                    0,
                );
                b.install_bars(GROUP, mode, Some(rows.clone()), cx);
                let before = b.bars(GROUP);
                let place = PlaceId("header.clock".into());
                let mut position = |source, index| {
                    edit::apply(
                        &mut rows,
                        &BarOp::Place {
                            source,
                            row: BarId::Trading,
                            index,
                        },
                        17,
                    )
                    .expect("legal placement")
                };
                position(Source::Move(place.clone()), 1);
                let copy = position(Source::Duplicate(place.clone()), 0)
                    .place
                    .expect("new clock");
                edit::apply(
                    &mut rows,
                    &BarOp::Remove(PlaceId("chart.candles".into())),
                    18,
                )
                .expect("remove candles");
                b.install_bars(GROUP, mode, Some(rows.clone()), cx);
                let after = b.bars(GROUP);
                assert_ne!(before.revision, after.revision);
                assert!(Rc::ptr_eq(&after, &b.bars(GROUP)));
                let view = LiteView::resolve(b, GROUP, window, cx);
                assert!(view.timeframes());
                assert!(!view.shows(LiteControl::ChartCandles));
                let ids = |view: &LiteView| {
                    view.row(&BarId::Trading)
                        .iter()
                        .map(Item::place)
                        .cloned()
                        .collect::<Vec<_>>()
                };
                assert_eq!(
                    ids(&view),
                    [
                        copy.clone(),
                        PlaceId("trading.size_buttons".into()),
                        place.clone(),
                        PlaceId("trading.stop_loss".into())
                    ]
                );
                assert!(
                    !view
                        .row(&BarId::Header)
                        .iter()
                        .any(|item| item.key() == "header.clock")
                );

                edit::apply(
                    &mut rows,
                    &BarOp::SetCount {
                        place: PlaceId("trading.size_buttons".into()),
                        count: 2,
                    },
                    19,
                )
                .unwrap();
                b.install_bars(GROUP, mode, Some(rows.clone()), cx);
                let reduced = LiteView::resolve(b, GROUP, window, cx);
                assert_eq!(reduced.size_buttons(), 2);
                assert_eq!(ids(&view), ids(&reduced));
                let sell = edit::apply(
                    &mut rows,
                    &BarOp::Place {
                        source: Source::Add(controls::SELLS),
                        row: BarId::Trading,
                        index: 2,
                    },
                    20,
                )
                .unwrap()
                .place
                .unwrap();
                edit::apply(
                    &mut rows,
                    &BarOp::SetCount {
                        place: sell,
                        count: 3,
                    },
                    21,
                )
                .unwrap();
                b.install_bars(GROUP, mode, Some(rows.clone()), cx);
                assert_eq!(b.bars(GROUP).slots, (2, 3));
                for id in [place, copy] {
                    edit::apply(&mut rows, &BarOp::Remove(id), 22).unwrap();
                }
                b.install_bars(GROUP, mode, Some(rows.clone()), cx);
                assert!(
                    !b.bars(GROUP)
                        .effective
                        .rows
                        .items()
                        .any(|(_, i)| i.key() == "header.clock")
                );
                let index = rows.row(&BarId::Header).unwrap().len() - 1;
                edit::apply(
                    &mut rows,
                    &BarOp::Place {
                        source: Source::Add("header.clock"),
                        row: BarId::Header,
                        index,
                    },
                    23,
                )
                .unwrap();
                b.install_bars(GROUP, mode, Some(rows), cx);
                let restored = b.bars(GROUP);
                let header: Vec<_> = restored.row(&BarId::Header).iter().map(Item::key).collect();
                assert!(header.ends_with(&["header.clock", controls::WINDOW_BUTTONS]));
                assert_eq!(b.layout.lite_for(GROUP), fallback.as_ref());
            });
        },
    );
}

/// A real dock host can remain mounted while its strip is disabled. A covered tab is
/// different: its slots remain reachable and the preset itself must never be edited.
#[test]
fn disabling_the_only_chart_strip_bounds_its_sell_and_own_size_until_it_returns() {
    use moon_core::config::{
        KeySlot,
        presets::{
            actions::ButtonAction,
            library::{Button, OwnBlock},
            sections::blocks::BlockSettings,
        },
    };
    run(
        concat!(
            module_path!(),
            "::disabling_the_only_chart_strip_bounds_its_sell_and_own_size_until_it_returns"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, cx| {
                let link = std::sync::Arc::make_mut(&mut b.presets.library)
                    .add(OwnBlock::Button(Button {
                        action: Some(ButtonAction::Key(KeySlot::OrderSize(4))),
                        ..Default::default()
                    }))
                    .unwrap();
                let hosts = b.preset_charts.entry(GROUP.into()).or_default();
                hosts.ordered = true;
                hosts.order = vec!["ChartTabs".into()];
                let mut blocks = super::copies::charts(PresetMode::Manual);
                blocks.entries.retain(|name, _| name == "ChartTabs");
                let mut rows = bars::derive(&|key| key == controls::FIGURES, 1, 3);
                for source in [
                    Source::Move(PlaceId("trading.sell_buttons".into())),
                    Source::Button(link),
                ] {
                    edit::apply(
                        &mut rows,
                        &BarOp::Place {
                            row: BarId::Chart,
                            index: 0,
                            source,
                        },
                        46,
                    )
                    .unwrap();
                }
                b.install_bars(GROUP, PresetMode::Manual, Some(rows.clone()), cx);
                b.set_own_button_slots(GROUP, std::iter::empty());
                for show in [true, false, true] {
                    let Some(BlockSettings::Chart(chart)) = blocks
                        .entries
                        .get_mut("ChartTabs")
                        .unwrap()
                        .settings
                        .as_mut()
                    else {
                        unreachable!()
                    };
                    chart.strip = Some(show);
                    b.presets.group_mut(GROUP).live_manual.blocks = blocks.clone();
                    let trade = &mut b.config.groups[0].trade;
                    trade.order_size_sel = 4;
                    trade.exit.fixed_sell_slot = Some(3);
                    for action in [
                        HotkeyAction::SwitchFigure,
                        HotkeyAction::SellPreset(2),
                        HotkeyAction::OrderSize(4),
                    ] {
                        assert_eq!(Backend::hotkey_silenced(b, GROUP, action), !show);
                    }
                    assert!(Backend::hotkey_silenced(
                        b,
                        GROUP,
                        HotkeyAction::OrderSize(3)
                    ));
                    b.bound_bar_selection(GROUP);
                    let trade = &b.config.groups[0].trade;
                    assert_eq!(trade.order_size_sel, if show { 4 } else { 0 });
                    assert_eq!(trade.exit.fixed_sell_slot, show.then_some(3));
                    assert_eq!(b.stored_bars(GROUP, PresetMode::Manual), Some(&rows));
                }
            });
        },
    );
}

/// A detached chart's header can be the last reachable strip while the dock has none.
#[test]
fn a_detached_chart_keeps_its_visible_tool_shortcut() {
    run(
        concat!(
            module_path!(),
            "::a_detached_chart_keeps_its_visible_tool_shortcut"
        ),
        |t| {
            let handle = t.window;
            t.backend.update(&mut t.cx, |b, cx| {
                let hosts = b.preset_charts.entry(GROUP.into()).or_default();
                hosts.ordered = true;
                hosts.order.clear();
                let rows = bars::derive(&|key| key == controls::FIGURES, 6, 6);
                b.install_bars(GROUP, PresetMode::Manual, Some(rows), cx);
                let silenced =
                    |b: &Backend| Backend::hotkey_silenced(b, GROUP, HotkeyAction::SwitchFigure);
                assert!(silenced(b));
                b.detached_chart_windows.push(("UNIT_02".into(), handle));
                assert!(silenced(b), "a peer cannot supply this group's trigger");
                b.detached_chart_windows.push((GROUP.into(), handle));
                assert!(!silenced(b), "the detached header still paints the tools");
                b.detached_chart_windows.clear();
                assert!(silenced(b));
            });
        },
    );
}

/// Shared placement changes must not invalidate an unrelated MANUAL window's cached regions.
#[test]
fn auto_edits_invalidate_only_windows_using_the_shared_list() {
    run(
        concat!(
            module_path!(),
            "::auto_edits_invalidate_only_windows_using_the_shared_list"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, cx| {
                for group in [GROUP, "UNIT_02"] {
                    b.layout
                        .workspace_mode_by_group
                        .insert(group.into(), WorkspaceMode::AutoTrading);
                }
                b.layout
                    .workspace_mode_by_group
                    .insert("UNIT_03".into(), WorkspaceMode::Classic);
                let manual = b.bars("UNIT_03");
                b.install_bars(
                    GROUP,
                    PresetMode::Auto,
                    Some(bars::derive(&|_| true, 6, 5)),
                    cx,
                );
                let peer = b.bars("UNIT_02");
                let mut changed = peer.effective.rows.clone();
                edit::apply(
                    &mut changed,
                    &BarOp::SetCount {
                        place: PlaceId("trading.sell_buttons".into()),
                        count: 1,
                    },
                    0,
                )
                .unwrap();
                b.install_bars(GROUP, PresetMode::Auto, Some(changed), cx);
                assert_eq!(peer.slots, (6, 5));
                assert_ne!(b.bars("UNIT_02").revision, peer.revision);
                assert_eq!(b.bars("UNIT_02").slots, (6, 1));
                assert!(Rc::ptr_eq(&manual, &b.bars("UNIT_03")));
                b.layout
                    .workspace_mode_by_group
                    .insert("UNIT_02".into(), WorkspaceMode::Classic);
                assert!(!b.bars("UNIT_02").effective.stored);
            });
        },
    );
}

/// Removing the last placement must silence its key and clamp the selected S slot in the same step.
#[test]
fn closing_a_panel_releases_its_last_live_shortcut() {
    run(
        concat!(
            module_path!(),
            "::closing_a_panel_releases_its_last_live_shortcut"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, cx| {
                let mut rows = bars::derive(&|_| false, 4, 3);
                edit::apply(
                    &mut rows,
                    &BarOp::CreatePanel {
                        name: "Buttons".into(),
                        source: Some(Source::Move(PlaceId("trading.sell_buttons".into()))),
                    },
                    1,
                )
                .unwrap();
                b.install_bars(GROUP, PresetMode::Manual, Some(rows), cx);
                b.config.groups[0].trade.exit.fixed_sell_slot = Some(3);
                let action = HotkeyAction::SellPreset(2);
                assert!(!Backend::hotkey_silenced(b, GROUP, action));
                b.remove_button_panel(GROUP, "Buttons", cx);
                assert!(Backend::hotkey_silenced(b, GROUP, action));
                assert_eq!(b.config.groups[0].trade.exit.fixed_sell_slot, None);
                assert!(
                    b.bars(GROUP)
                        .effective
                        .rows
                        .row(&BarId::Panel("Buttons".into()))
                        .is_none()
                );
            });
        },
    );
}
