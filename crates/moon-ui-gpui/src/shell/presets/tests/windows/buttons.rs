//! Row visibility, routing and editor locking across real preset windows.

use super::*;
use crate::{
    chrome::controls::{ControlHost, PopupAnchor},
    hotkeys::HotkeyAction,
    shell::editor::gate as input,
};
use gpui::Modifiers;
use moon_core::config::{
    GroupConfig, LiteCfg,
    presets::{
        PresetNode,
        actions::ButtonAction,
        edit::bars::{self as edit, BarOp, Source},
        library::{Button, OwnBlock},
        sections::{
            bars::{self, BarId, BarsSection, PlaceId},
            lite::LiteSectionPayload,
        },
    },
};

/// Give a secondary panel the built-in S1–S3 strip and two sparse keys. The primary's
/// B1–B2 must remain independently reachable when the entire secondary is switched off.
fn entries(t: &mut Terminal) -> BarsSection {
    let (b5, s6) = t.backend.update(&mut t.cx, |b, _| {
        if b.config.group_ref(GROUP).is_none() {
            b.config.groups.push(GroupConfig::new(GROUP));
        }
        let library = std::sync::Arc::make_mut(&mut b.presets.library);
        let mut add = |key| {
            library
                .add(OwnBlock::Button(Button {
                    action: Some(ButtonAction::Key(key)),
                    ..Default::default()
                }))
                .unwrap()
        };
        (add(KeySlot::OrderSize(4)), add(KeySlot::SellPreset(5)))
    });
    let row = BarId::Panel("Buttons".into());
    let mut list = bars::derive(&|_| false, 2, 3);
    for (n, op) in [
        BarOp::CreatePanel {
            name: "Buttons".into(),
            source: Some(Source::Button(b5)),
        },
        BarOp::Place {
            source: Source::Button(s6),
            row: row.clone(),
            index: 1,
        },
        BarOp::Place {
            source: Source::Move(PlaceId("trading.sell_buttons".into())),
            row,
            index: 2,
        },
    ]
    .into_iter()
    .enumerate()
    {
        edit::apply(&mut list, &op, n as u64 + 40).unwrap();
    }
    assert_eq!(
        list.row(&BarId::Panel("Buttons".into())).unwrap()[0]
            .place()
            .as_str(),
        "own.button"
    );
    list
}

/// Keep the same panel and placements in all three files. Only its host's state differs.
fn layout(
    t: &mut Terminal,
    rows: &BarsSection,
    title: &str,
    enabled: bool,
    covered: bool,
) -> PresetId {
    let mut item = separate(700, &["Buttons"]);
    item.enabled = enabled;
    if covered {
        item.dock.center = PresetNode::Tabs {
            panels: vec!["Buttons".into(), "Log".into()],
            active: Some("Log".into()),
        };
    }
    let sections = Sections::from([
        ("manual_dock".into(), json!(copies::row(&["Orders"]))),
        (
            "windows".into(),
            json!(WindowsSection {
                main: None,
                windows: vec![item]
            }),
        ),
        ("bars".into(), json!(rows)),
        (
            "lite".into(),
            json!(LiteSectionPayload {
                cfg: LiteCfg {
                    on: true,
                    size_buttons: 2,
                    ..Default::default()
                },
                silence_hidden_hotkeys: true,
            }),
        ),
    ]);
    let p = user::snapshot(title, PresetMode::Manual, sections).unwrap();
    t.backend.update(&mut t.cx, |b, _| {
        b.presets
            .add_user(&paths::user_presets_dir(), p, &[], false)
            .unwrap()
    })
}

/// Exercise the actual limiter on sparse and contiguous selections, including a hole between them.
fn selections(t: &mut Terminal, rows: &BarsSection, reachable: bool) {
    t.backend.update(&mut t.cx, |b, _| {
        assert!(b.layout.lite_silences(GROUP));
        assert_eq!(b.stored_bars(GROUP, PresetMode::Manual), Some(rows));
        assert_eq!(
            b.hotkey_silenced(GROUP, HotkeyAction::SellPreset(2)),
            !reachable
        );
        assert!(b.hotkey_silenced(GROUP, HotkeyAction::SellPreset(3)));
        // B2 is the last contiguous choice. A sparse B5 must never grant B4.
        for (size, sell, wanted_size, wanted_sell) in [
            (
                4,
                Some(6),
                if reachable { 4 } else { 1 },
                reachable.then_some(6),
            ),
            (1, Some(3), 1, reachable.then_some(3)),
            (3, Some(5), 1, None),
        ] {
            let group = b
                .config
                .groups
                .iter_mut()
                .find(|g| g.name == GROUP)
                .unwrap();
            group.trade.order_size_sel = size;
            group.trade.exit.fixed_sell_slot = sell;
            b.bound_bar_selection(GROUP);
            let current = &b.config.group_ref(GROUP).unwrap().trade;
            assert_eq!(
                (current.order_size_sel, current.exit.fixed_sell_slot),
                (wanted_size, wanted_sell)
            );
        }
    });
}

