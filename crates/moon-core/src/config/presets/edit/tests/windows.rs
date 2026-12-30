//! An edit spans the terminal dock, window map and every separate dock in a single history.

use super::*;
use crate::config::{
    layout::GeomRect,
    presets::{
        DockId, PresetWindow, WindowsSection,
        sections::{blocks::BlocksSection, windows::placement::Monitor},
    },
};
use uuid::Uuid;

mod review;

/// Painting both surfaces must not finish the divider gesture or change the current drop target.
#[test]
fn inspecting_another_dock_is_read_only_even_during_a_resize() {
    let mut d = separate(PresetMode::Manual);
    let here = DockId::Window(FIRST);
    d.open_window(here).unwrap();
    d.apply(EditOp::Add(K::Report), AREA).unwrap();
    d.apply(
        EditOp::Place {
            source: Source::New(K::News),
            target: Target::Window { side: Side::Right },
        },
        AREA,
    )
    .unwrap();
    let before = d.snapshot();
    let divider = d.dividers(AREA).remove(0);
    d.begin_resize(divider.path.clone(), divider.index).unwrap();
    d.continue_resize(divider.path.clone(), divider.index, divider.limits[0], AREA)
        .unwrap();
    let main = d.slots_for(DockId::Main, AREA);
    assert_eq!(main.iter().filter(|s| s.path.len() == 1).count(), 2);
    let op = EditOp::Place {
        source: Source::Existing("News".into()),
        target: Target::Tab {
            strip: "Orders".into(),
            index: 0,
        },
    };
    assert!(d.preview_for(DockId::Main, &op, AREA).is_ok());
    assert_eq!(d.focused_window(), here);
    d.continue_resize(divider.path, divider.index, divider.limits[1], AREA)
        .unwrap();
    d.end_resize().unwrap();
    assert!(d.undo());
    assert_eq!(d.snapshot(), before);
}

const FIRST: Uuid = Uuid::from_u128(11);
const SECOND: Uuid = Uuid::from_u128(12);
const SCREEN: Monitor = Monitor {
    id: Uuid::from_u128(400),
    work: (0, 0, 1600, 900),
    primary: true,
};

/// A preset can predate the optional main rectangle. Only its first deliberate drag writes one.
#[test]
fn the_first_main_move_uses_the_terminal_size_and_is_reversible() {
    let mut d = workspace(PresetMode::Manual);
    d.apply_window(enable(WindowsSection::default()), AREA.gap, 1.)
        .unwrap();
    let original = d.snapshot();
    let wish = GeomRect {
        x: 900,
        y: -50,
        ..rect()
    };
    d.apply_window(
        WindowOp::PlaceMain {
            monitor: SCREEN,
            rect: wish,
        },
        AREA.gap,
        1.,
    )
    .unwrap();
    let placed = d.view().windows.as_ref().unwrap().main.unwrap();
    assert_eq!(
        (placed.x, placed.y, placed.w, placed.h),
        (550, 0, 1050, 700)
    );
    assert!(d.undo());
    assert_eq!(d.snapshot(), original);
}

/// An enabled, unmaximized window on the primary display.
fn rect() -> GeomRect {
    GeomRect {
        x: 100,
        y: 80,
        w: 1050,
        h: 700,
        maximized: false,
        fullscreen: false,
        display_uuid: Some(SCREEN.id),
    }
}

/// A fresh window must have no panels until the next gesture.
fn add(id: Uuid, name: &str) -> WindowOp {
    WindowOp::Add {
        id,
        name: Some(name.into()),
        monitor: SCREEN,
        rect: rect(),
    }
}

/// Capture without a host overriding any saved block settings.
fn enable(windows: WindowsSection) -> WindowOp {
    WindowOp::Enable {
        windows,
        blocks: BlocksSection::default(),
    }
}

/// Use the same entry dimensions for both modes.
fn workspace(mode: PresetMode) -> Draft {
    let mut start = sections(row(&["ChartTabs", "Orders"]));
    if mode == PresetMode::Auto {
        let dock = start.remove("manual_dock").unwrap();
        start.insert("auto_dock".into(), dock);
    }
    open(mode, start, &[]).unwrap()
}

