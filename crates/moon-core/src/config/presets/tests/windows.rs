//! Wire, restart and history checks that use only the public pre-window editing surface.

use super::*;
use serde_json::Value;

mod review;

const MODES: [(PresetMode, &str, &str); 2] = [
    (PresetMode::Manual, "manual_dock", "windows"),
    (PresetMode::Auto, "auto_dock", "auto_windows"),
];

/// A disconnected window still owns its panel and the saved restore bounds.
fn definition(mode: PresetMode, dock: &str, key: &str) -> Preset {
    let sections = Sections::from([
        (
            dock.into(),
            json!({"engine":"editor", "center":{"kind":"panel","name":"Log"}}),
        ),
        (
            key.into(),
            json!({
                "main":{"x":35,"y":44,"w":1440,"h":720,"maximized":true},
                "windows":[{
                    "id":"00000000-0000-4000-8000-000000000001",
                    "name":"Activity","enabled":false,
                    "rect":{"x":120,"y":80,"w":820,"h":500,"fullscreen":true,
                        "display_uuid":"00000000-0000-4000-8000-000000000042"},
                    "dock":{"engine":"editor","center":{"kind":"tabs","panels":["Orders","News"],"active":"Orders"}}
                }]
            }),
        ),
        (
            "blocks".into(),
            json!({"entries":{"Orders":{
                "label":"private","settings":{"kind":"table","cores":{"uids":[987654]}}
            }}}),
        ),
    ]);
    user::snapshot("Layout", mode, sections).expect("fixture")
}

