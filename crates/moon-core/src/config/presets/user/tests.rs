//! File-level journeys with independent temporary profile roots.

use super::*;
use serde_json::json;

/// A file rejected before registration cannot update the journal, controls or chart settings.
#[test]
fn failed_import_keeps_the_entire_profile_untouched() {
    let root = tempfile::tempdir().expect("profile");
    let path = root.path().join("input.json");
    let mut state = PresetState::default();
    state.group_mut("GROUP_A").active_manual = mode_default(PresetMode::Manual);
    let before = state.clone();
    let mut doc = json!({"format":1,"id":"user.sample","name":{"text":"Sample"},"mode":"manual","sections":{"chart_tabs":["main",3]}});
    let malformed = doc.to_string();
    doc["format"] = json!(2);
    for input in ["{".to_owned(), malformed, doc.to_string()] {
        fs::write(&path, &input).expect("fixture");
        let result = read(&path).and_then(|preset| state.add_user(root.path(), preset, &[], true));
        assert!(result.is_err());
        assert_eq!(before, state);
        assert_eq!(fs::read_to_string(&path).expect("read"), input);
        assert_eq!(
            fs::read_dir(root.path()).expect("profile entries").count(),
            1
        );
    }
}

/// A fresh profile can consume a portable capture without learning the source's local settings.
#[test]
fn export_import_and_name_collision() {
    let temp = tempfile::tempdir().expect("profile");
    let path = temp.path().join("example.json");
    let mut preset = snapshot(
        "Example",
        PresetMode::Auto,
        Sections::from([("chart_tabs".into(), json!(["main", "add"]))]),
    )
    .expect("capture");
    let portable = preset.clone();
    preset.sections.insert(
        "future".into(),
        json!({"path":"C:/example","core_uid":420043}),
    );
    export(&path, &preset).expect("export");
    let text = fs::read_to_string(&path).expect("read");
    assert!(!text.contains("C:/") && !text.contains("420043") && !text.contains("core_uid"));
    let mut state = PresetState::default();
    let before = state.active_auto.clone();
    for _ in 0..2 {
        state
            .add_user(temp.path(), read(&path).expect("portable"), &[], true)
            .expect("import");
    }
    assert_eq!(state.users[0], portable);
    assert_eq!(state.users[1].name, PresetName::Text("Example 2".into()));
    assert_ne!(state.users[0].id, state.users[1].id);
    assert_eq!(state.active_auto, before);
}

/// Save, reload, edit, reset, undo and delete in each workspace family.
#[test]
fn user_round_trip_with_two_undo_paths() {
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        let temp = tempfile::tempdir().expect("profile");
        let root = temp.path();
        let group = "GROUP_A";
        let base = Sections::from([("chart_tabs".into(), json!(["main"]))]);
        let edited = Sections::from([("chart_tabs".into(), json!(["main", "add"]))]);
        let mut state = PresetState::default();
        let id = state
            .add_user(
                root,
                snapshot("Example", mode, base.clone()).expect("snapshot"),
                &[],
                false,
            )
            .expect("save");
        state.users.clear();
        state.load_users(root);
        let empty = |_: &PresetId| Sections::new();
        assert_eq!(
            state
                .switch_plan(group, mode, &id, Sections::new(), empty)
                .apply,
            base
        );
        state.remember(group, &id, edited.clone());
        assert_eq!(state.reset(group, &id, empty), base);
        state
            .undo_reset(state.reset_generation)
            .expect("reset undo");
        assert_eq!(state.resolved(group, &id, empty), edited);
        let fallback = mode_default(mode);
        assert!(state.remove_user(root, &fallback).is_err());
        assert!(state.remove_user(root, &"mine.manual".into()).is_err());
        state.switch_plan(group, mode, &fallback, edited.clone(), empty);
        let removed = state.remove_user(root, &id).expect("delete");
        assert!(state.users.is_empty());
        assert_eq!(state.active(group, mode), fallback);
        state.restore_user(root, &removed).expect("undo");
        assert_eq!(
            state
                .switch_plan(group, mode, &id, Sections::new(), empty)
                .apply,
            edited
        );
        assert_eq!(state.active(group, mode), id);
        assert!(state.restore_user(root, &removed).is_err());
    }
}

/// A repaired boot layout still needs protection. Explicit edits must be kept on departure.
#[test]
fn user_auto_edit_disarms_recovery_but_repair_does_not() {
    let mut state = PresetState {
        applied_auto: Some(1),
        skip_auto_capture: true,
        ..Default::default()
    };
    assert!(!state.refresh_auto_signature(2, false));
    assert!(state.skip_auto_capture);
    assert!(state.refresh_auto_signature(3, true));
    assert_eq!(state.applied_auto, Some(3));
    let active = state.active_auto.clone();
    let fields = Sections::from([(
        "auto_dock".into(),
        json!({"center":{"kind":"panel","name":"Report"}}),
    )]);
    state.remember("GROUP_A", &active, fields.clone());
    assert_eq!(state.auto_memory[&active], fields);
}
