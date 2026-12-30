//! Restart, invalidation and user file replacement across the journal boundary.

use super::*;
use crate::config::presets::{
    Area, Draft, EditOp, LoadResult, PresetName, PresetState, Sections, ids::BlockKind, user,
};
use serde_json::json;

/// A saved draft with a reachable undo and redo step.
fn kept(preset: &Preset) -> KeptDraft {
    let area = Area {
        size: [1200., 700.],
        gap: 8.,
    };
    let mut draft = Draft::open(
        preset.clone(),
        &[],
        37,
        Default::default(),
        Default::default(),
    )
    .expect("open editor");
    draft
        .apply(EditOp::Add(BlockKind::Orders), area)
        .expect("orders");
    draft.apply(EditOp::Add(BlockKind::Log), area).expect("log");
    assert!(draft.undo());
    KeptDraft::new(
        (preset.mode == PresetMode::Manual).then(|| "UNIT_01".into()),
        None,
        "One".into(),
        DraftRecord {
            definition_hash: definition_hash(preset),
            import_widened: false,
            draft,
        },
    )
}

/// The shared history follows the old matching owner and keeps a newer named edit in front.
#[test]
fn migrated_auto_history_keeps_its_owner_and_position() {
    let mode = PresetMode::Auto;
    let named = user::snapshot("One", mode, Sections::new()).unwrap();
    let mut personal = named.clone();
    personal.id = super::super::MINE_AUTO.into();
    let mut drafts = Drafts::default();
    drafts.put(kept(&personal));
    drafts.put(kept(&named));
    let mut state = PresetState::default();
    for (group, tabs) in [
        ("UNIT_01", json!(["main"])),
        ("UNIT_02", json!(["main", "add"])),
    ] {
        state.baselines.entry(group.into()).or_default().insert(
            personal.id.clone(),
            Sections::from([("chart_tabs".into(), tabs)]),
        );
    }
    drafts.refresh_personal_baselines(&state, Some("UNIT_02"));
    let saved = drafts.get(&personal.id, mode).unwrap();
    for group in ["UNIT_01", "UNIT_02"] {
        personal.sections = state.defaults(group, &personal.id, |_| Sections::new());
        assert_eq!(saved.applies_to(Some(&personal)), group == "UNIT_02");
    }
    assert!(saved.record.draft.can_undo() && saved.record.draft.can_redo());
    assert!(drafts.iter().next_back().unwrap().applies_to(Some(&named)));
}

/// The notice caches both a valid choice and the absence of one until its inputs change.
#[test]
fn resume_rechecks_only_after_owner_catalogue_or_history_changes() {
    let p = user::snapshot("One", PresetMode::Manual, Sections::new()).unwrap();
    let mut drafts = Drafts::default();
    let group = "UNIT_01";
    drafts.put(kept(&p));
    assert!(drafts.resumable(group, p.mode, 1, |_| false).is_none());
    assert!(
        drafts
            .resumable(group, p.mode, 1, |_| panic!("revalidated"))
            .is_none()
    );
    assert!(drafts.resumable(group, p.mode, 2, |_| true).is_some());
    assert!(
        drafts
            .resumable(group, p.mode, 2, |_| panic!("revalidated"))
            .is_some()
    );
    drafts.open.insert(group.into(), (p.id.clone(), p.mode));
    assert!(drafts.resumable(group, p.mode, 2, |_| true).is_none());
    drafts.open.clear();
    assert!(drafts.resumable(group, p.mode, 2, |_| true).is_some());
    drafts.take(&p.id, p.mode);
    assert!(drafts.resumable(group, p.mode, 2, |_| true).is_none());
}

/// Re-rendering a strip must not recompare the history, even when the answer is false.
#[test]
fn reset_comparison_is_local_to_one_record_and_catalogue_revision() {
    let p = user::snapshot("One", PresetMode::Manual, Sections::new()).unwrap();
    let mut drafts = Drafts::default();
    drafts.put(kept(&p));
    let item = drafts.get(&p.id, p.mode).unwrap();
    let before = serde_json::to_value(item).unwrap();
    assert!(!item.cached_reset(5, || false));
    assert!(!item.cached_reset(5, || panic!("duplicate comparison")));
    assert!(item.cached_reset(6, || true));
    assert_eq!(before, serde_json::to_value(item).unwrap());
    let mut edit = item.clone();
    assert!(Arc::make_mut(&mut edit.record).draft.redo());
    drafts.put(edit);
    assert!(!drafts.get(&p.id, p.mode).unwrap().cached_reset(6, || false));
}