/// Two independent docks, neither initially containing a panel.
fn separate(mode: PresetMode) -> Draft {
    let mut draft = workspace(mode);
    draft
        .apply_window(
            enable(WindowsSection {
                main: Some(rect()),
                windows: Vec::new(),
            }),
            AREA.gap,
            1.,
        )
        .unwrap();
    draft
        .apply_window(add(FIRST, "First"), AREA.gap, 1.)
        .unwrap();
    draft
        .apply_window(add(SECOND, "Second"), AREA.gap, 1.)
        .unwrap();
    draft
}

/// Distinguish two occurrences of the same block kind by their actual dock and identity.
fn window(draft: &Draft, id: Uuid) -> &PresetWindow {
    draft.view().windows.as_ref().unwrap().get(id).unwrap()
}

/// A drag must use the geometry of the destination and preserve all source settings.
fn transfer(draft: &mut Draft, name: &str, target: Target) {
    let op = EditOp::Place {
        source: Source::Existing(name.into()),
        target,
    };
    let before = draft.snapshot();
    let preview = draft.preview(&op, AREA).unwrap();
    assert_eq!(draft.snapshot(), before);
    let landed = draft.apply(op, AREA).unwrap();
    assert_eq!(landed, preview);
    assert_eq!(landed.name, name);
    assert!(draft.active_dock().panel_names().iter().any(|p| p == name));
}

/// A former Add can have the id "main". It stays selected alongside its own independent Main.
#[test]
fn adopting_a_numbered_tab_preserves_its_address_and_main() {
    use crate::config::presets::{
        edit::windows::detached_chart,
        sections::{
            blocks::{ChartTab, CoinRef, CoreRef},
            chart_tabs::TabKind,
        },
    };
    let add = ChartTab {
        id: "main".into(),
        kind: TabKind::Add,
        set: Some(7),
        coin: CoinRef::Stack,
        core: CoreRef::Uid(11),
        view: None,
        main_detects: None,
    };
    let block = detached_chart(add.clone());
    assert_eq!(block.shown.as_deref(), Some("main"));
    assert_eq!(block.tabs.len(), 2);
    assert_eq!(block.tabs[1], add);
    assert_eq!(block.tabs[0].kind, TabKind::Main);
    assert_ne!(block.tabs[0].id, add.id);
}

/// Opening a dock is navigation. Removing an inactive window must free its settings and undo both.
#[test]
fn window_operations_are_atomic_and_undoable_in_both_modes() {
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        let mut d = separate(mode);
        let key = if mode == PresetMode::Manual {
            "windows"
        } else {
            "auto_windows"
        };
        let empty = d.snapshot();
        assert_eq!(empty[key]["windows"].as_array().unwrap().len(), 2);
        d.open_window(DockId::Window(FIRST)).unwrap();
        assert_eq!(d.snapshot(), empty);
        assert!(d.active_dock().panel_names().is_empty());
        transfer(&mut d, "Orders", Target::Only);
        assert_eq!(d.view().dock.panel_names(), ["ChartTabs"]);
        d.apply(
            EditOp::SetBlock {
                name: "Orders".into(),
                entry: Box::new(BlockEntry {
                    header: Some(false),
                    ..Default::default()
                }),
            },
            AREA,
        )
        .unwrap();
        d.apply_window(
            WindowOp::Rename {
                id: FIRST,
                name: Some(" Activity ".into()),
            },
            AREA.gap,
            1.,
        )
        .unwrap();
        assert_eq!(window(&d, FIRST).name.as_deref(), Some("Activity"));
        let before = d.snapshot();
        for (op, reason) in [
            (add(FIRST, "Fresh"), WindowRefusal::DuplicateId),
            (
                add(Uuid::from_u128(3), "Activity"),
                WindowRefusal::NameTaken,
            ),
            (
                WindowOp::Rename {
                    id: FIRST,
                    name: Some(" Second ".into()),
                },
                WindowRefusal::NameTaken,
            ),
            (
                WindowOp::Rename {
                    id: FIRST,
                    name: Some("x".repeat(65)),
                },
                WindowRefusal::InvalidName,
            ),
            (
                WindowOp::Rename {
                    id: FIRST,
                    name: Some("\n".into()),
                },
                WindowRefusal::InvalidName,
            ),
        ] {
            assert_eq!(d.apply_window(op, AREA.gap, 1.), Err(reason));
            assert_eq!(d.snapshot(), before);
        }
        d.apply_window(
            WindowOp::SetEnabled {
                id: FIRST,
                enabled: false,
            },
            AREA.gap,
            1.,
        )
        .unwrap();
        assert_eq!(d.focused_window(), DockId::Main);
        assert_eq!(
            d.open_window(DockId::Window(FIRST)),
            Err(WindowRefusal::Disabled)
        );
        assert_eq!(window(&d, FIRST).dock.panel_names(), ["Orders"]);
        d.apply_window(WindowOp::Delete(FIRST), AREA.gap, 1.)
            .unwrap();
        assert!(!d.view().blocks.entries.contains_key("Orders"));
        assert!(d.undo() && d.undo());
        assert_eq!(d.snapshot(), before);
        assert_eq!(d.view().blocks.entries["Orders"].header, Some(false));
        d.open_window(DockId::Main).unwrap();
        transfer(
            &mut d,
            "Orders",
            Target::Tab {
                strip: "ChartTabs".into(),
                index: 0,
            },
        );
        assert!(window(&d, FIRST).dock.panel_names().is_empty());
        assert_eq!(d.view().blocks.entries["Orders"].header, Some(false));
        assert_eq!(d.view().dock.panel_names(), ["Orders", "ChartTabs"]);
        let mut merged = d.start().clone();
        d.sections().merge_into(&mut merged).unwrap();
        assert_eq!(EditView::read(mode, &merged).unwrap(), *d.view());
        d.apply_window(WindowOp::Disable, AREA.gap, 1.).unwrap();
        assert!(d.section(key).is_none());
        assert!(d.undo());
        assert_eq!(d.snapshot(), merged);
    }
}

