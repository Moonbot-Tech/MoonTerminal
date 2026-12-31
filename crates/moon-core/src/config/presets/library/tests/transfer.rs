//! Transfers carry only placed definitions. The receiving profile alone assigns their ids.

use super::*;
use crate::config::presets::{
    Area, Draft, EditOp, Preset, PresetMode, PresetState, Sections, ids::BlockKind,
    sections::blocks::BlocksSection, user,
};

/// Link the same definition twice to distinguish entry counts from placement counts.
fn linked(library: &Library, tile: LibraryId, button: LibraryId, mode: PresetMode) -> Preset {
    let area = Area {
        size: [1100., 600.],
        gap: 8.,
    };
    let mut preset = user::snapshot("Custom", mode, Sections::new()).unwrap();
    let mut draft = Draft::open(
        preset.clone(),
        &[],
        37,
        Default::default(),
        Default::default(),
    )
    .unwrap();
    for (kind, id) in [
        (BlockKind::Tile, tile),
        (BlockKind::Button, button),
        (BlockKind::Tile, tile),
    ] {
        draft
            .apply_in(library, EditOp::Link(kind, id), area, |_| None)
            .unwrap();
    }
    draft.sections().merge_into(&mut preset.sections).unwrap();
    preset
}

/// A splitter drag remembers just the dock. Its block links still come from the
/// definition, so every deleted tab must disappear even with a sparse memory.
#[test]
fn deletion_prunes_the_remembered_dock_using_inherited_links() {
    use crate::config::presets::PresetTopology;
    for (mode, key) in [
        (PresetMode::Manual, "manual_dock"),
        (PresetMode::Auto, "auto_dock"),
    ] {
        let mut library = Library::default();
        let tile = library.add(profit(TableCores::All)).unwrap();
        let button = library.add(button(KeySlot::CancelBuy)).unwrap();
        let user = linked(&library, tile, button, mode);
        let id = user.id.clone();
        let mut state = PresetState::default();
        state.remember(
            "UNIT_01",
            &id,
            Sections::from([(key.into(), user.sections[key].clone())]),
        );
        state.users.push(user);
        let undo = library.delete(tile).unwrap();
        state.library = library.into();
        let names = |state: &PresetState| {
            let sections = state.resolved("UNIT_01", &id, |_| Sections::new());
            PresetTopology::deserialize(&sections[key])
                .unwrap()
                .panel_names()
        };
        assert_eq!(names(&state), ["Button"]);
        assert!(!state.is_edited("UNIT_01", &id, |_| Sections::new()));
        std::sync::Arc::make_mut(&mut state.library)
            .restore(undo)
            .unwrap();
        assert_eq!(names(&state).len(), 3);
    }
}