/// A panel belongs to its secondary window, but its command addresses the group owner.
fn b5_key(t: &Terminal) -> gpui::SharedString {
    ControlHost {
        window: t.window.into(),
        group: GROUP,
        row: &BarId::Panel("Buttons".into()),
        host: "Buttons",
        place: "own.button",
        count: None,
        tab: None,
    }
    .key()
}

/// A fresh frame is essential here. The terminal fixture does not draw secondary windows.
fn press_b5(t: &mut Terminal, child: AnyWindowHandle, want: usize) {
    let mut v = VisualTestContext::from_window(child, &t.cx);
    v.update(|w, _| w.activate_window());
    v.simulate_frame();
    t.backend.read_with(&t.cx, |b, _| {
        let live = &b.preset_windows.live[&child.window_id()];
        assert!(live.current(b));
        assert_eq!(live.binding.owner.window_id(), t.window.window_id());
        assert_eq!(live.item.window.dock.panel_names(), ["Buttons"]);
    });
    // Read the placement and face from a single fresh child paint. An extra frame
    // can replay cached content without emitting any debug bounds.
    let key = b5_key(t);
    let anchors = PopupAnchor::painted(&mut v);
    let dock = v
        .debug_bounds("preset-window-dock")
        .expect("secondary dock");
    let panel = v
        .debug_bounds("button-panel-slot")
        .expect("secondary panel");
    let face = v.debug_bounds("own-row-own.button").unwrap_or_else(|| {
        panic!(
            "missing secondary B5, target {want}, panel {panel:?}, anchors {anchors:?}, empty {:?}",
            v.debug_bounds("button-panel-empty")
        )
    });
    let at = face.center();
    assert!(dock.contains(&at) && panel.contains(&at) && anchors[&key].contains(&at));
    let zoom = v.update(|w, _| w.content_zoom());
    let at = at.map(|x| x * zoom);
    v.simulate_mouse_move(at, None, Modifiers::none());
    v.simulate_click(at, Modifiers::none());
    t.settle();
    t.backend.update(&mut t.cx, |b, _| {
        b.bound_bar_selection(GROUP);
        assert_eq!(
            b.config.group_ref(GROUP).unwrap().trade.order_size_sel,
            want
        );
    });
}

/// The owner's lock blocks both surfaces. A fresh press after release still reaches the owner.
#[test]
fn secondary_button_rows_route_once_and_keep_only_reachable_slots() {
    run(
        concat!(
            module_path!(),
            "::secondary_button_rows_route_once_and_keep_only_reachable_slots"
        ),
        |t| {
            let rows = entries(t);
            let active = layout(t, &rows, "Active panel", true, false);
            let covered = layout(t, &rows, "Covered panel", true, true);
            let off = layout(t, &rows, "Closed panel", false, false);
            t.choose(&active);
            selections(t, &rows, true);
            let children = secondary(t);
            assert_eq!(children.len(), 1);
            let child = children[0];
            take_sent_core_commands();
            press_b5(t, child, 4);
            t.backend.update(&mut t.cx, |b, c| {
                b.set_order_size_sel(GROUP, 1);
                c.notify();
            });
            let owner = t.window.into();
            gate::editing(t, owner, true);
            t.backend.read_with(&t.cx, |b, _| {
                assert!(input::is_edited(b, owner));
                assert!(input::is_edited(b, child));
            });
            press_b5(t, child, 1);
            for window in [owner, child] {
                press(t, window, BINDING, false);
            }
            assert!(take_sent_core_commands().is_empty());
            gate::editing(t, owner, false);
            press_b5(t, child, 4);
            t.choose(&covered);
            selections(t, &rows, true);
            t.choose(&off);
            assert!(secondary(t).is_empty());
            selections(t, &rows, false);
            t.choose(&active);
            selections(t, &rows, true);
            let restored = secondary(t);
            assert_eq!(restored.len(), 1);
            press_b5(t, restored[0], 4);
        },
    );
}

