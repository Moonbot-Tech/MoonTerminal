//! Persistent identities and version negotiation at the old reader's boundary.

use super::*;

/// A neutral document from another editor, without relying on the local writer.
fn own(mode: PresetMode) -> Sections {
    let (dock, blocks) = match mode {
        PresetMode::Manual => ("manual_dock", "blocks"),
        PresetMode::Auto => ("auto_dock", "auto_blocks"),
    };
    Sections::from([
        (
            dock.into(),
            json!({"engine":"editor", "center":{"kind":"tabs",
            "panels":["Button","Tile~copy"], "active":"Button"}}),
        ),
        (
            blocks.into(),
            json!({"entries":{
                "Button":{"settings":{"kind":"button","library":"00000000-0000-4000-8000-000000000001"}},
                "Tile~copy":{"settings":{"kind":"tile","library":"00000000-0000-4000-8000-000000000002"}}
            }}),
        ),
    ])
}

/// A desktop-only command and tile need both definitions after export or an immediate re-import.
#[test]
fn secondary_library_links_survive_the_combined_file_and_import() {
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        let (dock, key) = match mode {
            PresetMode::Manual => ("manual_dock", "windows"),
            PresetMode::Auto => ("auto_dock", "auto_windows"),
        };
        let mut sections = own(mode);
        let child = sections.remove(dock).unwrap();
        sections.insert(
            dock.into(),
            json!({"engine":"editor","center":{"kind":"panel","name":"Log"}}),
        );
        sections.insert(
            key.into(),
            json!({"windows":[{
                "id":"00000000-0000-4000-8000-000000000030","enabled":true,
                "rect":{"x":14,"y":22,"w":720,"h":540},"dock":child
            }]}),
        );
        sections.insert(
            sections::look::LookSection::key(mode).into(),
            json!({"theme":"obsidian","scale":125}),
        );
        sections.insert("own_blocks".into(),json!({
            "00000000-0000-4000-8000-000000000001": {"block":{"kind":"button"}},
            "00000000-0000-4000-8000-000000000002": {"block":{"kind":"tile", "cores":"all", "figure":{"source":"open_orders"}}}
        }));
        let original = user::snapshot("Desktop", mode, sections).unwrap();
        let mut state = PresetState::default();
        let (installed, transfer) = state
            .prepare_import(original, &[])
            .expect("secondary placements");
        assert_eq!((transfer.blocks, transfer.own), (3, 2));
        let (file, facts) = state.library.for_export(&installed).unwrap();
        assert_eq!(facts, transfer);
        let bytes = to_json(&file);
        let wire: serde_json::Value = serde_json::from_str(&bytes).unwrap();
        assert_eq!(wire["format"], 7);
        let mut next = PresetState::default();
        let (again, facts) = next
            .prepare_import(parse_preset(&bytes).unwrap(), &[])
            .unwrap();
        assert_eq!(facts, transfer);
        assert_eq!(again.sections[key], installed.sections[key]);
        let mut without = again.sections.clone();
        without.remove("blocks");
        without.remove("auto_blocks");
        assert_eq!(format_of(&without), 7);
        without.get_mut(key).unwrap()["windows"][0]["dock"]["center"] =
            json!({"kind":"panel","name":"News"});
        assert_eq!(format_of(&without), 6);
        without.remove(sections::look::LookSection::key(mode));
        assert_eq!(format_of(&without), 5);
    }
}

/// A reader unable to resolve the library must leave the entire choice untouched.
#[test]
fn own_entries_round_trip_at_their_minimum_file_number() {
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        let sections = own(mode);
        assert_eq!(format_of(&sections), 7);
        let preset = user::snapshot("Workspace", mode, sections).expect("definition");
        let text = to_json(&preset);
        assert_eq!(parse_local_preset(&text), Ok(preset));
        let mut document: serde_json::Value = serde_json::from_str(&text).expect("file");
        *document.get_mut("format").expect("version") = json!(2);
        assert!(parse_local_preset(&document.to_string()).is_err());
    }
}