/// An existing equal button remains shared while an explicitly pinned tile becomes portable.
#[test]
fn export_import_restart_remaps_only_used_latest_cards() {
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("share.json");
        let mut from = Library::default();
        let tile = from.add(profit(TableCores::Uids(vec![938773]))).unwrap();
        let key = from.add(button(KeySlot::CancelBuy)).unwrap();
        let preset = linked(&from, tile, key, mode);
        let mut changed = button(KeySlot::PanicSell);
        if let OwnBlock::Button(b) = &mut changed {
            b.label = Some("Revised".into());
        }
        from.change(key, changed.clone()).unwrap();
        from.add(button(KeySlot::CancelBuy)).unwrap();
        let exported = user::export_with_library(&path, &preset, &from).unwrap();
        assert_eq!((exported.blocks, exported.own), (3, 2));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("Revised"));
        for private in ["938773", "Exit", &tile.0.to_string(), &key.0.to_string()] {
            assert!(!text.contains(private));
        }
        let (incoming, widened) = user::read_import(&path).unwrap();
        assert_eq!(widened.len(), 2);
        let mut target = PresetState::default();
        let existing = std::sync::Arc::make_mut(&mut target.library)
            .add(changed)
            .unwrap();
        let (local, facts) = target.prepare_import(incoming, &["Custom".into()]).unwrap();
        assert_ne!(local.id, preset.id);
        assert_eq!(facts.own, 2);
        assert_eq!(target.library.entries().count(), 2);
        assert_eq!(target.users.len(), 1);
        assert!(target.imported.contains(&local.id));
        let restored = Library::parse(&target.library.to_json().unwrap())
            .unwrap()
            .library;
        let stored = to_local(&local);
        let layer = if mode == PresetMode::Manual {
            "blocks"
        } else {
            "auto_blocks"
        };
        let settings = BlocksSection::deserialize(&stored.sections[layer]).unwrap();
        assert_eq!(settings.entries["Button"].library_id(), Some(existing));
        let tiles: Vec<_> = settings
            .entries
            .iter()
            .filter(|(k, _)| k.starts_with("Tile"))
            .map(|(_, v)| v.library_id().unwrap())
            .collect();
        assert_eq!(tiles.len(), 2);
        assert_eq!(tiles[0], tiles[1]);
        assert_ne!(tiles[0], tile);
        assert_eq!(restored.get(tiles[0]), Some(&profit(TableCores::All)));
        let (incoming, _) = user::read_import(&path).unwrap();
        target.prepare_import(incoming, &[]).unwrap();
        assert_eq!(target.library.entries().count(), 2);
        assert_eq!(target.library_uses(existing, None), 2);
    }
}

/// A file with no placements cannot smuggle an unrelated foreign definition into local storage.
#[test]
fn unattached_transfer_section_is_rejected_even_without_any_placements() {
    let mut preset = user::snapshot("Custom", PresetMode::Manual, Sections::new()).unwrap();
    preset.sections.insert(
        "own_blocks".into(),
        json!({
            "00000000-0000-4000-8000-000000000033":{"block":profit(TableCores::Uids(vec![938773]))}
        }),
    );
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("share.json");
    let mut envelope: Value =
        serde_json::from_str(&crate::config::presets::to_json(&preset)).unwrap();
    envelope["format"] = json!(7);
    std::fs::write(&path, envelope.to_string()).unwrap();
    assert!(user::read_import(&path).is_err());
    let mut target = PresetState::default();
    assert!(target.add_user(root.path(), preset, &[], true).is_err());
    assert!(target.users.is_empty());
}

/// An unknown definition can return on a reader upgrade. Its layout must survive edits today.
#[test]
fn unreadable_card_keeps_dock_and_history_but_cannot_be_edited() {
    let mut library = Library::default();
    let tile = library.add(profit(TableCores::All)).unwrap();
    let key = library.add(button(KeySlot::CancelBuy)).unwrap();
    let preset = linked(&library, tile, key, PresetMode::Manual);
    let mut draft = Draft::open(
        preset.clone(),
        &[],
        37,
        Default::default(),
        Default::default(),
    )
    .unwrap();
    draft
        .change_own(&library, key, button(KeySlot::PanicSell))
        .unwrap();
    let mut raw: Value = serde_json::from_str(&library.to_json().unwrap()).unwrap();
    raw["entries"][1]["block"]["kind"] = json!("future");
    let mut current = Library::parse(&raw.to_string()).unwrap().library;
    assert_eq!(current.skipped_count(), 1);
    let mut projected = preset.sections.clone();
    current.prune(&mut projected);
    assert_eq!(projected, preset.sections);
    draft.refresh_library(&current).unwrap();
    assert!(draft.block_state("Button").is_some());
    assert!(draft.own(&current, key).is_none());
    assert!(draft.delete_own(&current, key).is_err());
    draft
        .change_own(&current, tile, profit(TableCores::Active))
        .unwrap();
    let saved = draft
        .library(&current)
        .expect("a damaged peer cannot veto a healthy change");
    assert_eq!(saved.get(tile), Some(&profit(TableCores::Active)));
    let snapshot: Value = serde_json::from_str(&saved.to_json().unwrap()).unwrap();
    assert_eq!(snapshot["entries"][1], raw["entries"][1]);
    assert!(draft.undo());
    assert!(draft.undo());
    assert!(draft.block_state("Button").is_some());
    current.change(tile, profit(TableCores::Active)).unwrap();
    assert!(current.to_json().unwrap().contains("future"));
    draft.refresh_library(&library).unwrap();
    assert_eq!(draft.own(&library, key), Some(&button(KeySlot::CancelBuy)));
}

