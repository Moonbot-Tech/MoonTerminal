//! File compatibility, selection memory and reversible workspace appearance.

use super::*;
use crate::config::presets::{
    Area, Draft, EditOp, LoadResult, PresetError, PresetState,
    drafts::{KeptDraft, definition_hash},
    edit::DraftRecord,
    ids::BlockKind,
    parse_local_preset, parse_preset, to_export_json, to_json, user,
};
use serde_json::json;

const AREA: Area = Area {
    size: [1100., 700.],
    gap: 8.,
};

/// Use the wire key of the target mode, including when deliberately crossing modes.
fn fields(mode: PresetMode, value: Value) -> Sections {
    Sections::from([(LookSection::key(mode).into(), value)])
}

/// Either spelling is inert in pre-appearance files. Only v1 allows other opaque extensions.
#[test]
fn legacy_look_keys_neither_select_a_theme_nor_reject_a_definition() {
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        for (version, sections) in [
            (1, Sections::from([("future".into(), json!({"look": 1}))])),
            (2, Sections::new()),
        ] {
            let preset = user::snapshot("Example", mode, sections).unwrap();
            let original = to_json(&preset);
            for key in ["look", "auto_look"] {
                let mut wire: Value = serde_json::from_str(&original).unwrap();
                wire["format"] = json!(version);
                wire["sections"][key] = json!({"theme": "dark", "scale": 200});
                let text = wire.to_string();
                assert_eq!(parse_preset(&text).unwrap(), preset);
                assert_eq!(to_json(&parse_local_preset(&text).unwrap()), original);
                if version == 2 {
                    wire["sections"]["future"] = json!({"look": 1});
                    let mixed = wire.to_string();
                    for result in [parse_preset(&mixed), parse_local_preset(&mixed)] {
                        assert_eq!(result, Err(PresetError::UnsupportedFormat(2)));
                    }
                }
            }
        }
    }
}

/// Old journal keys cannot revive through a reset baseline, activation, undo or redo.
#[test]
fn legacy_look_keys_are_ignored_before_recovering_a_draft() {
    let mode = PresetMode::Manual;
    let preset = user::snapshot("Example", mode, Sections::new()).unwrap();
    let mut draft = Draft::open(
        preset.clone(),
        &[],
        37,
        Default::default(),
        Default::default(),
    )
    .unwrap();
    draft.apply(EditOp::Add(BlockKind::Orders), AREA).unwrap();
    draft.apply(EditOp::Add(BlockKind::Log), AREA).unwrap();
    assert!(draft.undo());
    let mut state = PresetState::default();
    state.drafts.put(KeptDraft::new(
        Some("A".into()),
        None,
        "Example".into(),
        DraftRecord {
            definition_hash: definition_hash(&preset),
            import_widened: false,
            draft,
        },
    ));
    let mut wire: Value = serde_json::from_slice(&state.journal_bytes().unwrap()).unwrap();
    assert_eq!(wire["format"], 3);
    let history = &mut wire["drafts"]["records"][0]["record"]["draft"];
    history["start"]["sections"]["auto_look"] = json!({});
    history["current"]["sections"]["look"] = json!({"scale": 175});
    history["undo"][0]["put"]["look"] = json!({"theme": "light"});
    history["redo"][0]["put"]["look"] = json!({"scale": 200});
    history["redo"][0]["remove"] = json!(["auto_look"]);
    let profile = |extra: Value| {
        let mut profile = wire.clone();
        for store in ["auto_baselines", "auto_memory", "profile_memory"] {
            profile[store]["user.a"] = extra.clone();
        }
        profile["baselines"]["A"]["user.a"] = extra.clone();
        profile["groups"]["A"]["memory"]["user.a"] = extra;
        profile.to_string()
    };
    let mut extra = json!({"look": {"scale": 200}, "auto_look": {"theme": "dark"}});
    let restored = PresetState::parse_journal(&profile(extra.clone())).expect("old profile");
    let mut draft = restored
        .drafts
        .get(&preset.id, mode)
        .expect("retained history")
        .record
        .draft
        .clone();
    assert_eq!(draft.look(), LookSection::default());
    assert!(draft.undo());
    assert_eq!(draft.look(), LookSection::default());
    assert!(draft.redo() && draft.redo());
    assert_eq!(draft.look(), LookSection::default());
    assert_eq!(draft.view().dock.panel_names().len(), 2);
    let saved: Value = serde_json::from_slice(&restored.journal_bytes().unwrap()).unwrap();
    assert_eq!(saved["format"], 3);
    assert!(PresetState::parse_journal(&saved.to_string()).is_ok());
    // Raw decoding must preserve a nested namesake, but the unknown section seals the journal.
    extra["future"] = json!({"look": 1});
    let mixed = profile(extra);
    assert!(matches!(
        PresetState::parse_journal(&mixed),
        Err(PresetError::UnsupportedFormat(3))
    ));
    let raw: PresetState = serde_json::from_str(&mixed).unwrap();
    let decoded = serde_json::to_value(raw).unwrap();
    for store in [
        &decoded["groups"]["A"]["memory"],
        &decoded["baselines"]["A"],
        &decoded["auto_baselines"],
        &decoded["auto_memory"],
        &decoded["profile_memory"],
    ] {
        assert_eq!(store["user.a"], json!({"future":{"look":1}}));
    }
    assert_eq!(
        saved["drafts"]["records"][0]["record"]["draft"]["redo"][0]["remove"],
        json!([])
    );
}

