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