/// A local definition contains references without transporting a second source of truth.
fn to_local(preset: &Preset) -> Preset {
    use crate::config::presets::{parse_local_preset, to_json};
    let text = to_json(preset);
    assert!(!text.contains("Revised") && !text.contains("widened"));
    parse_local_preset(&text).unwrap()
}

/// A malicious foreign link cannot borrow an existing local command or add unreferenced cards.
#[test]
fn foreign_bare_id_and_wrong_kind_are_refused_before_any_mutation() {
    let mut library = Library::default();
    let tile = library.add(profit(TableCores::All)).unwrap();
    let key = library.add(button(KeySlot::PanicSell)).unwrap();
    let preset = linked(&library, tile, key, PresetMode::Manual);
    let mut target = PresetState {
        library: library.clone().into(),
        ..Default::default()
    };
    let before = target.clone();
    assert!(target.prepare_import(preset.clone(), &[]).is_err());
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("share.json");
    user::export_with_library(&path, &preset, &library).unwrap();
    let (mut foreign, _) = user::read_import(&path).unwrap();
    let mut map = foreign
        .sections
        .get_mut("own_blocks")
        .unwrap()
        .as_object_mut()
        .unwrap()
        .values_mut();
    let first = map.next().unwrap();
    std::mem::swap(first, map.next().unwrap());
    assert!(target.prepare_import(foreign, &[]).is_err());
    assert_eq!(target, before);
}

/// Stale saved settings never re-export a deleted card even when their definition is unchanged.
#[test]
fn deleted_cards_disappear_from_memory_reset_and_portable_layouts() {
    let mut library = Library::default();
    let tile = library.add(profit(TableCores::All)).unwrap();
    let key = library.add(button(KeySlot::CancelBuy)).unwrap();
    let preset = linked(&library, tile, key, PresetMode::Manual);
    let mut state = PresetState::default();
    state.users.push(preset.clone());
    state.remember("A", &preset.id, preset.sections.clone());
    library.delete(tile).unwrap();
    state.library = Library::parse(&library.to_json().unwrap())
        .unwrap()
        .library
        .into();
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("share.json");
    let facts = user::export_with_library(&path, &preset, &state.library).unwrap();
    assert_eq!((facts.blocks, facts.own), (1, 1));
    for projection in [
        state.resolved("A", &preset.id, |_| Sections::new()),
        state.reset("A", &preset.id, |_| Sections::new()),
        user::read_import(&path).unwrap().0.sections,
    ] {
        let tree = crate::config::presets::PresetTopology::deserialize(&projection["manual_dock"])
            .unwrap();
        assert_eq!(tree.panel_names(), ["Button"]);
        assert!(!serde_json::to_string(&projection).unwrap().contains("Tile"));
    }
}

