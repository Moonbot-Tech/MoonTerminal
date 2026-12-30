//! Library and placement history travel together while live definitions stay untouched.

use super::*;
use crate::config::presets::{
    actions::{ButtonAction, WindowAction},
    library::{Button, Figure, Library, LibraryId, OwnBlock},
    sections::blocks::TableCores,
};

/// An independent caption makes accidental aliasing observable.
fn button(label: &str) -> OwnBlock {
    OwnBlock::Button(Button {
        action: Some(ButtonAction::Window(WindowAction::Analytics)),
        label: Some(label.into()),
        ..Default::default()
    })
}

/// Resolve the actual identity written to the dock's setting.
fn id(draft: &Draft, name: &str) -> LibraryId {
    draft.view().blocks.entries[name]
        .library_id()
        .expect("link")
}

/// Restoring a saved scene must not need a global library or allocate a new identity.
fn restart(draft: &Draft) -> Draft {
    serde_json::from_slice(&serde_json::to_vec(draft).unwrap()).expect("restore")
}

/// A provisional placeholder can be undone after removing its last placement. An
/// assigned action, in contrast, is a reusable card even if it is not placed anywhere.
#[test]
fn removing_the_last_new_blank_button_reclaims_its_definition_and_undo_restores_it() {
    let library = Library::default();
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        let mut draft = open(mode, Sections::new(), &[]).unwrap();
        let name = draft.apply(EditOp::Add(K::Button), AREA).unwrap().name;
        let key = id(&draft, &name);
        let link = draft
            .apply(EditOp::Link(K::Button, key), AREA)
            .unwrap()
            .name;
        draft.apply(EditOp::Remove(link), AREA).unwrap();
        assert!(draft.own(&library, key).is_some());
        draft.apply(EditOp::Remove(name.clone()), AREA).unwrap();
        assert_eq!(draft.library(&library).unwrap(), library);
        assert!(!draft.library_changed());
        let mut draft = restart(&draft);
        assert!(draft.undo());
        assert_eq!(id(&draft, &name), key);
        draft.change_own(&library, key, button("Keep")).unwrap();
        draft.apply(EditOp::Remove(name), AREA).unwrap();
        assert_eq!(
            draft.library(&library).unwrap().get(key),
            Some(&button("Keep"))
        );
    }
}

/// Deleting a place cannot delete the entry. Duplicating the same link must fork its content.
#[test]
fn own_copy_link_and_delete_are_distinct_undo_steps() {
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        let mut library = Library::default();
        let original = library.add(button("One")).unwrap();
        let mut draft = open(mode, Sections::new(), &[]).unwrap();
        let put = EditOp::Link(K::Button, original);
        let first = draft
            .apply_in(&library, put.clone(), AREA, |_| None)
            .unwrap()
            .name;
        let second = draft.apply_in(&library, put, AREA, |_| None).unwrap().name;
        let third = draft
            .apply_in(&library, EditOp::Duplicate(first.clone()), AREA, |_| None)
            .unwrap()
            .name;
        let fork = id(&draft, &third);
        assert_ne!(fork, original);
        assert_eq!(id(&draft, &second), original);
        draft.change_own(&library, original, button("Two")).unwrap();
        assert_eq!(draft.own(&library, original), Some(&button("Two")));
        assert_eq!(draft.own(&library, fork), Some(&button("One")));
        assert_eq!(library.get(original), Some(&button("One")));
        assert!(library.get(fork).is_none());
        draft.apply(EditOp::Remove(first.clone()), AREA).unwrap();
        assert!(draft.own(&library, original).is_some());
        draft.delete_own(&library, original).unwrap();
        let mut draft = restart(&draft);
        assert_eq!(draft.view().dock.panel_names(), [third.as_str()]);
        assert!(draft.own(&library, original).is_none());
        assert!(draft.undo());
        assert_eq!(draft.own(&library, original), Some(&button("Two")));
        assert!(draft.view().dock.panel_names().contains(&second));
        assert!(draft.undo());
        assert!(draft.view().dock.panel_names().contains(&first));
        assert!(draft.redo() && draft.redo());
        let published = draft.library(&library).unwrap();
        assert!(published.get(original).is_none());
        assert_eq!(published.get(fork), Some(&button("One")));
        assert_eq!(library.entries().count(), 1);
    }
}