/// The destination must grant its slots before a deferred chart registration can run.
/// Start with no chart host, then move both sparse keys and the S strip to a new child.
#[test]
fn the_only_chart_in_a_new_window_preserves_the_incoming_selections() {
    run(
        concat!(
            module_path!(),
            "::the_only_chart_in_a_new_window_preserves_the_incoming_selections"
        ),
        |t| {
            let mut rows = entries(t);
            let before = layout(t, &rows, "Panel first", true, false);
            let panel = BarId::Panel("Buttons".into());
            let keys = rows
                .row(&panel)
                .unwrap()
                .iter()
                .map(|item| item.place().clone())
                .collect::<Vec<_>>();
            for (index, id) in keys.into_iter().enumerate() {
                edit::apply(
                    &mut rows,
                    &BarOp::Place {
                        source: Source::Move(id),
                        row: BarId::Chart,
                        index,
                    },
                    63,
                )
                .unwrap();
            }
            edit::apply(&mut rows, &BarOp::RemovePanel("Buttons".into()), 64).unwrap();
            let mode = PresetMode::Manual;
            let mut blocks = copies::charts(mode);
            blocks.entries.remove(OTHER);
            let file = user::snapshot(
                "Chart next",
                mode,
                Sections::from([
                    ("manual_dock".into(), json!(copies::row(&["Orders"]))),
                    ("blocks".into(), json!(blocks)),
                    ("bars".into(), json!(rows)),
                    (
                        "windows".into(),
                        json!(WindowsSection {
                            main: None,
                            windows: vec![separate(701, &[FIRST])]
                        }),
                    ),
                    (
                        "lite".into(),
                        json!(LiteSectionPayload {
                            cfg: LiteCfg {
                                on: true,
                                size_buttons: 2,
                                ..Default::default()
                            },
                            silence_hidden_hotkeys: true,
                        }),
                    ),
                ]),
            )
            .unwrap();
            let after = t.backend.update(&mut t.cx, |b, _| {
                b.presets
                    .add_user(&paths::user_presets_dir(), file, &[], false)
                    .unwrap()
            });
            t.choose(&before);
            let current = |t: &Terminal| {
                t.backend.read_with(&t.cx, |b, _| {
                    let trade = &b.config.group_ref(GROUP).unwrap().trade;
                    (trade.order_size_sel, trade.exit.fixed_sell_slot)
                })
            };
            t.backend.update(&mut t.cx, |b, _| {
                let group = b
                    .config
                    .groups
                    .iter_mut()
                    .find(|g| g.name == GROUP)
                    .unwrap();
                group.trade.order_size_sel = 4;
                group.trade.exit.fixed_sell_slot = Some(6);
                b.bound_bar_selection(GROUP);
            });
            assert_eq!(current(t), (4, Some(6)));
            t.choose(&after);
            assert_eq!(current(t), (4, Some(6)));
            selections(t, &rows, true);
            t.choose(&before);
            t.backend
                .read_with(&t.cx, |b, _| assert_eq!(b.preset_windows.live.len(), 1));
        },
    );
}

/// Opening in the background gets no focus, resize or test refresh to repair a blank initial paint.
#[test]
fn a_new_secondary_panel_paints_on_the_first_unassisted_frame() {
    use crate::panels::buttons_panel::tests::PAINTER;
    run(
        concat!(
            module_path!(),
            "::a_new_secondary_panel_paints_on_the_first_unassisted_frame"
        ),
        |t| {
            let rows = entries(t);
            let id = layout(t, &rows, "Secondary", true, false);
            PAINTER.set(None);
            let (window, clip, own) = PopupAnchor::first_paint(b5_key(t), || {
                t.choose(&id);
                let children = secondary(t);
                assert_eq!(children.len(), 1);
                let mut v = VisualTestContext::from_window(children[0], &t.cx);
                v.simulate_frame();
            });
            assert_eq!(window, secondary(t)[0].window_id());
            assert_eq!(PAINTER.get(), Some((t.window.window_id(), false)));
            assert!(own.size.width > gpui::px(0.) && own.size.height > gpui::px(0.));
            assert!(clip.contains(&own.center()), "{own:?} outside {clip:?}");
        },
    );
}