/// A file containing only row references must carry exactly one command per definition.
/// A bare id or a lower file number cannot designate an existing local command.
#[test]
fn own_row_buttons_travel_as_definitions_and_bind_only_after_import() {
    use crate::config::presets::{
        SectionCodec,
        edit::bars::{self as edit, BarOp, Source},
        sections::bars::{self, BarId, BarsSection},
    };
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        let mut library = Library::default();
        let card = button(KeySlot::CancelBuy);
        let id = library.add(card.clone()).unwrap();
        let mut rows = bars::derive(&|_| false, 3, 0);
        for (i, row) in [BarId::Header, BarId::Trading, BarId::Chart]
            .into_iter()
            .enumerate()
        {
            edit::apply(
                &mut rows,
                &BarOp::Place {
                    source: Source::Button(id),
                    index: if i == 0 { 3 } else { 0 },
                    row,
                },
                i as u64 + 9,
            )
            .unwrap();
        }
        let name = bars::for_mode(mode).key();
        let preset = user::snapshot(
            "Buttons",
            mode,
            Sections::from([(name.into(), json!(rows))]),
        )
        .unwrap();
        let mut target = PresetState::default();
        let local = std::sync::Arc::make_mut(&mut target.library)
            .add(card.clone())
            .unwrap();
        let before = target.clone();
        assert!(target.prepare_import(preset.clone(), &[]).is_err());
        assert_eq!(target, before);
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("share.json");
        let facts = user::export_with_library(&path, &preset, &library).unwrap();
        // Four required controls and two reachable copies. The chart-only placement
        // survives for a future chart but has no host in this file.
        assert_eq!((facts.buttons, facts.own), (6, 1));
        let wire = std::fs::read_to_string(&path).unwrap();
        assert!(!wire.contains(&id.0.to_string()));
        let mut file: Value = serde_json::from_str(&wire).unwrap();
        assert_eq!(file["format"], json!(7));
        file["format"] = json!(4);
        assert!(crate::config::presets::parse_local_preset(&file.to_string()).is_err());
        let (incoming, _) = user::read_import(&path).unwrap();
        let mut wrong = incoming.clone();
        wrong
            .sections
            .get_mut("own_blocks")
            .unwrap()
            .as_object_mut()
            .unwrap()
            .values_mut()
            .next()
            .unwrap()["block"] = json!(profit(TableCores::All));
        assert!(target.prepare_import(wrong, &[]).is_err());
        assert_eq!(target, before);
        let (imported, count) = target.prepare_import(incoming, &[]).unwrap();
        assert_eq!((count.buttons, count.own), (6, 1));
        let persisted = to_local(&imported);
        let assigned = BarsSection::deserialize(&persisted.sections[name]).unwrap();
        let ids = assigned
            .items()
            .filter_map(|(_, item)| item.library_id())
            .collect::<Vec<_>>();
        assert_eq!(ids, [local, local, local]);
        assert_eq!(target.library_uses(local, None), 1);
        let removed = std::sync::Arc::make_mut(&mut target.library)
            .delete(local)
            .unwrap();
        let mut projected = persisted.sections.clone();
        target.library.prune(&mut projected);
        assert_eq!(
            BarsSection::deserialize(&projected[name]).unwrap(),
            bars::derive(&|_| false, 3, 0)
        );
        std::sync::Arc::make_mut(&mut target.library)
            .restore(removed)
            .unwrap();
        let again = user::export_with_library(&path, &persisted, &target.library).unwrap();
        assert_eq!(again.own, 1);
    }
}

/// Even a journal with no dock settings must protect a linked row and schedule its refresh
/// on deletion. One definition in the live rows of two modes has two preset owners.
#[test]
fn own_live_rows_alone_affect_usage_format_and_removal() {
    use crate::config::presets::{
        edit::bars::{self as edit, BarOp, Source},
        sections::bars::{self, BarId},
    };
    let mut state = PresetState::default();
    let key = std::sync::Arc::make_mut(&mut state.library)
        .add(button(KeySlot::CancelBuy))
        .unwrap();
    let mut rows = bars::derive(&|_| false, 4, 0);
    edit::apply(
        &mut rows,
        &BarOp::Place {
            source: Source::Button(key),
            row: BarId::Trading,
            index: 0,
        },
        11,
    )
    .unwrap();
    state.group_mut("UNIT_01").live_manual.bars = Some(rows.clone());
    state.live_auto.bars = Some(rows);
    assert_eq!(state.wire_format(), 7);
    assert_eq!(state.library_uses(key, None), 2);
    let deleted = std::sync::Arc::make_mut(&mut state.library)
        .delete(key)
        .unwrap();
    assert!(state.refresh_removed_blocks());
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        assert!(state.needs_prune("UNIT_01", mode));
    }
    std::sync::Arc::make_mut(&mut state.library)
        .restore(deleted)
        .unwrap();
    assert!(state.refresh_removed_blocks());
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        assert!(!state.needs_prune("UNIT_01", mode));
    }
}