/// A resumed edit may add its own tile, but cannot recreate a button since removed elsewhere.
#[test]
fn old_draft_never_resurrects_a_peer_deletion() {
    let mut library = Library::default();
    let removed = library.add(button("One")).unwrap();
    let mut draft = one("Log");
    draft
        .apply_in(&library, EditOp::Link(K::Button, removed), AREA, |_| None)
        .unwrap();
    draft.change_own(&library, removed, button("Two")).unwrap();
    let tile = draft.apply(EditOp::Add(K::Tile), AREA).unwrap().name;
    let new_id = id(&draft, &tile);
    let mut draft = restart(&draft);
    let deleted = library.delete(removed).unwrap();
    draft
        .refresh_library(&library)
        .expect("resume against current profile");
    assert!(draft.block_state("Button").is_none());
    assert!(draft.block_state(&tile).is_some());
    let other = library.add(button("Another")).unwrap();
    assert!(draft.own(&library, removed).is_none());
    assert!(draft.undo() && draft.undo());
    assert!(draft.block_state("Button").is_none());
    assert!(draft.own(&library, removed).is_none());
    assert!(draft.redo() && draft.redo());
    assert!(draft.block_state("Button").is_none());
    let saved = draft.library(&library).unwrap();
    assert!(saved.get(removed).is_none());
    assert_eq!(saved.get(other), Some(&button("Another")));
    assert!(
        matches!(saved.get(new_id), Some(OwnBlock::Tile(tile)) if tile.cores == TableCores::All && matches!(tile.figure, Figure::Report { .. }))
    );
    library.restore(deleted).unwrap();
    draft.refresh_library(&library).expect("global delete undo");
    assert_eq!(id(&draft, "Button"), removed);
    assert_eq!(draft.own(&library, removed), Some(&button("Two")));
    assert_eq!(id(&draft, &tile), new_id);
}

/// A kept draft can still undo and redo its own edits after a different preset publishes.
#[test]
fn peer_save_rebases_both_sides_of_the_history_without_losing_layout() {
    let mut live = Library::default();
    let key = live.add(button("Initial")).unwrap();
    let mut local = one("Log");
    let mut other = one("Orders");
    local
        .apply_in(&live, EditOp::Link(K::Button, key), AREA, |_| None)
        .unwrap();
    for label in ["Local A", "Local B", "Local C"] {
        local.change_own(&live, key, button(label)).unwrap();
    }
    assert!(local.undo());
    other.change_own(&live, key, button("Published")).unwrap();
    let published = other.library(&live).unwrap();
    let mut local = restart(&local);
    local.refresh_library(&published).unwrap();
    let mut local = restart(&local);
    for (undo, expected) in [
        (true, "Local A"),
        (true, "Published"),
        (false, "Local A"),
        (false, "Local B"),
        (false, "Local C"),
    ] {
        assert!(if undo { local.undo() } else { local.redo() });
        assert_eq!(
            local.library(&published).unwrap().get(key),
            Some(&button(expected))
        );
        assert_eq!(id(&local, "Button"), key);
        assert!(local.block_state("Log").is_some());
    }
    local
        .apply_in(&published, EditOp::Add(K::Tile), AREA, |_| None)
        .unwrap();
    local.change_own(&published, key, button("Last")).unwrap();
    let last = local.library(&published).unwrap();
    assert_eq!(last.get(key), Some(&button("Last")));
    assert_eq!(last.entries().count(), 2);
    other.refresh_library(&published).unwrap();
    assert!(
        !other.library_changed(),
        "identical changes must not mask a later publication"
    );
    assert_eq!(other.own(&last, key), Some(&button("Last")));
}

/// Matching the published value must consume a redundant undo step on either side of the cursor.
#[test]
fn peer_matching_a_history_step_never_leaves_a_blank_undo_or_redo() {
    let mut live = Library::default();
    let key = live.add(button("Initial")).unwrap();
    let mut local = one("Log");
    local.apply(EditOp::Add(K::Orders), AREA).unwrap();
    local.change_own(&live, key, button("Published")).unwrap();
    local.change_own(&live, key, button("Next")).unwrap();
    let mut redo = restart(&local);
    assert!(redo.undo() && redo.undo());
    live.change(key, button("Published")).unwrap();
    local.refresh_library(&live).unwrap();
    assert!(local.undo());
    assert_eq!(local.own(&live, key), Some(&button("Published")));
    assert!(local.undo());
    assert!(local.block_state("Orders").is_none());
    redo.refresh_library(&live).unwrap();
    assert!(redo.redo());
    assert_eq!(redo.own(&live, key), Some(&button("Next")));
    assert!(!redo.redo());
}

