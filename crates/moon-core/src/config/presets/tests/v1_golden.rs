//! Version 1 definitions and journal resolution before migration.

use super::*;
use serde_json::Value;

const BUILTINS: [(&str, &str); 4] = [
    (
        include_str!("../fixtures/v1/style_moonbot.json"),
        include_str!("../../../../../../assets/presets/style_moonbot.json"),
    ),
    (
        include_str!("../fixtures/v1/arbitrage.json"),
        include_str!("../../../../../../assets/presets/arbitrage.json"),
    ),
    (
        include_str!("../fixtures/v1/scalping.json"),
        include_str!("../../../../../../assets/presets/scalping.json"),
    ),
    (
        include_str!("../fixtures/v1/full_auto.json"),
        include_str!("../../../../../../assets/presets/full_auto.json"),
    ),
];

/// Resolve each active selection and all local and shared edits against the frozen catalogue.
fn resolved(state: &PresetState) -> Value {
    let builtins = BUILTINS.map(|(text, _)| parse_local_preset(text).expect("builtin"));
    let mut groups = serde_json::Map::new();
    for (group, entry) in &state.groups {
        let manual = state.active(group, PresetMode::Manual);
        let auto = state.active(group, PresetMode::Auto);
        let ids = [&manual, &auto]
            .into_iter()
            .chain(entry.memory.keys())
            .chain(state.auto_memory.keys())
            .chain(state.profile_memory.keys());
        let mut views = std::collections::BTreeMap::new();
        for id in ids {
            views.entry(&id.0).or_insert_with(|| {
                let mut result = state.resolved(group, id, |id| {
                    builtins
                        .iter()
                        .find(|p| p.id == *id)
                        .expect("missing definition or personal baseline")
                        .sections
                        .clone()
                });
                for section in CODECS {
                    if section
                        .implicit(&result)
                        .is_some_and(|empty| result.get(section.key()) == Some(&empty))
                    {
                        result.remove(section.key());
                    }
                }
                result
            });
        }
        groups.insert(
            group.clone(),
            json!({"manual": manual, "auto": auto, "resolved": views}),
        );
    }
    Value::Object(groups)
}

const USERS: [&str; 7] = [
    include_str!("../fixtures/v1/user_tabs.json"),
    include_str!("../fixtures/v1/user_controls.json"),
    include_str!("../fixtures/v1/user_sides.json"),
    include_str!("../fixtures/v1/user_columns.json"),
    include_str!("../fixtures/v1/user_auto.json"),
    include_str!("../fixtures/v1/user_full.json"),
    include_str!("../fixtures/v1/user_full_auto.json"),
];

/// Parse frozen JSON separately so an ignored field cannot disappear on both sides.
fn value(text: &str) -> Value {
    serde_json::from_str(text).expect("valid fixture")
}

/// A changed envelope or omitted section must not silently alter a v1 file.
#[test]
fn definitions_round_trip_without_losing_fields() {
    for (copy, shipped) in BUILTINS {
        assert_eq!(copy, shipped, "shipped preset changed");
    }
    for text in BUILTINS.map(|(copy, _)| copy).into_iter().chain(USERS) {
        let preset = parse_local_preset(text).expect("valid local preset");
        assert_eq!(value(&to_json(&preset)), value(text), "{}", preset.id.0);
    }
}

/// Load from an isolated profile because the recovery path may rename a bad journal.
fn load(text: &str) -> PresetState {
    let dir = tempfile::tempdir().expect("private config");
    let path = dir.path().join("presets.json");
    std::fs::write(&path, text).expect("journal");
    let LoadResult::Loaded(mut state) = PresetState::load_from(&path) else {
        panic!("v1 journal was not loaded");
    };
    let users = dir.path().join("presets");
    std::fs::create_dir(&users).expect("catalogue");
    for text in USERS {
        let id = parse_local_preset(text).expect("saved preset").id;
        let uuid = id.0.strip_prefix("user.").expect("user identity");
        std::fs::write(users.join(format!("{uuid}.json")), text).expect("definition");
    }
    assert!(!state.load_users(&users), "unexpected selection repair");
    assert_eq!(state.users.len(), USERS.len());
    *state
}

const JOURNAL: &str = include_str!("../fixtures/v1/journal.json");

/// Losing flags, an imported mark or a scoped edit changes the next workspace after restart.
#[test]
fn journal_keeps_every_field_and_resolves_both_modes() {
    let state = load(JOURNAL);
    assert_eq!(json!(state), value(JOURNAL));
    assert_eq!(
        resolved(&state),
        value(include_str!("../fixtures/v1/journal.expected.json"))
    );
}

/// Before the first measurement older journals carried no manual basis.
#[test]
fn absent_manual_basis_restores_legacy_geometry() {
    let mut old = value(JOURNAL);
    old.pointer_mut("/groups/GROUP_A")
        .and_then(Value::as_object_mut)
        .and_then(|entry| entry.remove("manual_basis"))
        .expect("recorded window basis");
    let state = load(&old.to_string());
    assert_eq!(
        state.groups["GROUP_A"].manual_basis,
        state::DockBasis::Legacy
    );
}