/// Count editable placements in the serialized section, not individual F and S cells,
/// pinned chrome, missing definitions or controls that have no enabled host.
#[test]
fn export_counts_reachable_row_placements_after_omissions() {
    use crate::config::presets::{
        SectionCodec,
        edit::bars::{self as edit, BarOp, Source},
        sections::bars::{self, BarId, PlaceId},
    };
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("share.json");
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        let mut library = Library::default();
        let id = library.add(button(KeySlot::CancelBuy)).unwrap();
        let mut rows = bars::derive(
            &|k| {
                matches!(
                    k,
                    "header.clock" | "chart.coin_search" | "panels.detects_gear"
                )
            },
            6,
            2,
        );
        edit::apply(
            &mut rows,
            &BarOp::SetCount {
                place: PlaceId("trading.sell_buttons".into()),
                count: 0,
            },
            1,
        )
        .unwrap();
        for (i, source) in [
            Source::Duplicate(PlaceId("header.clock".into())),
            Source::Button(id),
        ]
        .into_iter()
        .enumerate()
        {
            edit::apply(
                &mut rows,
                &BarOp::Place {
                    source,
                    row: BarId::Trading,
                    index: 0,
                },
                i as u64 + 1,
            )
            .unwrap();
        }
        let name = bars::for_mode(mode).key();
        let preset = user::snapshot(
            "Controls",
            mode,
            Sections::from([(name.into(), json!(rows))]),
        )
        .unwrap();
        let first = user::export_with_library(&path, &preset, &library).unwrap();
        assert_eq!((first.buttons, first.own), (7, 1));
        library.delete(id).unwrap();
        let second = user::export_with_library(&path, &preset, &library).unwrap();
        assert_eq!((second.buttons, second.own), (6, 0));
        let (file, _) = user::read_import(&path).unwrap();
        assert!(!Library::has_links(&file));
        assert_eq!(
            user::export_with_library(&path, &file, &library).unwrap(),
            second
        );
        let empty = user::snapshot("Inherited", mode, Sections::new()).unwrap();
        assert_eq!(
            user::export_with_library(&path, &empty, &library)
                .unwrap()
                .buttons,
            0
        );
    }
}