/// Unknown or malformed choices must have the same effect after both file crossings.
#[test]
fn preset_look_repairs_axes_independently_and_preserves_legacy_bytes() {
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        let mut preset = user::snapshot("Example", mode, Sections::new()).unwrap();
        let old = to_json(&preset);
        preset.sections = fields(mode, json!({}));
        assert_eq!(to_json(&preset), old);
        assert_eq!(to_export_json(&preset), old);
        for (input, expected) in [
            (
                json!({"theme":"light","scale":50}),
                json!({"theme":"light","scale":50}),
            ),
            (
                json!({"theme":"obsidian","scale":200}),
                json!({"theme":"obsidian","scale":200}),
            ),
            (
                json!({"theme":"graphite","scale":201}),
                json!({"theme":"graphite"}),
            ),
            (json!({"theme":"dark","scale":53}), json!({"theme":"dark"})),
            (
                json!({"theme":"dark-experimental","scale":105}),
                json!({"scale":105}),
            ),
            (
                json!({"theme":false,"scale":120,"extra":2}),
                json!({"scale":120}),
            ),
            (json!({"theme":"other","scale":-50}), json!({})),
            (json!([1, 2]), json!({})),
            (Value::Null, json!({})),
        ] {
            preset.sections = fields(mode, input);
            let text = to_json(&preset);
            let restored = parse_local_preset(&text).unwrap();
            assert_eq!(restored.sections, fields(mode, expected.clone()));
            let export = to_export_json(&restored);
            let imported = parse_preset(&export).unwrap();
            assert_eq!(to_json(&imported), export);
            if expected == json!({}) {
                assert_eq!(export, old);
            } else {
                assert_eq!(serde_json::from_str::<Value>(&export).unwrap()["format"], 6);
                assert_eq!(imported.sections, fields(mode, expected));
            }
        }
        let other = if mode == PresetMode::Manual {
            PresetMode::Auto
        } else {
            PresetMode::Manual
        };
        preset.sections = fields(other, json!({"theme":"light"}));
        assert!(parse_preset(&to_json(&preset)).is_err());
    }
}

/// A saved file and a different remembered value must keep their separate reset targets.
#[test]
fn preset_look_memory_follows_its_owner_through_reset_deletion_and_restart() {
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("definitions");
        std::fs::create_dir(&root).unwrap();
        let file = dir.path().join("state.json");
        let mut state = PresetState::default();
        let original = fields(mode, json!({"theme":"dark","scale":95}));
        let edited = fields(mode, json!({"theme":"graphite","scale":145}));
        let preset = user::snapshot("Example", mode, original.clone()).unwrap();
        let id = state.add_user(&root, preset, &[], true).unwrap();
        for group in ["A", "B"] {
            state.group_mut(group);
            state.switch_plan(group, mode, &id, Sections::new(), |_| Sections::new());
        }
        state.remember("A", &id, edited.clone());
        assert!(state.is_edited("A", &id, |_| Sections::new()));
        assert_eq!(state.reset("A", &id, |_| Sections::new()), original);
        let generation = state.undo.as_ref().unwrap().generation;
        assert!(state.undo_reset(generation).is_some());
        let removed = state.remove_user(&root, &id).unwrap();
        assert!(!state.is_edited("A", &id, |_| Sections::new()));
        state.restore_user(&root, &removed).unwrap();
        state.switch_plan("A", mode, &id, Sections::new(), |_| Sections::new());
        let bytes = state.journal_bytes().unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap()["format"],
            6
        );
        std::fs::write(&file, bytes).unwrap();
        let LoadResult::Loaded(mut state) = PresetState::load_from(&file) else {
            panic!("saved selection must reopen");
        };
        state.load_users(&root);
        assert_eq!(state.resolved("A", &id, |_| Sections::new()), edited);
        let expected = if mode == PresetMode::Auto {
            edited
        } else {
            original
        };
        assert_eq!(state.resolved("B", &id, |_| Sections::new()), expected);
        state.remember("A", &id, fields(mode, json!({})));
        assert!(state.is_edited("A", &id, |_| Sections::new()));
        assert_eq!(
            state.resolved("A", &id, |_| Sections::new()),
            fields(mode, json!({}))
        );
    }
}