/// A changed monitor and its relative offset travel together. The minimum grows with workspace zoom.
#[test]
fn moves_and_sizes_follow_the_actual_monitor_and_allocator() {
    let mut d = separate(PresetMode::Manual);
    let other = Monitor {
        id: Uuid::from_u128(987),
        work: (-1200, 0, 1200, 900),
        primary: false,
    };
    d.open_window(DockId::Window(FIRST)).unwrap();
    d.apply(EditOp::Add(K::Orders), AREA).unwrap();
    d.apply(
        EditOp::Place {
            source: Source::New(K::Report),
            target: Target::Window { side: Side::Right },
        },
        AREA,
    )
    .unwrap();
    let id = FIRST;
    let target = DockId::Window(id);
    d.apply_window(
        WindowOp::Move {
            target,
            monitor: other,
            position: [60, 75],
        },
        8.,
        1.,
    )
    .unwrap();
    let moved = window(&d, id).rect;
    assert_eq!(
        (moved.x, moved.y, moved.display_uuid),
        (60, 75, Some(other.id))
    );
    let resize = |size| WindowOp::Resize {
        id,
        size,
        monitors: vec![SCREEN, other],
    };
    let before = d.snapshot();
    assert_eq!(
        d.apply_window(resize([899, 420]), 8., 2.),
        Err(WindowRefusal::TooSmall {
            minimum: [900, 296]
        })
    );
    assert_eq!(
        d.apply_window(resize([1141, 420]), 8., 2.),
        Err(WindowRefusal::TooLarge {
            maximum: [1140, 825]
        })
    );
    assert_eq!(d.snapshot(), before);
    d.apply_window(resize([900, 296]), 8., 2.).unwrap();
    assert_eq!((window(&d, id).rect.w, window(&d, id).rect.h), (900, 296));
    d.apply_window(
        WindowOp::Move {
            target: DockId::Main,
            monitor: other,
            position: [900, -20],
        },
        8.,
        1.,
    )
    .unwrap();
    let main = d.view().windows.as_ref().unwrap().main.unwrap();
    assert_eq!(
        (main.x, main.y, main.display_uuid),
        (150, 0, Some(other.id))
    );
    assert!(d.undo() && d.undo());
    assert_eq!(d.snapshot(), before);
    assert!(d.undo());
    assert_eq!(window(&d, FIRST).rect, rect());
}