/// The original profile keeps its private panel name. The share carries the header switch,
/// every row and all other portable fields, with new preset and library identities.
#[test]
fn a_new_file_can_travel_between_profiles_with_every_row_and_count() {
    use crate::config::{
        UiThemeMode,
        presets::{
            SectionCodec,
            edit::{
                Source as Card,
                bars::{BarOp, Source},
            },
            sections::{
                bars::{self, BarId, BarsSection, Item, PlaceId},
                blocks::BlockEntry,
                look::LookSection,
            },
            to_json,
        },
    };
    let area = Area {
        size: [1700., 970.],
        gap: 6.,
    };
    let reopen = |p: &Preset| {
        let root = tempfile::tempdir().unwrap();
        let path = user::file(root.path(), &p.id).unwrap();
        std::fs::write(&path, to_json(p)).unwrap();
        let mut state = PresetState::default();
        state.load_users(root.path());
        assert_eq!(state.users.len(), 1);
        state.users.pop().unwrap()
    };
    for (mode, layer) in [
        (PresetMode::Manual, "blocks"),
        (PresetMode::Auto, "auto_blocks"),
    ] {
        let mut library = Library::default();
        let command = button(KeySlot::OrderSize(2));
        let id = library.add(command.clone()).unwrap();
        let key = bars::for_mode(mode).key();
        let initial = Sections::from([(key.into(), json!(bars::derive(&|_| true, 4, 5)))]);
        let mut original = user::snapshot("Custom rows", mode, initial).unwrap();
        let number =
            |p: &Preset| serde_json::from_str::<Value>(&to_json(p)).unwrap()["format"].clone();
        assert_eq!(number(&original), json!(4));
        let mut draft = Draft::open(
            original.clone(),
            &[],
            77,
            Default::default(),
            Default::default(),
        )
        .unwrap();
        draft
            .apply(
                EditOp::Look(LookSection::new(Some(UiThemeMode::Graphite), Some(125))),
                area,
            )
            .unwrap();
        let mut themed = original.clone();
        draft.sections().merge_into(&mut themed.sections).unwrap();
        assert_eq!(number(&themed), json!(6));
        let name = draft
            .apply(EditOp::Add(BlockKind::Buttons), area)
            .unwrap()
            .name;
        draft
            .apply(
                EditOp::SetBlock {
                    name: name.clone(),
                    entry: Box::new(BlockEntry {
                        label: Some("Quick".into()),
                        header: Some(true),
                        ..Default::default()
                    }),
                },
                area,
            )
            .unwrap();
        for row in [BarId::Trading, BarId::Panel(name.clone())] {
            draft
                .apply_in(
                    &library,
                    EditOp::ButtonToRow {
                        source: Card::Library(BlockKind::Button, id),
                        row,
                        index: 0,
                    },
                    area,
                    |_| None,
                )
                .unwrap();
        }
        let copy = draft
            .apply(
                EditOp::Bars(BarOp::Place {
                    source: Source::Duplicate(PlaceId("trading.sell_buttons".into())),
                    row: BarId::Panel(name.clone()),
                    index: 1,
                }),
                area,
            )
            .unwrap();
        draft
            .apply(
                EditOp::Bars(BarOp::SetCount {
                    place: PlaceId(copy.name),
                    count: 2,
                }),
                area,
            )
            .unwrap();
        draft
            .save(area)
            .unwrap()
            .changes
            .merge_into(&mut original.sections)
            .unwrap();
        assert_eq!(number(&original), json!(7));
        let source = reopen(&original);
        let mut expected = source.sections.clone();
        let entry = expected.get_mut(layer).unwrap()["entries"][&name]
            .as_object_mut()
            .unwrap();
        assert_eq!(entry.remove("label"), Some(json!("Quick")));
        assert_eq!(entry.get("header"), Some(&json!(true)));
        let wire = tempfile::tempdir().unwrap();
        let file = wire.path().join("share.json");
        let facts = user::export_with_library(&file, &source, &library).unwrap();
        assert!(!std::fs::read_to_string(&file).unwrap().contains("Quick"));
        let (portable, widened) = user::read_import(&file).unwrap();
        assert!(widened.is_empty());
        let mut target = PresetState::default();
        let (incoming, received) = target.prepare_import(portable, &[]).unwrap();
        assert_eq!(facts, received);
        let mut second = reopen(&incoming);
        assert_ne!(second.id, source.id);
        assert_eq!(second.name, source.name);
        assert_eq!(second.mode, mode);
        let local = Library::parse(&target.library.to_json().unwrap())
            .unwrap()
            .library;
        let mut actual = BarsSection::deserialize(&second.sections[key]).unwrap();
        let assigned = actual.buttons().collect::<Vec<_>>();
        assert_eq!(assigned.len(), 2);
        assert_eq!(assigned[0], assigned[1]);
        assert_ne!(assigned[0], id);
        assert_eq!(local.get(assigned[0]), Some(&command));
        for item in actual.0.values_mut().flatten() {
            if let Item::Button { library, .. } = item {
                *library = id;
            }
        }
        second.sections.insert(key.into(), json!(actual));
        assert_eq!(second.sections, expected);
    }
}