/// Inheriting 100% and choosing 100% have different effects after the next Settings change.
#[test]
fn preset_look_first_drag_owns_the_scale_and_cancellation_restores_inheritance() {
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        let preset = user::snapshot("Example", mode, Sections::new()).unwrap();
        let mut draft =
            Draft::open(preset, &[], 37, Default::default(), Default::default()).unwrap();
        draft.apply(EditOp::Add(BlockKind::Orders), AREA).unwrap();
        assert!(draft.undo());
        for percent in [100, 145, 50] {
            draft.continue_scale(percent, AREA).unwrap();
            assert_eq!(draft.look().scale(), Some(percent));
        }
        assert!(draft.cancel_scale());
        assert_eq!(draft.look(), LookSection::default());
        assert!(!draft.can_undo() && draft.can_redo());
        assert!(draft.redo() && draft.undo());
        for percent in [105, 150, 100] {
            draft.continue_scale(percent, AREA).unwrap();
        }
        draft.end_resize().unwrap();
        assert!(!draft.cancel_scale() && !draft.can_redo());
        assert_eq!(draft.look().scale(), Some(100));
        assert!(draft.undo() && !draft.can_undo());
        assert_eq!(draft.look(), LookSection::default());
        assert!(draft.redo());
        assert_eq!(draft.look().scale(), Some(100));
    }
}

/// A drag that comes home restores the old redo branch. A second press is independent.
#[test]
fn preset_look_slider_is_one_step_even_after_crossing_the_press() {
    let mode = PresetMode::Manual;
    let mut preset = user::snapshot("Example", mode, fields(mode, json!({"scale":100}))).unwrap();
    preset.sections.insert("future".into(), json!([9, 8, 7]));
    let mut draft = Draft::open(preset, &[], 37, Default::default(), Default::default()).unwrap();
    draft.apply(EditOp::Add(BlockKind::Orders), AREA).unwrap();
    assert!(draft.undo());
    for scale in [150, 200, 50, 100] {
        draft.continue_scale(scale, AREA).unwrap();
        assert_eq!(draft.look().scale(), Some(scale));
    }
    draft.end_resize().unwrap();
    assert!(!draft.can_undo() && draft.can_redo());
    for ticks in [[105, 110, 125], [120, 115, 90]] {
        for value in ticks {
            draft.continue_scale(value, AREA).unwrap();
        }
        draft.end_resize().unwrap();
    }
    assert!(!draft.can_redo());
    assert_eq!(draft.look().scale(), Some(90));
    assert!(draft.undo());
    assert_eq!(draft.look().scale(), Some(125));
    assert!(draft.undo());
    assert_eq!(draft.look().scale(), Some(100));
    assert!(!draft.can_undo());
    assert_eq!(draft.section("future"), Some(&json!([9, 8, 7])));
}

/// Independent snapshots check every admitted step, including redo-only choices on disk.
#[test]
fn preset_look_random_walk_undo_restart_and_redo_preserve_the_dock() {
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        let preset = user::snapshot("Example", mode, Sections::new()).unwrap();
        let mut draft = Draft::open(
            preset.clone(),
            &[],
            37,
            Default::default(),
            Default::default(),
        )
        .unwrap();
        let mut seed = 377_u32;
        let mut path = Vec::new();
        for i in 0..55 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let op = if i % 11 == 0 {
                EditOp::Add(if i == 0 {
                    BlockKind::Orders
                } else {
                    BlockKind::Log
                })
            } else {
                let mode = THEMES.get((seed as usize >> 8) % 5).copied();
                let scale = (seed & 3 != 0).then_some(50 + (seed % 31) as u16 * 5);
                EditOp::Look(LookSection::new(mode, scale))
            };
            let before = draft.view().clone();
            let result = draft.apply(op.clone(), AREA);
            if let EditOp::Look(expected) = op {
                assert_eq!(draft.look(), expected);
                assert_eq!(*draft.view(), before);
            }
            if result.is_ok() {
                path.push((draft.look(), draft.view().clone()));
            }
        }
        assert!(path.len() >= 45);
        for (look, view) in path.iter().rev() {
            assert_eq!(draft.look(), *look);
            assert_eq!(draft.view(), view);
            assert!(draft.undo());
        }
        assert!(!draft.can_undo() && !draft.is_changed());
        assert!(draft.sections().changed.is_empty());
        assert_eq!(draft.look(), LookSection::default());
        let mut state = PresetState::default();
        state.drafts.put(KeptDraft::new(
            (mode == PresetMode::Manual).then(|| "A".to_owned()),
            None,
            "Example".to_owned(),
            DraftRecord {
                definition_hash: definition_hash(&preset),
                import_widened: false,
                draft,
            },
        ));
        let bytes = state.journal_bytes().unwrap();
        let restored: PresetState = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(restored.format, 6);
        let mut draft = restored
            .drafts
            .get(&preset.id, mode)
            .unwrap()
            .record
            .draft
            .clone();
        for (look, view) in path {
            assert!(draft.redo());
            assert_eq!(draft.look(), look);
            assert_eq!(*draft.view(), view);
        }
        assert!(!draft.can_redo());
    }
}
