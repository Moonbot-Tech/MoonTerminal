//! Public file and journal behavior without relying on the row model to build the input.

use super::*;
use serde_json::Value;

mod lifecycle;

/// A fixed fixture makes the reader independent of the model's serializer.
fn rows() -> Value {
    json!({
        "header": [
            {"kind":"control","place":"header.logo","key":"header.logo"},
            {"kind":"control","place":"header.workspace_mode","key":"header.workspace_mode"},
            {"kind":"control","place":"header.preset","key":"header.preset"},
            {"kind":"control","place":"header.core","key":"header.core"},
            {"kind":"control","place":"header.trade_mode","key":"header.trade_mode"},
            {"kind":"control","place":"header.update","key":"header.update"},
            {"kind":"control","place":"header.window_buttons","key":"header.window_buttons"}
        ],
        "trading": [
            {"kind":"control","place":"trading.size_buttons","key":"toolbar.size_buttons","count":2},
            {"kind":"control","place":"trading.stop_loss","key":"toolbar.stop_loss"}
        ],
        "chart": [],
        "detects": [],
        "Buttons": [{"kind":"control","place":"trading.sell_buttons","key":"toolbar.sell_buttons","count":4}]
    })
}

/// Use a user identity so import and local restore exercise distinct paths.
fn file(mode: PresetMode, key: &str, value: Value) -> Preset {
    let mut sections = Sections::new();
    if value.get("Buttons").is_some() {
        let dock = if mode == PresetMode::Manual {
            "manual_dock"
        } else {
            "auto_dock"
        };
        sections.insert(
            dock.into(),
            json!({"center":{"kind":"panel","name":"Buttons"}}),
        );
    }
    sections.insert(key.into(), value);
    user::snapshot("Sample", mode, sections).expect("snapshot")
}

/// The old writer treated button rows as opaque and advertised an unsafe reader version.
#[test]
fn files_require_four_only_when_rows_are_stored() {
    for (mode, key) in [
        (PresetMode::Manual, "bars"),
        (PresetMode::Auto, "auto_bars"),
    ] {
        let p = file(mode, key, rows());
        let local = to_json(&p);
        assert!(local.contains(r#""format": 4"#), "{key}");
        assert_eq!(parse_local_preset(&local), Ok(p.clone()));
        assert_eq!(parse_preset(&to_export_json(&p)), Ok(p));
        let other = if mode == PresetMode::Auto {
            "bars"
        } else {
            "auto_bars"
        };
        assert!(matches!(
            parse_local_preset(&to_json(&file(mode, other, rows()))),
            Err(PresetError::InvalidSection { key, .. }) if key == other
        ));
    }
    let old = file(PresetMode::Manual, "lite", json!({"cfg":{"on":false}}));
    let bytes = to_json(&old);
    assert!(bytes.contains(r#""format": 1"#));
    let mut resolved = old;
    resolved.sections.insert("bars".into(), json!("derive"));
    assert_eq!(to_json(&resolved), bytes);
    assert_eq!(to_export_json(&resolved), bytes);
    assert_eq!(
        parse_preset(&bytes.replace(r#""format": 1"#, r#""format": 3"#)),
        Err(PresetError::UnsupportedFormat(3))
    );
}

/// A newer action type must never be treated as an ordinary button on import.
#[test]
fn unrecognized_item_kinds_are_refused_even_under_an_old_envelope() {
    let mut value = rows();
    *value.pointer_mut("/Buttons/0/kind").expect("button") = json!("library");
    let mut input = json!(file(PresetMode::Manual, "bars", value));
    input
        .as_object_mut()
        .expect("envelope")
        .insert("format".into(), json!(1));
    assert!(matches!(
        parse_preset(&input.to_string()),
        Err(PresetError::InvalidSection { key, .. }) if key == "bars"
    ));
}

/// Preserve future settings locally without exposing their key or place through an exchange file.
#[test]
fn only_known_controls_cross_the_profile_boundary() {
    for (mode, key) in [
        (PresetMode::Manual, "bars"),
        (PresetMode::Auto, "auto_bars"),
    ] {
        let known = rows();
        let mut mixed = known.clone();
        let future = json!({"kind":"control","place":"chart.future","key":"chart.future"});
        mixed
            .get_mut("chart")
            .and_then(Value::as_array_mut)
            .expect("chart")
            .push(future);
        let source = file(mode, key, mixed);
        let local = to_json(&source);
        assert_eq!(parse_local_preset(&local).as_ref(), Ok(&source));
        assert_eq!(parse_preset(&local).expect("import").sections[key], known);
        let portable = to_export_json(&source);
        assert!(!portable.contains("future"));
        assert_eq!(
            parse_local_preset(&portable).expect("export").sections[key],
            known
        );
        assert_eq!(to_json(&source), local);
    }
}

/// A reset of a legacy definition must clear edits in the correct group or AUTO profile.
#[test]
fn lite_is_the_reset_source_for_both_memories() {
    for (mode, key) in [
        (PresetMode::Manual, "bars"),
        (PresetMode::Auto, "auto_bars"),
    ] {
        let p = file(mode, "lite", json!({"cfg":{"on":true,"sell_buttons":0}}));
        let id = p.id.clone();
        let mut original = p.sections.clone();
        original.insert(key.into(), json!("derive"));
        let mut state = PresetState::default();
        state.users.push(p);
        let factory = |_: &PresetId| unreachable!("stored file");
        state.remember("A", &id, file(mode, key, rows()).sections);
        assert!(state.is_edited("A", &id, factory));
        assert_eq!(state.is_edited("B", &id, factory), mode == PresetMode::Auto);
        assert_eq!(state.resolved("A", &id, factory)[key], rows());
        assert_eq!(state.wire_format(), 4);
        assert_eq!(state.reset("A", &id, factory), original);
        assert!(!state.is_edited("A", &id, factory));
        assert_eq!(state.wire_format(), 1);
        assert!(state.undo_reset(state.reset_generation).is_some());
        assert_eq!(state.resolved("A", &id, factory)[key], rows());
    }
}

/// Only a reader able to restore the chosen definition can rewrite its journal.
#[test]
fn references_protect_a_format_four_journal_against_a_draft_only_reader() {
    let mut state = PresetState::default();
    let p = file(PresetMode::Manual, "bars", rows());
    let id = p.id.clone();
    state.users.push(p);
    assert_eq!(state.wire_format(), 1);
    state.group_mut("A").active_manual = id;
    assert_eq!(state.wire_format(), 4);
    let data = state.journal_bytes().expect("journal");
    let dir = tempfile::tempdir().expect("profile");
    let path = dir.path().join("journal.json");
    std::fs::write(&path, &data).expect("journal");
    assert_eq!(
        PresetState::load_supported(&path, 3),
        LoadResult::Unreadable
    );
    assert!(toml_io::write_atomic(&path, b"{}", "journal").is_err());
    assert_eq!(std::fs::read(&path).expect("sealed bytes"), data);
    let LoadResult::Loaded(current) = PresetState::load_from(&path) else {
        panic!("this reader must accept the file");
    };
    assert_eq!(current.format, 4);
}