/// A Main dragged to another chart's window becomes Add. Its old dock remains independently usable.
#[test]
fn chart_promotion_and_cross_window_demotion_are_one_step() {
    let mut d = separate(PresetMode::Manual);
    d.open_window(DockId::Window(FIRST)).unwrap();
    let first = d.apply(EditOp::Add(K::Chart), AREA).unwrap().name;
    let next = d
        .apply(EditOp::Duplicate(first.clone()), AREA)
        .unwrap()
        .name;
    assert_eq!(chart(&d, &next).tabs[0].kind, TabKind::Add);
    let before = d.snapshot();
    d.open_window(DockId::Main).unwrap();
    transfer(
        &mut d,
        &first,
        Target::Tab {
            strip: "ChartTabs".into(),
            index: 1,
        },
    );
    assert_eq!(chart(&d, &first).tabs[0].kind, TabKind::Add);
    assert_eq!(chart(&d, &next).tabs[0].kind, TabKind::Main);
    assert_eq!(chart(&d, &next).tabs[1].kind, TabKind::Add);
    let after = d.snapshot();
    assert!(d.undo());
    assert_eq!(d.snapshot(), before);
    assert!(d.redo());
    assert_eq!(d.snapshot(), after);
    d.open_window(DockId::Window(FIRST)).unwrap();
    let mut entry = d.view().blocks.entries[&next].clone();
    let Some(BlockSettings::Chart(block)) = &mut entry.settings else {
        panic!("chart")
    };
    block.tabs.remove(0);
    let op = EditOp::SetBlock {
        name: next.clone(),
        entry: Box::new(entry),
    };
    assert_eq!(
        d.apply_block(op, AREA, |_| None),
        Err(WindowRefusal::LastMain)
    );
    assert_eq!(d.snapshot(), after);
    d.open_window(DockId::Window(SECOND)).unwrap();
    transfer(&mut d, &first, Target::Only);
    assert_eq!(chart(&d, &first).tabs[0].kind, TabKind::Main);
    assert_eq!(d.block_state(&first), Some(BlockState::New(4)));
}

/// A stale destination or too-small drop cannot remove the source or truncate redo.
#[test]
fn rejected_transfer_keeps_the_source_and_redo() {
    let mut d = separate(PresetMode::Auto);
    d.open_window(DockId::Window(FIRST)).unwrap();
    d.apply(EditOp::Add(K::Log), AREA).unwrap();
    d.apply(EditOp::Add(K::Report), AREA).unwrap();
    assert!(d.undo());
    let before = d.snapshot();
    let op = EditOp::Place {
        source: Source::Existing("Orders".into()),
        target: Target::Window { side: Side::Left },
    };
    let cramped = Area {
        size: [220., 200.],
        gap: 8.,
    };
    assert!(matches!(d.apply(op, cramped), Err(Refusal::NoRoom { .. })));
    assert_eq!(d.snapshot(), before);
    assert!(d.redo());
    assert_eq!(window(&d, FIRST).dock.panel_names().len(), 2);
    assert_eq!(d.view().dock.panel_names(), ["ChartTabs", "Orders"]);
}

/// A second window must never consume the main window's held divider release at the same path.
#[test]
fn dock_navigation_and_gestures_are_scoped_by_window() {
    let mut d = separate(PresetMode::Manual);
    let initial = d.view().dock.clone();
    d.open_window(DockId::Window(FIRST)).unwrap();
    d.apply(EditOp::Add(K::Log), AREA).unwrap();
    d.apply(EditOp::Add(K::News), AREA).unwrap();
    let before = d.snapshot();
    let original_slots = d.slots(AREA);
    d.begin_resize(vec![], 0).unwrap();
    for x in [600., 630., 670.] {
        d.continue_resize(vec![], 0, x, AREA).unwrap();
    }
    d.end_resize().unwrap();
    assert_eq!(d.slots(AREA)[1].rect[2], 670.);
    assert_eq!(d.view().dock, initial);
    d.open_window(DockId::Main).unwrap();
    assert_eq!(
        d.slots(AREA),
        allocate(&initial.center, AREA.size, AREA.gap)
    );
    assert!(d.undo());
    assert_eq!(d.snapshot(), before);
    d.open_window(DockId::Window(FIRST)).unwrap();
    assert_eq!(d.slots(AREA), original_slots);
    assert!(d.redo());
    assert_eq!(d.slots(AREA)[1].rect[2], 670.);
    d.apply(
        EditOp::Place {
            source: Source::Existing("News".into()),
            target: Target::Tab {
                strip: "Log".into(),
                index: 1,
            },
        },
        AREA,
    )
    .unwrap();
    let mut resumed = open(PresetMode::Manual, d.snapshot(), &[]).unwrap();
    resumed.open_window(DockId::Window(FIRST)).unwrap();
    assert!(resumed.show("Log"));
    assert!(!resumed.can_undo() && !resumed.is_changed());
    let mut restored: Draft =
        serde_json::from_slice(&serde_json::to_vec(&resumed).unwrap()).unwrap();
    assert_eq!(restored.focused_window(), DockId::Main);
    restored.open_window(DockId::Window(FIRST)).unwrap();
    assert!(
        matches!(&restored.active_dock().center, Node::Tabs { active: Some(name), .. } if name == "Log")
    );
}