/// Disabled windows keep transferable definitions but grant no visible control.
/// The wire version is the highest required by the actual contents in either mode.
#[test]
fn secondary_panel_transfers_keep_their_links_and_require_the_highest_format() {
    use crate::config::{
        UiThemeMode,
        layout::GeomRect,
        presets::{
            DockEngine, PresetNode, PresetTopology, PresetWindow, WindowsSection,
            edit::bars::{self as edit, BarOp, Source},
            sections::{
                bars::{self, BarId, BarsSection},
                look::LookSection,
            },
            to_json,
        },
    };
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("shared.json");
    for (mode, dock_key, windows_key, bars_key) in [
        (PresetMode::Manual, "manual_dock", "windows", "bars"),
        (PresetMode::Auto, "auto_dock", "auto_windows", "auto_bars"),
    ] {
        let mut library = Library::default();
        let card = button(KeySlot::OrderSize(4));
        let link = library.add(card.clone()).unwrap();
        let mut rows = bars::derive(&|_| false, 2, 0);
        let mut preset = user::snapshot(
            "Secondary",
            mode,
            Sections::from([(bars_key.into(), json!(rows))]),
        )
        .unwrap();
        let format =
            |p: &Preset| serde_json::from_str::<Value>(&to_json(p)).unwrap()["format"].clone();
        assert_eq!(format(&preset), json!(4));
        let tree = PresetTopology {
            engine: Some(DockEngine::Editor),
            ..Default::default()
        };
        let mut child = PresetWindow {
            id: uuid::Uuid::from_u128(77),
            name: None,
            enabled: true,
            rect: GeomRect {
                x: 60,
                y: 40,
                w: 800,
                h: 600,
                maximized: false,
                fullscreen: false,
                display_uuid: None,
            },
            dock: PresetTopology {
                center: PresetNode::Tabs {
                    panels: vec!["Log".into(), "Buttons".into()],
                    active: Some("Log".into()),
                },
                ..tree.clone()
            },
        };
        let set = |p: &mut Preset, w: &PresetWindow| {
            p.sections.insert(
                windows_key.into(),
                json!(WindowsSection {
                    main: None,
                    windows: vec![w.clone()]
                }),
            );
        };
        preset.sections.insert(dock_key.into(), json!(tree));
        set(&mut preset, &child);
        edit::apply(
            &mut rows,
            &BarOp::CreatePanel {
                name: "Buttons".into(),
                source: Some(Source::Add("header.clock")),
            },
            21,
        )
        .unwrap();
        preset.sections.insert(bars_key.into(), json!(rows));
        assert_eq!(format(&preset), json!(5));
        preset.sections.insert(
            LookSection::key(mode).into(),
            json!(LookSection::new(Some(UiThemeMode::Graphite), Some(125))),
        );
        assert_eq!(format(&preset), json!(6));
        let panel = BarId::Panel("Buttons".into());
        edit::apply(
            &mut rows,
            &BarOp::Place {
                row: panel.clone(),
                index: 0,
                source: Source::Button(link),
            },
            22,
        )
        .unwrap();
        preset.sections.insert(bars_key.into(), json!(rows));
        for enabled in [true, false] {
            child.enabled = enabled;
            set(&mut preset, &child);
            assert_eq!(format(&preset), json!(7));
            let counts = user::export_with_library(&file, &preset, &library).unwrap();
            assert_eq!(counts.windows, usize::from(enabled));
            assert_eq!(counts.blocks, if enabled { 2 } else { 0 });
            assert_eq!(counts.buttons, if enabled { 6 } else { 4 });
            assert_eq!(counts.own, 1);
            let (portable, widened) = user::read_import(&file).unwrap();
            assert!(widened.is_empty());
            let mut profile = PresetState::default();
            let (copy, summary) = profile.prepare_import(portable, &[]).unwrap();
            assert_eq!(counts, summary);
            assert_eq!(copy.sections[windows_key], preset.sections[windows_key]);
            let rows = BarsSection::deserialize(&copy.sections[bars_key]).unwrap();
            let row = rows.row(&panel).unwrap();
            assert_eq!(row.len(), 2);
            let received = row[0].library_id().unwrap();
            assert_ne!(received, link);
            assert_eq!(profile.library.get(received), Some(&card));
            assert_eq!(row[1].key(), "header.clock");
        }
    }
}
