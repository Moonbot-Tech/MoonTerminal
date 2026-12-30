//! Partial journal recovery and version selection.

use super::*;
use serde_json::json;

/// A damaged instance must not seal the journal or admit a mismatched sibling.
#[test]
fn damaged_live_entry_keeps_the_rest_writable() {
    let dir = tempfile::tempdir().expect("private config");
    let path = dir.path().join("presets.json");
    let v = json!({"format":2, "groups":{"A":{"active_manual":"user.sample",
        "live_manual":{"engine":"future","blocks":{"entries":{
            "Orders":{"settings":{"kind":"chart","tabs":[]}},
            "Assets":{"future":true},"Log":{"header":false}},
            "shown":["Log","invalid"]}}}}});
    std::fs::write(&path, v.to_string()).expect("fixture");
    let LoadResult::Loaded(state) = PresetState::load_from(&path) else {
        panic!("journal lost")
    };
    let group = &state.groups["A"];
    assert_eq!(group.active_manual.0, "user.sample");
    assert_eq!(group.live_manual.engine, None);
    assert_eq!(group.live_manual.blocks.entries.len(), 1);
    assert_eq!(group.live_manual.blocks.entries["Log"].header, Some(false));
    assert_eq!(group.live_manual.blocks.shown, ["Log"]);
    toml_io::write_atomic(
        &path,
        &serde_json::to_vec(&state).expect("journal"),
        "presets.json",
    )
    .expect("still writable");
}

/// A transient undo snapshot must not raise the minimum reader version.
#[test]
fn deleted_memory_is_not_on_the_wire() {
    let mut state = PresetState::default();
    let memory = Sections::from([("blocks".into(), json!({"entries":{"Log":{"header":false}}}))]);
    state.group_mut("A").deleted_manual = Some((PresetId("user.sample".into()), Some(memory)));
    assert_eq!(state.wire_format(), 1);
}

/// A chosen tab changes navigation across switches, never the Reset affordance.
#[test]
fn session_regression_open_tab_is_remembered_but_not_edited() {
    let mut state = PresetState::default();
    for (mode, key) in [
        (PresetMode::Manual, "manual_dock"),
        (PresetMode::Auto, "auto_dock"),
    ] {
        let id = state.active("UNIT_01", mode);
        let tree = |tab: &str| {
            let strip = json!({"kind":"tabs","panels":["Orders","Log"],"active":tab});
            Sections::from([(
                key.into(),
                json!({"center":{"kind":"split","axis":"vertical",
                "children":[[strip,null],[{"kind":"panel","name":"Assets"},0.3]]}}),
            )])
        };
        state.remember("UNIT_01", &id, tree("Log"));
        assert!(!state.is_edited("UNIT_01", &id, |_| tree("Orders")));
        // The detached-slot capture path still needs to know that the saved choice changed.
        assert!(
            !codec(key)
                .unwrap()
                .equivalent(&tree("Orders")[key], &tree("Log")[key])
        );
        assert_eq!(
            state.resolved("UNIT_01", &id, |_| tree("Orders"))[key],
            tree("Log")[key]
        );
        let mut resized = tree("Log");
        resized.get_mut(key).expect("dock")["center"]["children"][1][1] = json!(0.4);
        state.remember("UNIT_01", &id, resized);
        assert!(state.is_edited("UNIT_01", &id, |_| tree("Orders")));
        let mut reordered = tree("Log");
        reordered.get_mut(key).expect("dock")["center"]["children"][0][0]["panels"] =
            json!(["Log", "Orders"]);
        state.remember("UNIT_01", &id, reordered);
        assert!(state.is_edited("UNIT_01", &id, |_| tree("Orders")));
    }
}