/// A shared placement and a private appearance can coexist. Only what survives a
/// save determines the next reader, including after clearing the final override.
#[test]
fn appearance_and_library_negotiate_the_minimum_format_together() {
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        let look = sections::look::LookSection::key(mode);
        let mut preset = user::snapshot("Combined", mode, own(mode)).unwrap();
        let choice = json!({"theme":"obsidian","scale":125});
        preset.sections.insert(look.into(), choice.clone());
        let mut wire: serde_json::Value = serde_json::from_str(&to_json(&preset)).unwrap();
        assert_eq!(wire["format"], 7);
        assert_eq!(parse_local_preset(&wire.to_string()).unwrap(), preset);
        wire["format"] = json!(6);
        assert!(parse_local_preset(&wire.to_string()).is_err());
        preset.sections.retain(|key, _| key == look);
        let text = to_json(&preset);
        let wire: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(wire["format"], 6);
        assert_eq!(parse_preset(&text).unwrap().sections[look], choice);
        preset.sections.insert(look.into(), json!({}));
        let wire: serde_json::Value = serde_json::from_str(&to_json(&preset)).unwrap();
        assert_eq!(wire["format"], 1);
        assert!(wire["sections"].get(look).is_none());
    }
}

/// A missing chart or unrelated copy must never make the wrong button actionable.
#[test]
fn own_names_and_settings_must_agree() {
    let sections = own(PresetMode::Manual);
    let codec = codec("blocks").expect("codec");
    let mut value = sections["blocks"].clone();
    assert!(codec.validate(&value, PresetMode::Manual).is_ok());
    for (field, bad) in [
        ("kind", "tile"),
        ("library", "00000000-0000-0000-0000-000000000000"),
        ("library", "invalid"),
    ] {
        value.clone_from(&sections["blocks"]);
        *value
            .pointer_mut(&format!("/entries/Button/settings/{field}"))
            .expect("field") = json!(bad);
        assert!(codec.validate(&value, PresetMode::Manual).is_err());
    }
}

/// A newer selection or a lone live reference must survive downgrades and restarts.
#[test]
fn own_memory_and_live_settings_protect_the_journal() {
    let mut state = PresetState::default();
    let id = mode_default(PresetMode::Auto);
    let sections = own(PresetMode::Auto);
    state.remember("A", &id, sections.clone());
    assert_eq!(state.wire_format(), 7);
    state.auto_memory.clear();
    state.live_auto.blocks = serde_json::from_value(sections["auto_blocks"].clone()).expect("live");
    assert_eq!(state.wire_format(), 7);
    let dir = tempfile::tempdir().expect("profile");
    let path = dir.path().join("journal.json");
    std::fs::write(&path, state.journal_bytes().expect("bytes")).expect("journal");
    let LoadResult::Loaded(reloaded) = PresetState::load_from(&path) else {
        panic!("restart")
    };
    assert_eq!(reloaded.live_auto, state.live_auto);
}

/// A foreign file may contain local core numbers even if the sender skipped sanitization.
#[test]
fn import_reports_a_widened_own_tile_without_retaining_its_core() {
    let dir = tempfile::tempdir().expect("profile");
    let path = dir.path().join("share.json");
    let mut sections = own(PresetMode::Manual);
    sections.insert("own_blocks".into(), json!({
        "00000000-0000-4000-8000-000000000001": {"block":{"kind":"button"}},
        "00000000-0000-4000-8000-000000000002": {"block":{"kind":"tile", "cores":{"uids":[938773]}, "figure":{"source":"open_orders"}}}
    }));
    let source = json!({"format":7, "name":{"text":"Received"}, "id":"user.sample", "mode":"manual", "sections":sections});
    std::fs::write(&path, source.to_string()).expect("foreign file");
    let (preset, widened) = user::read_import(&path).expect("transfer");
    assert_eq!(widened, ["Tile~copy"]);
    assert!(!to_json(&preset).contains("938773"));
}