/// A journal with a draft refuses old readers while preserving both undo branches for this reader.
#[test]
fn journal_never_exposes_unfinished_sections_as_live_or_as_a_v1_document() {
    let dir = tempfile::tempdir().expect("profile");
    let path = dir.path().join("journal.json");
    let mut state = PresetState::default();
    let mut ids = Vec::new();
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        let p = user::snapshot("One", mode, Sections::new()).expect("source");
        let mut item = kept(&p);
        state.drafts.put(item.clone());
        item.name = "Next".into();
        state.drafts.put(item);
        ids.push((p.id.clone(), mode));
    }
    let bytes = state.journal_bytes().expect("snapshot");
    std::fs::write(&path, &bytes).expect("journal");
    assert_eq!(
        PresetState::load_supported(&path, 1),
        LoadResult::Unreadable
    );
    assert!(crate::config::toml_io::write_atomic(&path, b"{}", "journal").is_err());
    assert_eq!(std::fs::read(&path).expect("protected"), bytes);
    let LoadResult::Loaded(mut reopened) = PresetState::load_from(&path) else {
        panic!("current journal");
    };
    assert!(reopened.groups.is_empty() && reopened.live_auto.is_empty());
    assert_eq!(reopened.drafts.iter().count(), 2);
    for (id, mode) in ids {
        let saved = reopened.drafts.take(&id, mode).expect("kept");
        assert_eq!(saved.name, "Next");
        let mut draft = saved.record.draft.clone();
        assert_eq!(draft.view().dock.panel_names(), ["Orders"]);
        assert!(draft.redo());
        assert_eq!(draft.view().dock.panel_names().len(), 2);
        assert!(draft.undo() && draft.undo());
        assert!(draft.view().dock.panel_names().is_empty());
    }
    assert_eq!(reopened.wire_format(), 1);
}

/// A v1 definition can carry an opaque section. No branch of an editor history may
/// advertise it to the stricter journal reader, or the next launch seals all presets.
#[test]
fn editing_an_opaque_v1_definition_writes_a_reopenable_journal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("journal.json");
    let mut preset = user::snapshot("One", PresetMode::Manual, Sections::new()).unwrap();
    preset.sections.insert("future".into(), json!({"value":1}));
    let mut state = PresetState::default();
    let item = kept(&preset);
    assert!(!item.preset().sections.contains_key("future"));
    state.drafts.put(item);
    std::fs::write(&path, state.journal_bytes().unwrap()).unwrap();
    let LoadResult::Loaded(mut reopened) = PresetState::load_from(&path) else {
        panic!("this writer sealed its own journal");
    };
    let saved = reopened.drafts.take(&preset.id, preset.mode).unwrap();
    assert!(saved.applies_to(Some(&preset)));
    let mut draft = saved.record.draft.clone();
    assert!(draft.redo() && draft.undo() && draft.undo());
    assert!(!draft.preset().sections.contains_key("future"));
}

/// A future section may be invisible until the next Undo, Redo or reset to the original.
#[test]
fn unknown_section_in_a_kept_history_protects_the_whole_profile() {
    let dir = tempfile::tempdir().expect("profile");
    let mut state = PresetState::default();
    let preset = user::snapshot("One", PresetMode::Manual, Sections::new()).expect("source");
    state.drafts.put(kept(&preset));
    let bytes = state.journal_bytes().expect("editor history");
    for (index, (key, extended)) in [
        ("/start/sections", false),
        ("/current/sections", false),
        ("/undo/0/put", false),
        ("/redo/0/put", false),
        ("/undo/0/remove", false),
        ("/redo/0/remove", false),
        ("/start/sections", true),
    ]
    .into_iter()
    .enumerate()
    {
        let mut document: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let field = document["drafts"]["records"][0]["record"]["draft"]
            .pointer_mut(key)
            .expect("reachable history branch");
        if let Some(keys) = field.as_array_mut() {
            keys.push(json!("unavailable_section"));
        } else {
            field["unavailable_section"] = json!({});
        }
        if extended {
            // A sibling may have extended the history schema too. Record recovery would
            // drop it before the profile could notice its unsupported section.
            document["drafts"]["records"][0]["record"]["draft"]["extension"] = json!(true);
        }
        let path = dir.path().join(format!("history-{index}.json"));
        let text = document.to_string();
        std::fs::write(&path, &text).expect("journal");
        assert_eq!(
            PresetState::load_from(&path),
            LoadResult::Unreadable,
            "{key}"
        );
        assert!(crate::config::is_sealed(&path));
        assert_eq!(std::fs::read_to_string(path).unwrap(), text);
    }
}