/// A hidden return slot is consumed exactly once when the open window becomes part of the preset.
#[test]
fn taking_a_detached_panel_never_recreates_a_main_dock_copy() {
    let start = sections(row(&["Log", "Orders"]));
    let mut d = open(PresetMode::Manual, start.clone(), &["Orders".into()]).unwrap();
    let captured = PresetWindow {
        id: FIRST,
        name: Some("Activity".into()),
        enabled: true,
        rect: rect(),
        dock: PresetTopology {
            center: fold::panel("Orders", None),
            ..Default::default()
        },
    };
    d.apply_window(
        enable(WindowsSection {
            main: None,
            windows: vec![captured],
        }),
        AREA.gap,
        1.,
    )
    .unwrap();
    assert_eq!(d.view().dock.panel_names(), ["Log"]);
    assert_eq!(window(&d, FIRST).dock.panel_names(), ["Orders"]);
    transfer(
        &mut d,
        "Orders",
        Target::Tab {
            strip: "Log".into(),
            index: 1,
        },
    );
    assert!(window(&d, FIRST).dock.panel_names().is_empty());
    assert_eq!(d.view().dock.panel_names(), ["Log", "Orders"]);
    assert!(d.undo() && d.undo());
    assert_eq!(d.snapshot(), start);
    assert_eq!(d.view().dock.panel_names(), ["Log"]);
}

/// Exercise every map operation against the current random layout, including captured settings.
/// Reversing each gesture separately also checks intermediate states that later leave the undo bound.
fn map_cycle(d: &mut Draft, seed: usize) {
    let id = Uuid::from_u128(100 + seed as u128);
    let target = DockId::Window(id);
    let windows = d.view().windows.clone().unwrap();
    let names: BTreeSet<_> = windows.panel_names().collect();
    let mut blocks = d.view().blocks.clone();
    blocks.entries.retain(|name, _| names.contains(name));
    blocks.shown.retain(|name| names.contains(name));
    for action in [
        WindowOp::Disable,
        WindowOp::Enable { windows, blocks },
        add(id, "Extra"),
        WindowOp::Rename {
            id,
            name: Some(format!("New {seed}")),
        },
        WindowOp::Move {
            target,
            monitor: SCREEN,
            position: [(seed % 200) as i32, (seed % 90) as i32],
        },
        WindowOp::Resize {
            id,
            monitors: vec![SCREEN],
            size: [720 + seed as u32 % 240, 460 + seed as u32 % 100],
        },
        WindowOp::SetEnabled { id, enabled: false },
        WindowOp::SetEnabled { id, enabled: true },
        WindowOp::Delete(id),
    ] {
        let before = d.snapshot();
        d.apply_window(action, AREA.gap, 1.).unwrap();
        let after = d.snapshot();
        assert_ne!(before, after);
        assert!(d.undo());
        assert_eq!(d.snapshot(), before);
        assert!(d.redo());
        assert_eq!(d.snapshot(), after);
    }
}

