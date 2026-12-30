//! Staged definition, journal and independent live peer checks over an isolated profile.

use super::super::{PEER, SIZE, close, peers::peer};
use super::*;

/// A v1 extension stays on disk while editing. Done must not merge it back from the
/// old file when a tile raises the format number and requires a stricter reader.
#[test]
fn done_after_editing_a_v1_extension_reopens_the_definition_and_history() {
    use moon_core::config::presets::{Sections, user};
    use std::fs;
    run(
        concat!(
            module_path!(),
            "::done_after_editing_a_v1_extension_reopens_the_definition_and_history"
        ),
        |t| {
            let mut preset =
                user::snapshot("Previous", PresetMode::Manual, Sections::new()).unwrap();
            preset
                .sections
                .insert("future".into(), serde_json::json!({"old": true}));
            let root = paths::user_presets_dir();
            let id = t.backend.update(&mut t.cx, |b, _| {
                b.presets.add_user(&root, preset, &[], false).unwrap()
            });
            let path = user::file(&root, &id).unwrap();
            let before = fs::read(&path).unwrap();
            assert!(String::from_utf8_lossy(&before).contains("future"));
            t.choose(&id);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::Add(BlockKind::Tile));
            act(t, close);
            let state = load(t);
            assert!(state.drafts.get(&id, PresetMode::Manual).is_some());
            assert_eq!(fs::read(&path).unwrap(), before);
            t.backend.update(&mut t.cx, |b, _| b.presets = state);
            act(t, |s, w, c| open(s, Entry::Resume, w, c));
            act(t, save);
            let state = load(t);
            assert!(state.drafts.is_empty());
            let saved = &state.users.iter().find(|p| p.id == id).unwrap().sections;
            assert!(!saved.contains_key("future"));
            assert!(saved["blocks"]["entries"].get("Tile").is_some());
        },
    );
}

/// A deletion from another preset must not replay a peer's remembered controls.
#[test]
fn deleting_a_shared_button_keeps_another_windows_live_lite_edit() {
    run(
        concat!(
            module_path!(),
            "::deleting_a_shared_button_keeps_another_windows_live_lite_edit"
        ),
        |t| {
            let key = create(t, "First", None);
            let first = t
                .backend
                .read_with(&t.cx, |b, _| b.presets.active(GROUP, PresetMode::Manual));
            create(t, "Second", Some(key));
            t.open_peer(PEER, SIZE);
            peer(t, |s, w, c| {
                assert!(s.switch_preset(PresetMode::Manual, &first, w, c))
            });
            // A new blank preset need not include a Lite section. Leave the peer's
            // preset and return to it so there is a real older policy to replay.
            let second = t
                .backend
                .read_with(&t.cx, |b, _| b.presets.active(GROUP, PresetMode::Manual));
            for id in [&second, &first] {
                peer(t, |s, w, c| {
                    assert!(s.switch_preset(PresetMode::Manual, id, w, c))
                });
            }
            let local = t.backend.update(&mut t.cx, |b, cx| {
                let remembered = b.presets.resolved(PEER, &first, |_| Default::default());
                let saved: moon_core::config::presets::sections::lite::LiteSectionPayload =
                    serde_json::from_value(remembered["lite"].clone()).unwrap();
                assert_eq!(b.lite_cfg(PEER), saved.cfg);
                b.edit_lite(
                    PEER,
                    |cfg| {
                        cfg.on = !cfg.on;
                        cfg.size_buttons = 2;
                    },
                    cx,
                );
                assert_ne!(b.lite_cfg(PEER), saved.cfg);
                b.lite_cfg(PEER)
            });
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            act(t, |s, _, c| {
                s.editing
                    .as_ref()
                    .unwrap()
                    .update(c, |e, cx| e.delete_own(key, cx))
            });
            act(t, save);
            drain(t);
            peer(t, |s, _, c| {
                assert!(s.preset_pixels(c).0.panel_names().is_empty());
                assert_eq!(s.backend.read(c).lite_cfg(PEER), local);
            });
        },
    );
}

/// A saved placeholder without a picker card must be reclaimable by removing its
/// final placement. A different preset that still places it protects the definition.
#[test]
fn done_drops_only_the_last_placement_of_a_saved_unassigned_button() {
    run(
        concat!(
            module_path!(),
            "::done_drops_only_the_last_placement_of_a_saved_unassigned_button"
        ),
        |t| {
            act(t, |s, w, c| open(s, Entry::New { empty: true }, w, c));
            edit(t, EditOp::Add(BlockKind::Button));
            type_name(t, "First");
            act(t, save);
            let state = load(t);
            let first = state.active(GROUP, PresetMode::Manual);
            let key = Library::load(&paths::blocks_path())
                .entries()
                .next()
                .unwrap()
                .id;
            act(t, |s, w, c| open(s, Entry::New { empty: true }, w, c));
            edit(t, EditOp::Link(BlockKind::Button, key));
            type_name(t, "Second");
            act(t, save);
            drain(t);
            for last in [false, true] {
                if last {
                    t.choose(&first);
                }
                act(t, |s, w, c| open(s, Entry::Current, w, c));
                edit(t, EditOp::Remove("Button".into()));
                act(t, save);
                drain(t);
                let saved = Library::load(&paths::blocks_path());
                assert!(!saved.read_only());
                assert_eq!(saved.get(key).is_none(), last);
            }
        },
    );
}