/// A malformed sole undo history must not make an otherwise supported profile read-only.
#[test]
fn malformed_last_draft_does_not_seal_the_live_workspace() {
    let dir = tempfile::tempdir().expect("private profile");
    let path = dir.path().join("journal.json");
    let value = json!({"format":3,"drafts":{"records":[null]},
        "groups":{"UNIT_01":{"active_manual":"builtin.arbitrage"}}});
    std::fs::write(&path, value.to_string()).expect("fixture");
    let LoadResult::Loaded(state) = PresetState::load_from(&path) else {
        panic!("live profile lost")
    };
    assert_eq!(
        state.active("UNIT_01", PresetMode::Manual),
        PresetId::builtin("arbitrage")
    );
    assert!(state.drafts.is_empty());
    assert!(!crate::config::is_sealed(&path));
}

/// Replacement must invalidate the old history even when the new file reuses its name and UUID.
#[test]
fn reload_drops_only_the_changed_definition_and_bad_records() {
    let dir = tempfile::tempdir().expect("profile");
    let mut state = PresetState::default();
    let mut ps = Vec::new();
    for name in ["One", "Two", "Three"] {
        let p = user::snapshot(name, PresetMode::Manual, Sections::new()).expect("snapshot");
        state
            .add_user(dir.path(), p.clone(), &[], false)
            .expect("write");
        state.drafts.put(kept(&p));
        ps.push(p);
    }
    let mut value = json!(state);
    value["drafts"]["records"][1]["record"]["draft"]["current"]["sections"]["blocks"] =
        json!(false);
    let mut state: PresetState = serde_json::from_value(value).expect("other records survive");
    assert_eq!(state.drafts.iter().count(), 2);
    ps[0].sections.insert("chart_tabs".into(), json!(["main"]));
    let path = user::file(dir.path(), &ps[0].id).expect("path");
    std::fs::write(path, super::super::to_json(&ps[0])).expect("external replacement");
    assert!(state.load_users(dir.path()));
    assert_eq!(state.drafts.iter().count(), 1);
    assert_eq!(
        state.drafts.iter().next().expect("unrelated").preset().id,
        ps[2].id
    );
}

/// Deleting, importing the same UUID and undoing must rekey the history as well as the selection.
#[test]
fn undo_rebinds_the_kept_record_without_claiming_the_reimport() {
    let dir = tempfile::tempdir().expect("profile");
    let mut state = PresetState::default();
    let p = user::snapshot("One", PresetMode::Manual, Sections::new()).expect("snapshot");
    let add = |s: &mut PresetState| s.add_user(dir.path(), p.clone(), &[], true).expect("write");
    add(&mut state);
    state.drafts.put(kept(&p));
    state.drafts.widened.insert(p.id.clone());
    let removed = state.remove_user(dir.path(), &p.id).expect("delete");
    assert!(state.drafts.is_empty());
    assert_eq!(add(&mut state), p.id);
    let (id, name) = state
        .restore_user_with_names(dir.path(), &removed, &["One 2".into()])
        .expect("undo");
    assert_ne!(id, p.id);
    assert_eq!(name, PresetName::Text("One 3".into()));
    assert!(state.drafts.widened.contains(&id));
    assert!(!state.drafts.widened.contains(&p.id));
    assert!(!state.load_users(dir.path()));
    let record = state.drafts.get(&id, p.mode).expect("restored draft");
    assert_eq!(record.name, "One 3");
    assert_eq!(record.preset().name, name);
    assert!(record.record.draft.can_redo());
    assert!(state.drafts.get(&p.id, p.mode).is_none());
}

/// A captured pixel ratio need not have an exact decimal round trip. A provisional identity
/// has no definition file against which to validate this last bit.
#[test]
fn recovery_provisional_fraction_sweep_survives_the_catalogue_reload() {
    let dir = tempfile::tempdir().expect("profile");
    let path = dir.path().join("journal.json");
    let root = dir.path().join("definitions");
    let mut state = PresetState::default();
    let mut ids = Vec::new();
    let fractions = std::iter::once(0.44949105381965637_f64)
        .chain((1..=240).map(|px| (px as f32 / 539.) as f64));
    for fraction in fractions {
        let sections = Sections::from([(
            "manual_dock".into(),
            json!({
                "center":{"kind":"panel","name":"ChartTabs"},
                "left":[{"kind":"panel","name":"Assets"},fraction]
            }),
        )]);
        let p = user::snapshot("One", PresetMode::Manual, sections).expect("definition");
        let mut item = kept(&p);
        item.previous = Some(PresetId::builtin("scalping"));
        state.drafts.put(item);
        ids.push((p.id, fraction));
    }
    std::fs::write(&path, state.journal_bytes().expect("journal")).expect("write");
    let LoadResult::Loaded(mut loaded) = PresetState::load_from(&path) else {
        panic!("journal lost")
    };
    assert_eq!(loaded.drafts.iter().count(), ids.len());
    loaded.load_users(&root);
    for (id, fraction) in ids {
        let Some(item) = loaded.drafts.get(&id, PresetMode::Manual) else {
            panic!("lost draft with fraction {fraction}");
        };
        assert!(item.record.draft.can_redo());
    }
}

