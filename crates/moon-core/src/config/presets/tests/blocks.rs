//! Version negotiation, implicit defaults and profile protection across readers.

use super::*;

/// A partial definition must not reset unrelated settings.
#[test]
fn only_docks_imply_a_reset_target() {
    let mut state = PresetState::default();
    let id = mode_default(PresetMode::Manual);
    let dock =
        |_: &PresetId| Sections::from([("manual_dock".into(), json!({"center":{"kind":"empty"}}))]);
    let lite = Sections::from([("lite".into(), json!({}))]);
    let mut expected = lite.clone();
    expected.insert("bars".into(), json!("derive"));
    assert_eq!(state.resolved("A", &id, |_| lite.clone()), expected);
    state.remember(
        "A",
        &id,
        Sections::from([("blocks".into(), json!({"entries":{"Log":{"header":false}}}))]),
    );
    assert!(state.is_edited("A", &id, dock));
    assert_eq!(state.wire_format(), 2);
    let reset = state.reset("A", &id, dock);
    assert_eq!(reset["blocks"], json!({"entries":{},"shown":[]}));
    assert!(!state.is_edited("A", &id, dock));
    let preset = user::snapshot("Sample", PresetMode::Manual, reset).expect("capture");
    let saved: serde_json::Value = serde_json::from_str(&to_json(&preset)).expect("json");
    assert_eq!(saved["format"], 1);
    assert!(saved["sections"].get("blocks").is_none());
}

/// Protect both live records and references to definitions that v1 cannot open.
#[test]
fn marked_layout_and_referenced_definitions_need_two() {
    let mut tree = PresetTopology {
        center: PresetNode::Panel {
            name: "Orders~copy".into(),
            fixed_px: None,
            bare: false,
        },
        ..Default::default()
    };
    let section = |tree: &PresetTopology| Sections::from([("manual_dock".into(), json!(tree))]);
    assert_eq!(format_of(&section(&tree)), 2);
    assert!(
        sections::manual_dock::MANUAL_DOCK
            .validate(&json!(tree), PresetMode::Manual)
            .is_err()
    );
    tree.engine = Some(DockEngine::Editor);
    let preset = user::snapshot("Sample", PresetMode::Manual, section(&tree)).expect("capture");
    let saved = to_json(&preset);
    assert_eq!(parse_preset(&saved).expect("marked"), preset);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&saved).expect("file")["format"],
        2
    );
    let mut state = PresetState::default();
    let id = preset.id.clone();
    state.users.push(preset);
    assert_eq!(state.wire_format(), 1);
    state.group_mut("A").active_manual = id.clone();
    assert_eq!(state.wire_format(), 2);
    state.group_mut("A").active_manual = MINE_MANUAL.into();
    state.remember("A", &id, Sections::from([("lite".into(), json!({}))]));
    assert_eq!(state.wire_format(), 2);
    state.groups.clear();
    state.live_auto.pending_add.insert("ChartTabs~copy".into());
    assert_eq!(state.wire_format(), 2);
}

/// A clear is an edit only when removing the entry would reveal a shared choice.
#[test]
fn reset_restores_the_masked_auto_entry() {
    let mut state = PresetState::default();
    let id = mode_default(PresetMode::Auto);
    let factory = |_: &PresetId| {
        Sections::from([
            ("auto_dock".into(), json!({"center":{"kind":"empty"}})),
            (
                "auto_blocks".into(),
                json!({"entries":{"Orders":{"label":"Shared"}}}),
            ),
        ])
    };
    let local = |name: &str| Sections::from([("blocks".into(), json!({"entries":{(name):{}}}))]);
    state.remember("A", &id, local("Log"));
    assert!(!state.is_edited("A", &id, factory));
    state.remember("A", &id, local("Orders"));
    assert!(state.is_edited("A", &id, factory));
    assert!(!state.is_edited("B", &id, factory));
    let reset = state.reset("A", &id, factory);
    assert_eq!(reset["blocks"]["entries"], json!({}));
    assert_eq!(reset["auto_blocks"]["entries"]["Orders"]["label"], "Shared");
    assert!(!state.is_edited("A", &id, factory));
}

/// A higher envelope alone is enough for an old reader to drop a selection.
#[test]
fn selected_user_file_protects_the_journal_even_with_legacy_sections() {
    let temp = tempfile::tempdir().expect("private catalogue");
    let uuid = "00000000-0000-4000-8000-000000000022";
    let id = PresetId::user(uuid);
    let data =
        json!({"format":2, "mode":"manual", "name":{"text":"Sample"}, "id":id, "sections":{}});
    std::fs::write(temp.path().join(format!("{uuid}.json")), data.to_string()).expect("user file");
    let mut state = PresetState::default();
    state.group_mut("A").active_manual = id;
    assert!(!state.load_users(temp.path()));
    assert_eq!(state.wire_format(), 2);
}

/// A future preset survives import unchanged. Both supported journals remain readable.
#[test]
fn version_preflight_keeps_the_file_intact() {
    let temp = tempfile::tempdir().expect("private config");
    let path = temp.path().join("input.json");
    let bytes = br#"{"format":3,"mode":"future"}"#;
    std::fs::write(&path, bytes).expect("future");
    assert_eq!(user::read(&path), Err(PresetError::UnsupportedFormat(3)));
    assert_eq!(std::fs::read(&path).expect("original"), bytes);
    for (input, expected) in [("{}", 1), (r#"{"format":1}"#, 1), (r#"{"format":2}"#, 2)] {
        std::fs::write(&path, input).expect("journal");
        let LoadResult::Loaded(state) = PresetState::load_from(&path) else {
            panic!("journal")
        };
        assert_eq!(state.format, expected);
    }
}
