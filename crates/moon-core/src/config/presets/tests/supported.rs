//! Section availability is independent of the largest file number a reader knows.

use super::*;

/// A recognized setting must not make a mixed definition eligible for partial application.
#[test]
fn unknown_section_protects_the_whole_definition_after_v1() {
    let dir = tempfile::tempdir().expect("profile");
    let preset = user::snapshot("One", PresetMode::Manual, Sections::new()).expect("identity");
    let path = user::file(dir.path(), &preset.id).expect("canonical path");
    let mut document = json!({
        "format": 1, "id": preset.id, "name": {"text":"One"}, "mode":"manual",
        "sections":{"mode":"manual", "unavailable_section":{"rows":[]}}
    });
    let legacy = document.to_string();
    assert_eq!(parse_preset(&legacy).expect("legacy").sections.len(), 2);
    for version in [2, 4, 5, 6, 7] {
        document["format"] = json!(version);
        let text = document.to_string();
        std::fs::write(&path, &text).expect("definition");
        for result in [
            parse_preset(&text),
            parse_local_preset(&text),
            user::read(&path),
        ] {
            assert_eq!(result, Err(PresetError::UnsupportedFormat(version)));
        }
        let mut state = PresetState::default();
        state.load_users(dir.path());
        assert!(state.users.is_empty());
        assert!(state.remove_user(dir.path(), &preset.id).is_err());
        let next = state
            .add_user(dir.path(), preset.clone(), &[], false)
            .expect("fresh id");
        assert_ne!(next, preset.id);
        assert_eq!(std::fs::read_to_string(&path).expect("preserved"), text);
        state.remove_user(dir.path(), &next).expect("remove copy");
    }
}

/// The same rule covers every journal map, including the draft-recovery exception for version three.
#[test]
fn unknown_section_seals_the_journal_in_every_memory_scope() {
    let dir = tempfile::tempdir().expect("profile");
    let sections = json!({"mode":"auto", "unavailable_section":{}});
    let memory = json!({"builtin.full_auto": sections});
    for (index, mut journal) in [
        json!({"groups":{"UNIT_01":{"memory":memory}}}),
        json!({"auto_memory":memory}),
        json!({"profile_memory":memory}),
        json!({"auto_baselines":memory}),
        json!({"baselines":{"UNIT_01":memory}}),
    ]
    .into_iter()
    .enumerate()
    {
        for version in [1, 2, 3, 4, 5, 6, 7] {
            journal["format"] = json!(version);
            journal["drafts"] = json!({"records":[]});
            let path = dir.path().join(format!("journal-{index}-{version}.json"));
            let bytes = journal.to_string();
            std::fs::write(&path, &bytes).expect("journal");
            let loaded = PresetState::load_from(&path);
            if version == 1 {
                assert!(matches!(loaded, LoadResult::Loaded(_)));
                continue;
            }
            assert_eq!(loaded, LoadResult::Unreadable);
            assert!(toml_io::write_atomic(&path, b"{}", "journal").is_err());
            assert_eq!(std::fs::read_to_string(&path).expect("preserved"), bytes);
        }
    }
}