/// A widened import is useful provenance but does not require the editor's undo format.
#[test]
fn recovery_widening_without_an_edit_still_opens_for_the_older_reader() {
    let dir = tempfile::tempdir().expect("profile");
    let fields = Sections::from([(
        "blocks".into(),
        json!({"entries": {
            "Orders": {"settings":{"kind":"table","cores":{"uids":[41,42]}}}
        }}),
    )]);
    let input = dir.path().join("input.json");
    let path = dir.path().join("journal.json");
    let p = user::snapshot("One", PresetMode::Manual, fields).expect("definition");
    std::fs::write(&input, super::super::to_json(&p)).expect("foreign file");
    let (clean, widened) = user::read_import(&input).expect("import");
    assert_eq!(widened, ["Orders"]);
    let mut state = PresetState::default();
    let id = state
        .add_user(dir.path(), clean, &[], true)
        .expect("registered");
    state.drafts.widened.insert(id.clone());
    std::fs::write(&path, state.journal_bytes().expect("journal")).expect("write");
    let LoadResult::Loaded(old) = PresetState::load_supported(&path, 1) else {
        panic!("sealed solely because of an imported core selection")
    };
    assert_eq!(old.format, 1);
    assert!(old.imported.contains(&id));
    let LoadResult::Loaded(current) = PresetState::load_from(&path) else {
        panic!("journal lost")
    };
    assert!(current.drafts.widened.contains(&id));
    assert!(current.drafts.iter().next().is_none());
}

/// A temporarily unreadable user file must not discard the only copy of a pending edit.
#[test]
fn recovery_unreadable_definition_keeps_the_draft_until_confirmed_absent() {
    let dir = tempfile::tempdir().expect("profile");
    let mut state = PresetState::default();
    let p = user::snapshot("One", PresetMode::Manual, Sections::new()).expect("source");
    let id = state
        .add_user(dir.path(), p.clone(), &[], false)
        .expect("definition");
    state.drafts.put(kept(&p));
    state.drafts.widened.insert(id.clone());
    let path = user::file(dir.path(), &id).expect("path");
    let original = std::fs::read(&path).expect("original");
    std::fs::write(&path, [0xff, 0xee]).expect("unreadable");
    state.load_users(dir.path());
    assert!(state.users.is_empty());
    assert!(state.drafts.get(&id, p.mode).is_some());
    assert!(state.drafts.widened.contains(&id));
    std::fs::write(&path, original).expect("readable again");
    state.load_users(dir.path());
    assert!(
        state
            .drafts
            .get(&id, p.mode)
            .expect("restored")
            .record
            .draft
            .can_redo()
    );
    std::fs::remove_file(path).expect("actual deletion");
    assert!(state.load_users(dir.path()));
    assert!(state.drafts.is_empty());
}

/// A definition created before the first reload and a restored definition must both hash
/// like their admitted file. Personal baselines never get a file of their own.
#[test]
fn newly_created_restored_and_personal_definitions_survive_fraction_rounding() {
    let dir = tempfile::tempdir().expect("profile");
    let sections = Sections::from([(
        "manual_dock".into(),
        json!({
            "center":{"kind":"panel","name":"ChartTabs"},
            "left":[{"kind":"panel","name":"Assets"},0.44949105381965637_f64]
        }),
    )]);
    let mut p = user::snapshot("One", PresetMode::Manual, sections).unwrap();
    let mut state = PresetState::default();
    let id = state.add_user(dir.path(), p.clone(), &[], false).unwrap();
    state.drafts.put(kept(&state.users[0]));
    state.load_users(dir.path());
    assert!(state.drafts.get(&id, p.mode).is_some());
    let removed = state.remove_user(dir.path(), &id).unwrap();
    let (restored, _) = state
        .restore_user_with_names(dir.path(), &removed, &[])
        .unwrap();
    state.load_users(dir.path());
    assert!(state.drafts.get(&restored, p.mode).is_some());

    p.id = super::super::MINE_MANUAL.into();
    let draft = kept(&p);
    let mut loaded: Preset = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
    assert!(draft.applies_to(Some(&loaded)));
    loaded.sections.get_mut("manual_dock").unwrap()["left"][1] = json!(0.6);
    assert!(!draft.applies_to(Some(&loaded)));
}
