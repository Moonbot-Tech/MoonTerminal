//! File-level journeys with independent temporary profile roots.

use super::*;
use serde_json::json;

/// Format six carries the workspace look across a transfer while the warning about a
/// widened table belongs only to that import. Later formats must be rejected before use.
#[test]
fn look_and_widened_tables_survive_the_same_transfer() {
    let dir = tempfile::tempdir().expect("private profile");
    let path = dir.path().join("transfer.json");
    for (mode, blocks, look) in [
        (PresetMode::Manual, "blocks", "look"),
        (PresetMode::Auto, "auto_blocks", "auto_look"),
    ] {
        let fields = Sections::from([
            (look.into(), json!({"theme":"obsidian","scale":125})),
            (
                blocks.into(),
                json!({"entries": {
                    "Report": {"settings":{"kind":"report","table":{"cores":{"uids":[41]}}}},
                    "Orders": {"settings":{"kind":"table","cores":"all"}}
                }}),
            ),
        ]);
        let preset = snapshot("Layout", mode, fields).expect("definition");
        export(&path, &preset).expect("export");
        let mut wire: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(wire["format"], 6);
        let (imported, affected) = read_import(&path).expect("import");
        assert_eq!(affected, ["Report"]);
        assert_eq!(
            imported.sections[look],
            json!({"theme":"obsidian","scale":125})
        );
        assert_eq!(
            imported.sections[blocks]["entries"]["Report"]["settings"]["table"]["cores"],
            "all"
        );
        export(&path, &imported).expect("forward");
        let (again, affected) = read_import(&path).expect("re-import");
        assert!(affected.is_empty());
        assert_eq!(again, imported);
        wire["sections"][look]["scale"] = json!(205);
        fs::write(&path, wire.to_string()).unwrap();
        let (repaired, affected) = read_import(&path).expect("partial look");
        assert_eq!(affected, ["Report"]);
        assert_eq!(repaired.sections[look], json!({"theme":"obsidian"}));
        let future = super::super::PRESET_FORMAT_VERSION + 1;
        wire["format"] = json!(future);
        fs::write(&path, wire.to_string()).unwrap();
        assert_eq!(
            read_import(&path),
            Err(PresetError::UnsupportedFormat(future))
        );
    }
}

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
            state.switch_plan(group, mode, &id, Sections::new(), empty),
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
        let name = state.restore_user(root, &removed).expect("undo");
        assert_eq!(name, PresetName::Text("Example".into()));
        assert_eq!(
            state.switch_plan(group, mode, &id, Sections::new(), empty),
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

/// A vanished definition may still be selected until the next journal flush.
#[test]
fn p3_fix_missing_file_deletes_but_changed_file_is_protected() {
    let root = tempfile::tempdir().expect("profile");
    let mut state = PresetState::default();
    let preset = snapshot("Example", PresetMode::Manual, Sections::new()).expect("definition");
    let id = state
        .add_user(root.path(), preset.clone(), &[], false)
        .expect("add");
    state.group_mut("GROUP_A").active_manual = id.clone();
    let path = file(root.path(), &id).expect("local");
    let mut changed = preset;
    changed.name = PresetName::Text("Changed".into());
    fs::write(&path, to_json(&changed)).expect("external edit");
    let before = state.clone();
    assert!(state.remove_user(root.path(), &id).is_err());
    assert_eq!(state, before);
    assert_eq!(read(&path).expect("unchanged"), changed);
    fs::remove_file(path).expect("missing");
    assert!(state.remove_user(root.path(), &id).is_ok());
    assert!(state.users.is_empty());
}

/// A fallback processed in another open Manual group must remain reversible.
#[test]
fn p3_fix_consumed_sibling_fallback_restores_selection() {
    let root = tempfile::tempdir().expect("profile");
    let mut state = PresetState::default();
    let id = state
        .add_user(
            root.path(),
            snapshot("Example", PresetMode::Manual, Sections::new()).expect("definition"),
            &[],
            false,
        )
        .expect("add");
    for g in ["GROUP_A", "GROUP_B"] {
        state.group_mut(g).active_manual = id.clone();
    }
    let removed = state.remove_user(root.path(), &id).expect("remove");
    assert!(std::mem::take(
        &mut state.group_mut("GROUP_B").pending_manual_apply
    ));
    let edits = Sections::from([("lite".into(), json!({"cfg":{"on":true}}))]);
    state
        .group_mut("GROUP_B")
        .deleted_manual
        .as_mut()
        .expect("pending capture")
        .1 = Some(edits.clone());
    state.restore_user(root.path(), &removed).expect("undo");
    assert_eq!(state.groups["GROUP_B"].memory[&id], edits);
    assert_eq!(state.groups["GROUP_B"].active_manual, id);
    assert!(state.groups["GROUP_B"].pending_manual_apply);
    assert_eq!(state.groups["GROUP_A"].active_manual, id);
    assert!(!state.groups["GROUP_A"].pending_manual_apply);
}

/// Loading skips non-canonical and foreign files, then repairs both interrupted selections.
#[test]
fn p3_fix_reconcile_invalid_catalogue_selections() {
    let root = tempfile::tempdir().expect("profile");
    let mut state = PresetState::default();
    let id = state
        .add_user(
            root.path(),
            snapshot("Example", PresetMode::Manual, Sections::new()).expect("definition"),
            &[],
            true,
        )
        .expect("add");
    let wire = to_json(&state.users[0]);
    for name in [
        "foreign.json",
        "preset.txt",
        "00000000000000000000000000000000.json",
        "malformed.json",
    ] {
        fs::write(
            root.path().join(name),
            if name == "malformed.json" { "{" } else { &wire },
        )
        .expect("fixture");
    }
    let missing = new_id().expect("missing");
    let broken = new_id().expect("broken");
    fs::write(file(root.path(), &broken).expect("name"), "{").expect("corrupt");
    state.group_mut("GROUP_A").active_manual = missing;
    state.active_auto = broken;
    let mut state: PresetState = serde_json::from_value(json!(state)).expect("restart");
    state.load_users(root.path());
    assert_eq!(state.users.len(), 1);
    assert!(state.imported.contains(&id));
    assert_eq!(state.active_auto, mode_default(PresetMode::Auto));
    assert_eq!(
        state.groups["GROUP_A"].active_manual,
        mode_default(PresetMode::Manual)
    );
    assert!(state.groups["GROUP_A"].pending_manual_apply);
}

/// Undo resolves a name that another Save As occupied while the toast was up.
#[test]
fn p3_fix_undo_resolves_new_name_collision() {
    let root = tempfile::tempdir().expect("profile");
    let mut state = PresetState::default();
    let add = |s: &mut PresetState| {
        s.add_user(
            root.path(),
            snapshot("Example", PresetMode::Manual, Sections::new()).expect("snapshot"),
            &[],
            false,
        )
        .expect("add")
    };
    let id = add(&mut state);
    let removed = state.remove_user(root.path(), &id).expect("delete");
    add(&mut state);
    let restored = state.restore_user(root.path(), &removed).expect("undo");
    assert_eq!(restored, PresetName::Text("Example 2".into()));
    assert_eq!(
        read(&file(root.path(), &id).expect("path"))
            .expect("read")
            .name,
        PresetName::Text("Example 2".into())
    );
}

/// Reject invalid card geometry and display settings even when JSON primitive types match.
#[test]
fn p3_fix_detects_import_domains() {
    for fields in [
        json!({"medium":{"w":0,"h":0}}),
        json!({"mini":{"w":321}}),
        json!({"large":{"h":19}}),
        json!({"size":255}),
        json!({"delta_decimals":3}),
        json!({"mini":{"rail_w":6}}),
    ] {
        let p = snapshot(
            "Example",
            PresetMode::Manual,
            Sections::from([("detects".into(), fields)]),
        )
        .expect("snapshot");
        assert!(parse_preset(&to_json(&p)).is_err(), "{:?}", p.sections);
    }
}

/// Preserve known settings but drop arbitrary route-like strings in every portable map and list.
#[test]
fn p3_fix_export_filters_machine_keys() {
    let table =
        json!({"order":["core","coin","C:/example"],"visible":["core","coin","device_0001"]});
    let preset = snapshot(
        "Example",
        PresetMode::Manual,
        Sections::from([
            (
                "lite".into(),
                json!({"cfg":{"controls":{"header.clock":true,"C:/example":true}}}),
            ),
            ("columns".into(), json!({"orders":table,"report":table})),
        ]),
    )
    .expect("snapshot");
    let exported = to_export_json(&preset);
    let parsed = parse_preset(&exported).expect("portable");
    assert_eq!(
        parsed.sections["lite"]["cfg"]["controls"],
        json!({"header.clock":true})
    );
    for key in ["order", "visible"] {
        assert_eq!(parsed.sections["columns"]["orders"][key], json!(["core"]));
        assert_eq!(parsed.sections["columns"]["report"][key], json!(["coin"]));
    }
}

/// Another group's Manual gesture does not make this window's reset irreversible.
#[test]
fn p3_fix_reset_undo_survives_other_group() {
    let mut state = PresetState::default();
    let id = state.active("GROUP_A", PresetMode::Manual);
    state.reset("GROUP_A", &id, |_| Sections::new());
    let generation = state.reset_generation;
    state.switch_plan(
        "GROUP_B",
        PresetMode::Manual,
        &mode_default(PresetMode::Manual),
        Sections::new(),
        |_| Sections::new(),
    );
    assert!(state.undo_reset(generation).is_some());
}

/// A user preset only resets the sections it defines.
#[test]
fn p3_fix_partial_user_reset_is_clean() {
    let mut state = PresetState::default();
    let preset = snapshot(
        "Example",
        PresetMode::Manual,
        Sections::from([("chart_tabs".into(), json!(["main"]))]),
    )
    .expect("capture");
    let id = preset.id.clone();
    state.users.push(preset);
    state.remember(
        "GROUP_A",
        &id,
        Sections::from([
            ("mode".into(), json!("manual")),
            ("chart_tabs".into(), json!(["main"])),
        ]),
    );
    assert!(!state.is_edited("GROUP_A", &id, |_| Sections::new()));
}

/// A later schema may replace every field except its envelope version.
#[test]
fn p3_fix_version_precedes_schema() {
    let future = super::super::PRESET_FORMAT_VERSION + 1;
    assert_eq!(
        parse_preset(&json!({"format":future,"mode":"future"}).to_string()),
        Err(PresetError::UnsupportedFormat(future))
    );
}

/// The imported origin lives in the journal and survives a normal disk reload.
#[test]
fn p3_fix_import_marker_and_long_names() {
    let root = tempfile::tempdir().expect("profile");
    let mut state = PresetState::default();
    let mut p = snapshot("Example", PresetMode::Auto, Sections::new()).expect("capture");
    let id = state
        .add_user(root.path(), p.clone(), &[], true)
        .expect("import");
    let mut loaded: PresetState = serde_json::from_value(json!(state)).expect("restart");
    loaded.load_users(root.path());
    assert!(loaded.imported.contains(&id));
    p.name = PresetName::Text("W".repeat(65));
    let input = root.path().join("input.json");
    fs::write(&input, to_json(&p)).expect("fixture");
    assert!(read(&input).is_err());
}

/// A second import can reclaim the deleted UUID. Undo must leave that new file and selection alone.
#[test]
fn session_regression_same_import_during_delete_undo() {
    let root = tempfile::tempdir().expect("private profile");
    let mut state = PresetState::default();
    let mode = PresetMode::Manual;
    let p = snapshot("One", mode, Sections::new()).expect("source");
    let id = state
        .add_user(root.path(), p.clone(), &[], true)
        .expect("first");
    let memory = Sections::from([("chart_tabs".into(), json!(["main", "add"]))]);
    state.remember("UNIT_01", &id, memory.clone());
    let removed = state.remove_user(root.path(), &id).expect("remove");
    assert_eq!(
        state
            .add_user(root.path(), p.clone(), &[], true)
            .expect("second"),
        id
    );
    state.group_mut("UNIT_01").active_manual = id.clone();
    let name = state
        .restore_user(root.path(), &removed)
        .expect("restore as a separate copy");
    assert_eq!(name, PresetName::Text("One 2".into()));
    assert_eq!(state.active("UNIT_01", mode), id);
    let revived = &state
        .users
        .iter()
        .find(|p| p.name == name)
        .expect("restored")
        .id;
    assert_ne!(*revived, id);
    assert_eq!(state.groups["UNIT_01"].memory[revived], memory);
    assert!(!state.groups["UNIT_01"].memory.contains_key(&id));
    assert_eq!(
        read(&file(root.path(), &id).expect("path")).expect("new file"),
        p
    );
}

/// Disambiguation counts Unicode characters and stays within the requested mode, even on rename.
#[test]
fn checking_a_taken_name_suggests_without_saving() {
    let mut state = PresetState::default();
    let name = "界".repeat(64);
    let p = snapshot(&name, PresetMode::Manual, Sections::new()).expect("source");
    let id = p.id.clone();
    state.users.push(p);
    let check = |candidate: &str, mode, except| {
        state.check_name(candidate, mode, &["Reserved".into()], except)
    };
    assert_eq!(
        check(&name, PresetMode::Manual, None),
        Ok(NameCheck::Taken {
            free: "界".repeat(62) + " 2"
        })
    );
    assert_eq!(
        check(&name, PresetMode::Manual, Some(&id)),
        Ok(NameCheck::Available(name.clone()))
    );
    assert_eq!(
        check(&name, PresetMode::Auto, None),
        Ok(NameCheck::Available(name.clone()))
    );
    assert_eq!(
        check(" Reserved ", PresetMode::Auto, None),
        Ok(NameCheck::Taken {
            free: "Reserved 2".into()
        })
    );
    for bad in ["", " ", "O\nK", &"界".repeat(65)] {
        assert!(check(bad, PresetMode::Manual, None).is_err());
    }
    assert_eq!(state.users.len(), 1);
}

/// An export can lose a local selection before the destination even opens the file.
#[test]
fn export_names_only_the_tables_that_lost_their_core_selection() {
    let dir = tempfile::tempdir().expect("private profile");
    let input = dir.path().join("input.json");
    for (mode, key) in [
        (PresetMode::Manual, "blocks"),
        (PresetMode::Auto, "auto_blocks"),
    ] {
        let fields = Sections::from([(
            key.into(),
            json!({"entries": {
                "Orders": {"settings":{"kind":"table","cores":"all"}},
                "Orders~copy": {"settings":{"kind":"table","cores":{"uids":[91123]},"filter_row":false}},
                "Report": {"settings":{"kind":"report","table":{"cores":{"uids":[91124]}}}},
                "Log": {"settings":{"kind":"table","cores":"active"}}
            }}),
        )]);
        let mut p = snapshot("One", mode, fields).expect("definition");
        // A random UUID can itself contain the digits we are checking for.
        p.id = PresetId::user("sample");
        export(&input, &p).expect("portable copy");
        let text = fs::read_to_string(&input).expect("read export");
        assert!(!text.contains("91123") && !text.contains("91124"));
        let (clean, names) = read_import(&input).expect("import");
        assert_eq!(json!(names), json!(["Orders~copy", "Report"]));
        let data = &clean.sections[key]["entries"];
        assert_eq!(data["Orders~copy"]["settings"]["cores"], "all");
        assert_eq!(data["Report"]["settings"]["table"]["cores"], "all");
        assert_eq!(data["Log"]["settings"]["cores"], "active");
        assert!(!to_json(&clean).contains("cores_widened"));
        let wire: serde_json::Value = serde_json::from_str(&text).unwrap();
        let entries = &wire["sections"][key]["entries"];
        assert_eq!(entries["Orders~copy"]["cores_widened"], true);
        assert_eq!(entries["Report"]["cores_widened"], true);
        assert!(entries["Orders"].get("cores_widened").is_none());
        assert!(entries["Log"].get("cores_widened").is_none());
        for (table, flag) in [("Orders", json!("yes")), ("Log", json!(true))] {
            let mut malformed = wire.clone();
            malformed["sections"][key]["entries"][table]["cores_widened"] = flag;
            fs::write(&input, malformed.to_string()).expect("write fixture");
            assert!(read_import(&input).is_err());
        }
        export(&input, &clean).expect("re-export");
        assert_eq!(json!(read_import(&input).expect("re-import").1), json!([]));
    }
}

/// Preserve the fact that import removed a local restriction, never the source machine's IDs.
#[test]
fn imported_named_cores_record_the_widening_before_sanitization() {
    let dir = tempfile::tempdir().expect("private profile");
    let input = dir.path().join("input.json");
    for (mode, key) in [
        (PresetMode::Manual, "blocks"),
        (PresetMode::Auto, "auto_blocks"),
    ] {
        let fields = Sections::from([(
            key.into(),
            json!({"entries": {
                "Orders": {"settings":{"kind":"table","cores":{"uids":[41,42]}}}
            }}),
        )]);
        let p = snapshot("A", mode, fields).expect("definition");
        fs::write(&input, to_json(&p)).expect("local preset");
        let (clean, widened) = read_import(&input).expect("sanitize");
        assert_eq!(widened, ["Orders"]);
        assert_eq!(
            clean.sections[key]["entries"]["Orders"]["settings"]["cores"],
            "all"
        );
        fs::write(&input, to_json(&clean)).expect("portable preset");
        assert!(read_import(&input).expect("already wide").1.is_empty());
    }
}