/// Ignoring the section advertises an unsafe version and drops even the monitor during export.
#[test]
fn separate_windows_require_five_and_travel_without_local_accounts() {
    for (mode, dock, key) in MODES {
        let p = definition(mode, dock, key);
        let text = to_json(&p);
        assert!(text.contains(r#""format": 5"#), "{key}");
        assert_eq!(parse_local_preset(&text).unwrap(), p);
        let portable = to_export_json(&p);
        assert!(!portable.contains("987654"));
        assert!(!portable.contains("private"));
        let imported = parse_preset(&text).unwrap();
        assert_eq!(imported, parse_local_preset(&portable).unwrap());
        let mut expected = p.sections[key].clone();
        expected
            .pointer_mut("/windows/0")
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove("name");
        assert_eq!(imported.sections[key], expected);
        assert_eq!(
            imported.sections["blocks"]["entries"]["Orders"]["settings"]["cores"],
            "all"
        );
        assert_eq!(to_json(&p), text);
    }
}

/// A present, empty list owns the desktop. Omitting it leaves legacy files byte-identical.
#[test]
fn empty_and_absent_have_different_file_and_journal_versions() {
    for (mode, _, key) in MODES {
        let mut preset = user::snapshot("Empty", mode, Sections::new()).unwrap();
        let old = to_json(&preset);
        assert!(old.contains(r#""format": 1"#));
        preset.sections.insert(key.into(), json!({"windows":[]}));
        assert_eq!(format_of(&preset.sections), 5);
        assert_eq!(parse_preset(&to_export_json(&preset)).unwrap(), preset);
        let mut state = PresetState::default();
        state.users.push(preset.clone());
        assert_eq!(state.wire_format(), 1);
        state.switch_plan("A", mode, &preset.id, Sections::new(), |_| unreachable!());
        assert_eq!(state.wire_format(), 5);
        preset.sections.remove(key);
        assert_eq!(to_json(&preset), old);
        assert_eq!(to_export_json(&preset), old);
    }
}

/// Even a file with an understated envelope must not smuggle a malformed or duplicate dock in.
#[test]
fn damaged_or_reused_window_entries_are_refused_before_application() {
    for (mode, dock, key) in MODES {
        let p = definition(mode, dock, key);
        for (path, bad) in [
            ("/windows/0/dock/center/panels/1", json!("Log")),
            ("/windows/0/dock/center/panels/1", json!("Orders")),
            ("/windows/0/rect/w", json!(0)),
            ("/windows/0/rect/display_uuid", json!("not a display")),
            ("/windows/0/rect/fullscreen", json!("broken")),
            ("/windows/0/id", json!("bad")),
            ("/windows/0/name", json!("   ")),
            ("/windows/0/enabled", Value::Null),
        ] {
            let mut input = json!(p);
            let section = input.get_mut("sections").unwrap().get_mut(key).unwrap();
            *section.pointer_mut(path).expect("known field") = bad;
            input
                .as_object_mut()
                .unwrap()
                .insert("format".into(), json!(2));
            assert!(
                matches!(parse_preset(&input.to_string()), Err(PresetError::InvalidSection { key: k, .. }) if k == key),
                "{path}"
            );
        }
    }
}

/// A hidden panel in another window must never land in the main dock under its original name.
#[test]
fn closed_window_names_are_reserved_across_undo_and_restart() {
    for (mode, dock, key) in MODES {
        let mut p = definition(mode, dock, key);
        p.sections.remove("blocks");
        let mut draft =
            Draft::open(p.clone(), &[], 23, Default::default(), Default::default()).unwrap();
        let area = Area {
            size: [1100., 700.],
            gap: 8.,
        };
        let added = draft
            .apply(EditOp::Add(ids::BlockKind::Orders), area)
            .unwrap();
        assert!(added.name.starts_with("Orders~"));
        assert!(draft.undo());
        let mut restored: Draft =
            serde_json::from_slice(&serde_json::to_vec(&draft).unwrap()).unwrap();
        let mut current = p.sections.clone();
        restored.sections().merge_into(&mut current).unwrap();
        assert_eq!(current, p.sections);
        assert!(restored.redo());
        assert_eq!(
            restored.view().dock.panel_names(),
            ["Log", added.name.as_str()]
        );
    }
}

/// Remembering an owner's move must leave every other AUTO group on the shared window list.
#[test]
fn local_auto_geometry_is_an_edit_but_another_tab_is_navigation() {
    let mut state = PresetState::default();
    let p = definition(PresetMode::Auto, "auto_dock", "auto_windows");
    let id = p.id.clone();
    let mut local = p.sections["auto_windows"].clone();
    state.users.push(p);
    let factory = |_: &PresetId| unreachable!();
    *local.pointer_mut("/windows/0/dock/center/active").unwrap() = json!("News");
    state.remember(
        "A",
        &id,
        Sections::from([("windows".into(), local.clone())]),
    );
    assert!(!state.is_edited("A", &id, factory));
    *local.pointer_mut("/windows/0/rect/x").unwrap() = json!(300);
    state.remember(
        "A",
        &id,
        Sections::from([("windows".into(), local.clone())]),
    );
    assert!(state.is_edited("A", &id, factory));
    assert!(!state.is_edited("B", &id, factory));
    assert_eq!(state.resolved("A", &id, factory)["windows"], local);
    assert!(!state.resolved("B", &id, factory).contains_key("windows"));
    assert!(!state.reset("A", &id, factory).contains_key("windows"));
    assert!(state.undo_reset(state.reset_generation).is_some());
    assert_eq!(state.resolved("A", &id, factory)["windows"], local);
}

/// Rewriting an old definition must keep its exact prior pretty-printed bytes.
#[test]
fn unapplied_window_factory_does_not_change_legacy_files() {
    for old in [
        include_str!("../fixtures/v1/user_tabs.json"),
        include_str!("../fixtures/v1/user_auto.json"),
        include_str!("../fixtures/v1/user_columns.json"),
        include_str!("../fixtures/v1/user_controls.json"),
        include_str!("../fixtures/v1/user_sides.json"),
    ] {
        let p = parse_local_preset(old).unwrap();
        assert_eq!(to_json(&p), old.trim_end(), "{}", p.id.0);
    }
}

/// A later file must survive reading, a conflicting local save and an attempted deletion.
#[test]
fn unknown_window_format_never_replaces_a_newer_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = PresetState::default();
    let p = definition(PresetMode::Manual, "manual_dock", "windows");
    let path = user::file(dir.path(), &p.id).unwrap();
    let future = PRESET_FORMAT_VERSION + 1;
    let bytes = json!({"format":future,"mode":"newer"}).to_string();
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(
        user::read(&path),
        Err(PresetError::UnsupportedFormat(future))
    );
    let id = state.add_user(dir.path(), p.clone(), &[], false).unwrap();
    assert_ne!(id, p.id);
    state.users.push(p.clone());
    assert!(
        matches!(state.remove_user(dir.path(), &p.id), Err(PresetError::UnsupportedFormat(n)) if n == future)
    );
    assert_eq!(std::fs::read_to_string(path).unwrap(), bytes);
}

/// If the new list is only in redo, writing a version-three journal would silently lose the step.
#[test]
fn window_history_alone_protects_the_journal() {
    let p = definition(PresetMode::Manual, "manual_dock", "windows");
    let mut start = p.clone();
    start.sections.remove("windows");
    let mut draft = Draft::open(
        start.clone(),
        &[],
        9,
        Default::default(),
        Default::default(),
    )
    .unwrap();
    draft
        .apply(
            EditOp::Replace(p.sections.clone()),
            Area {
                size: [1100., 700.],
                gap: 8.,
            },
        )
        .unwrap();
    assert!(draft.undo());
    let mut state = PresetState::default();
    state.drafts.put(drafts::KeptDraft::new(
        Some("A".into()),
        None,
        "Layout".into(),
        edit::DraftRecord {
            definition_hash: drafts::definition_hash(&start),
            import_widened: false,
            draft,
        },
    ));
    let bytes = state.journal_bytes().unwrap();
    let mut restored: PresetState = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(restored.format, 5);
    let mut draft = restored
        .drafts
        .take(&p.id, p.mode)
        .unwrap()
        .record
        .draft
        .clone();
    assert!(draft.redo());
    assert_eq!(draft.section("windows"), p.sections.get("windows"));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("journal.json");
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(
        PresetState::load_supported(&path, 4),
        LoadResult::Unreadable
    );
    assert!(toml_io::write_atomic(&path, b"{}", "journal").is_err());
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}

/// A second window has its own Main, but settings cannot declare two or zero in one dock.
#[test]
fn chart_ownership_is_local_to_each_window_and_checked_even_when_disabled() {
    for (mode, dock, key) in MODES {
        let mut preset = definition(mode, dock, key);
        preset.sections.insert(
            dock.into(),
            json!({"engine":"editor","center":{"kind":"panel","name":"ChartTabs"}}),
        );
        let set = preset.sections.get_mut(key).unwrap();
        *set.pointer_mut("/windows/0/dock/center").unwrap() = json!({
            "kind":"tabs","panels":["ChartTabs~aaaa","ChartTabs~bbbb"],"active":"ChartTabs~aaaa"
        });
        let entries = if mode == PresetMode::Auto {
            "auto_blocks"
        } else {
            "blocks"
        };
        let chart = |kind: &str| json!({"settings":{"kind":"chart","tabs":[{"id":"one","kind":kind,"core":"active","coin":"stack"}]}});
        for (one, two, valid) in [
            ("main", "add", true),
            ("main", "main", false),
            ("add", "custom", false),
        ] {
            preset.sections.insert(
                entries.into(),
                json!({"entries":{
                    "ChartTabs~aaaa": chart(one), "ChartTabs~bbbb": chart(two)
                }}),
            );
            let text = to_json(&preset);
            let result = parse_local_preset(&text);
            if valid {
                assert_eq!(result, Ok(preset.clone()));
            } else {
                assert!(
                    matches!(result, Err(PresetError::InvalidSection { key: k, .. }) if k == key)
                );
            }
        }
    }
}

/// A row belongs to its panel even in a disabled dock. A stale copy must still be retired.
#[test]
fn parsing_preserves_only_button_rows_with_a_home_in_any_dock() {
    for (mode, dock, key) in MODES {
        let mut p = definition(mode, dock, key);
        *p.sections
            .get_mut(key)
            .unwrap()
            .pointer_mut("/windows/0/dock/center")
            .unwrap() = json!({"kind":"panel","name":"Buttons"});
        let rows = if mode == PresetMode::Auto {
            "auto_bars"
        } else {
            "bars"
        };
        let mut value = serde_json::json!(sections::bars::derive(&|_| true, 6, 6));
        let panels = value.as_object_mut().unwrap();
        panels.insert("Buttons".into(), json!([{"kind":"control","place":"trading.sell_buttons~abcd","key":"toolbar.sell_buttons","count":4}]));
        panels.insert("Buttons~lost".into(), json!([]));
        p.sections.insert(rows.into(), value);
        let parsed = parse_local_preset(&to_json(&p)).unwrap();
        assert_eq!(
            parsed.sections[rows]["Buttons"],
            p.sections[rows]["Buttons"]
        );
        assert!(parsed.sections[rows].get("Buttons~lost").is_none());
    }
}

/// Losing either identity uniqueness or the name check makes a rename or a drag ambiguous.
#[test]
fn window_ids_names_and_mode_are_checked_as_a_whole() {
    for field in ["id", "name"] {
        let mut p = definition(PresetMode::Manual, "manual_dock", "windows");
        let list = p
            .sections
            .get_mut("windows")
            .unwrap()
            .get_mut("windows")
            .unwrap()
            .as_array_mut()
            .unwrap();
        let mut second = list[0].clone();
        *second.get_mut("dock").unwrap() = json!({"center":{"kind":"empty"}});
        if field == "id" {
            *second.get_mut("name").unwrap() = json!("Another");
        } else {
            *second.get_mut("id").unwrap() = json!("00000000-0000-4000-8000-000000000002");
        }
        list.push(second);
        assert!(
            matches!(parse_local_preset(&to_json(&p)), Err(PresetError::InvalidSection { key, .. }) if key == "windows")
        );
    }
    let wrong = definition(PresetMode::Manual, "manual_dock", "auto_windows");
    assert!(
        matches!(parse_local_preset(&to_json(&wrong)), Err(PresetError::InvalidSection { key, .. }) if key == "auto_windows")
    );
}