/// Seeded changes exceed the bounded history. A restart must still allow an exact undo and redo.
#[test]
fn mixed_docks_replay_and_cancel_to_the_entry_in_both_modes() {
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        let mut d = separate(mode);
        let start = d.preset().clone();
        let mut random = 991_u32;
        let mut pick = |limit: usize| {
            random = random.wrapping_mul(1664525).wrapping_add(1013904223);
            (random >> 8) as usize % limit
        };
        let targets = [DockId::Main, DockId::Window(FIRST), DockId::Window(SECOND)];
        let mut reached = BTreeSet::new();
        let mut accepted = 0;
        for i in 0..96 {
            if i % 24 == 16 {
                map_cycle(&mut d, pick(2000));
            }
            let target = targets[pick(3)];
            d.open_window(target).unwrap();
            let names = d.active_dock().panel_names();
            let previous = d.snapshot();
            let result = if names.is_empty() || pick(4) == 0 {
                d.apply(EditOp::Add(K::ALL[pick(K::ALL.len())]), AREA)
            } else {
                let name = names[pick(names.len())].clone();
                let op = match pick(5) {
                    0 => EditOp::Duplicate(name),
                    1 => EditOp::Remove(name),
                    2 => EditOp::SetBlock {
                        name: name.clone(),
                        entry: Box::new(BlockEntry {
                            header: Some(i % 2 == 0),
                            ..d.view()
                                .blocks
                                .entries
                                .get(&name)
                                .cloned()
                                .unwrap_or_default()
                        }),
                    },
                    _ => {
                        let all = d.view().panel_names();
                        EditOp::Place {
                            source: Source::Existing(all[pick(all.len())].clone()),
                            target: Target::Tab {
                                strip: name,
                                index: pick(4),
                            },
                        }
                    }
                };
                d.apply(op, AREA)
            };
            if result.is_err() {
                assert_eq!(d.snapshot(), previous);
                continue;
            }
            accepted += 1;
            reached.insert(target);
            let all = d.view().panel_names();
            assert_eq!(all.len(), all.iter().collect::<BTreeSet<_>>().len());
            assert_eq!(EditView::read(mode, &d.snapshot()).unwrap(), *d.view());
        }
        assert_eq!(reached, BTreeSet::from(targets));
        assert!(accepted > 64);
        let end = d.snapshot();
        let bytes = serde_json::to_vec(&d).unwrap();
        let mut restored: Draft = serde_json::from_slice(&bytes).unwrap();
        let mut steps = 0;
        while restored.undo() {
            steps += 1;
        }
        assert_eq!(steps, 64);
        assert_eq!(restored.snapshot(), start.sections);
        assert!(!restored.is_changed());
        for _ in 0..steps {
            assert!(restored.redo());
        }
        assert_eq!(restored.snapshot(), end);
        assert_eq!(restored.cancel(), start);
        assert_eq!(d.cancel(), start);
    }
}

/// A round trip through the map must not rewrite compact native dock fields into defaults.
#[test]
fn returning_to_the_saved_name_restores_the_original_section_spelling() {
    let mut input = sections(fold::panel("Orders", None));
    input.insert(
        "windows".into(),
        json!({"windows":[{
            "id": FIRST, "name": "First", "enabled":true, "rect": rect(),
            "dock": {"center":{"kind":"panel","name":"News"}}
        }]}),
    );
    let mut draft = open(PresetMode::Manual, input.clone(), &[]).unwrap();
    for name in ["Other", "First"] {
        draft
            .apply_window(
                WindowOp::Rename {
                    id: FIRST,
                    name: Some(name.into()),
                },
                AREA.gap,
                1.,
            )
            .unwrap();
    }
    assert!(!draft.is_changed());
    assert_eq!(draft.snapshot(), input);
    assert!(draft.sections().changed.is_empty());
}

/// A live AUTO move during editing must not mask a newly committed shared layout.
#[test]
fn auto_layout_change_replaces_only_the_initiating_owners_window_override() {
    let d = separate(PresetMode::Auto);
    let initial = d.snapshot();
    let mut draft = open(PresetMode::Auto, initial.clone(), &[]).unwrap();
    draft
        .apply_window(
            WindowOp::Rename {
                id: FIRST,
                name: Some("Shared".into()),
            },
            AREA.gap,
            1.,
        )
        .unwrap();
    let mut live = initial;
    let mut stale = live["auto_windows"].clone();
    *stale.pointer_mut("/windows/0/rect/x").unwrap() = json!(245);
    live.insert("windows".into(), stale);
    draft.sections().merge_into(&mut live).unwrap();
    assert!(!live.contains_key("windows"));
    let saved = EditView::read(PresetMode::Auto, &live).unwrap();
    assert_eq!(
        saved.windows.unwrap().get(FIRST).unwrap().name.as_deref(),
        Some("Shared")
    );
}