/// Typing a new caption in the same gesture as a new command must work in both editors.
#[test]
fn action_replacement_preserves_only_an_explicitly_new_label() {
    let mut live = Library::default();
    let key = live.add(button("Initial")).unwrap();
    for (label, expected) in [("Initial", None), ("Chosen", Some("Chosen"))] {
        let mut next = button(label);
        let OwnBlock::Button(config) = &mut next else {
            unreachable!()
        };
        config.action = Some(ButtonAction::Window(WindowAction::Settings));
        let mut local = one("Log");
        local.change_own(&live, key, next.clone()).unwrap();
        let mut direct = live.clone();
        direct.change(key, next).unwrap();
        let Some(OwnBlock::Button(updated)) = local.own(&live, key) else {
            panic!("button lost")
        };
        assert_eq!(updated.label.as_deref(), expected);
        assert_eq!(local.own(&live, key), direct.get(key));
    }
}

/// Refusals distinguish a missing row, a protected profile, invalid input and a full library.
#[test]
fn library_refusals_keep_their_reason_and_preserve_the_draft() {
    use crate::config::presets::{MAX_PRESET_BYTES, library::LibraryIssue};
    let mut live = Library::default();
    let key = live.add(button("Existing")).unwrap();
    let mut draft = one("Log");
    let original = draft.snapshot();
    assert_eq!(
        draft.change_own(&live, key, button(&"a".repeat(65))),
        Err(Refusal::Library(LibraryIssue::Invalid))
    );
    live.delete(key).unwrap();
    assert_eq!(
        draft.delete_own(&live, key),
        Err(Refusal::Library(LibraryIssue::Missing))
    );
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("bad.json");
    std::fs::write(&path, "{").unwrap();
    let protected = Library::load(&path);
    assert_eq!(
        draft.apply_in(&protected, EditOp::Add(K::Button), AREA, |_| None),
        Err(Refusal::Library(LibraryIssue::Protected))
    );
    let raw = json!({"format":1,"entries":["x".repeat(MAX_PRESET_BYTES - 40)]});
    let full = Library::parse(&raw.to_string()).unwrap().library;
    assert_eq!(
        draft.apply_in(&full, EditOp::Add(K::Button), AREA, |_| None),
        Err(Refusal::Library(LibraryIssue::Full))
    );
    assert_eq!(draft.snapshot(), original);
    assert!(!draft.library_changed());
}

/// A pure caption edit belongs to Cancel and history, never the preset's edited badge or Reset.
#[test]
fn reset_preserves_library_edits_and_clears_only_the_layout() {
    let mut library = Library::default();
    let key = library.add(button("Before")).unwrap();
    let mut draft = one("Log");
    draft.change_own(&library, key, button("After")).unwrap();
    assert!(!draft.is_changed());
    assert!(draft.library_changed());
    draft.apply(EditOp::Add(K::Orders), AREA).unwrap();
    draft
        .apply(EditOp::Replace(draft.start().clone()), AREA)
        .unwrap();
    assert!(!draft.is_changed());
    let mut draft = restart(&draft);
    assert_eq!(draft.own(&library, key), Some(&button("After")));
    assert!(draft.undo() && draft.undo() && draft.undo());
    assert!(!draft.library_changed());
    assert_eq!(draft.own(&library, key), Some(&button("Before")));
}

/// Mixing place removal, duplication, edits and deletion must preserve each historical id.
#[test]
fn seeded_library_history_replays_both_branches_after_restart() {
    let library = Library::default();
    let mut seed = 12039_u32;
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        let mut draft = open(mode, Sections::new(), &[]).unwrap();
        let snapshot = |d: &Draft| {
            (
                d.snapshot(),
                d.library(&library).unwrap().to_json().unwrap(),
            )
        };
        let mut history = vec![snapshot(&draft)];
        for step in 0..52 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let names = draft.view().dock.panel_names();
            let index = (seed >> 12) as usize % names.len().max(1);
            let result = if let Some(name) = names.get(index) {
                let key = id(&draft, name);
                match (seed >> 8) % 6 {
                    0 => draft.apply(EditOp::Remove(name.clone()), AREA).map(drop),
                    1 => draft.apply(EditOp::Duplicate(name.clone()), AREA).map(drop),
                    2 => draft.delete_own(&library, key),
                    3 => draft.apply(EditOp::Link(K::Button, key), AREA).map(drop),
                    _ => draft.change_own(&library, key, button(&format!("Choice {step}"))),
                }
            } else {
                draft.apply(EditOp::Add(K::Button), AREA).map(drop)
            };
            result.expect("valid gesture");
            history.push(snapshot(&draft));
        }
        let mut draft = restart(&draft);
        for expected in history.iter().rev().skip(1) {
            assert!(draft.undo());
            assert_eq!(snapshot(&draft), *expected);
        }
        assert!(!draft.undo());
        let mut draft = restart(&draft);
        for expected in history.iter().skip(1) {
            assert!(draft.redo());
            assert_eq!(snapshot(&draft), *expected);
        }
        assert!(!draft.redo());
    }
}
