//! Non-editor consumers must not lose control rows or share a private window label.

use super::*;
use crate::config::presets::sections::bars;

/// A synthetic section supplied by the catalogue imposes no reader requirement.
#[test]
fn absent_windows_do_not_upgrade_a_journal() {
    for (_, _, key) in MODES {
        let sections = Sections::from([(key.into(), Value::Null)]);
        assert_eq!(format_of(&sections), 1);
    }
}

/// The portable file must not identify a user's machines or accounts through a window title.
#[test]
fn exported_window_names_come_from_the_blocks() {
    for (mode, dock, key) in MODES {
        let mut p = definition(mode, dock, key);
        *p.sections
            .get_mut(key)
            .unwrap()
            .pointer_mut("/windows/0/name")
            .unwrap() = json!("Private account");
        let text = to_export_json(&p);
        assert!(!text.contains("Private account"));
        let file = parse_local_preset(&text).unwrap();
        assert!(file.sections[key]["windows"][0].get("name").is_none());
        let windows = sections::windows::effective(&file.sections, mode)
            .unwrap()
            .unwrap();
        assert_eq!(
            windows.windows[0].visible_kinds(),
            [sections::windows::WindowBlock::Panel(
                ids::BlockKind::Orders
            )]
        );
        assert!(to_json(&p).contains("Private account"));
    }
}

/// The reset call receives just the main dock. The separate panel can come from either memory
/// or the definition and keeps its actual placements, not a newly created empty row.
#[test]
fn main_dock_reset_keeps_separate_button_rows() {
    for (mode, dock, key) in MODES {
        for remembered in [false, true] {
            let mut state = PresetState::default();
            let mut p = definition(mode, dock, key);
            let id = p.id.clone();
            *p.sections
                .get_mut(key)
                .unwrap()
                .pointer_mut("/windows/0/dock/center")
                .unwrap() = json!({"kind":"panel","name":"Buttons"});
            let reset = Sections::from([(dock.into(), p.sections[dock].clone())]);
            if remembered {
                let set = p.sections.remove(key).unwrap();
                state.remember("A", &id, Sections::from([(key.into(), set)]));
            }
            state.users.push(p);
            let mut rows = json!(bars::derive(&|_| true, 6, 6));
            let items = json!([{"kind":"control","place":"trading.sell_buttons~abcd","key":"toolbar.sell_buttons","count":4}]);
            rows.as_object_mut()
                .unwrap()
                .insert("Buttons".into(), items.clone());
            let row_key = bars::for_mode(mode).key();
            state.remember("A", &id, Sections::from([(row_key.into(), rows.clone())]));
            let live = match mode {
                PresetMode::Manual => {
                    let group = state.group_mut("A");
                    group.active_manual = id.clone();
                    &mut group.live_manual
                }
                PresetMode::Auto => {
                    state.active_auto = id.clone();
                    &mut state.live_auto
                }
            };
            live.bars = Some(serde_json::from_value(rows).unwrap());
            state.reconcile_dock_rows("A", mode, &reset, |_| unreachable!());
            let (memory, live) = match mode {
                PresetMode::Manual => (&state.groups["A"].memory, &state.groups["A"].live_manual),
                PresetMode::Auto => (&state.auto_memory, &state.live_auto),
            };
            assert_eq!(memory[&id][row_key]["Buttons"], items);
            assert_eq!(json!(live.bars)["Buttons"], items);
        }
    }
}

/// Active leaves name a window in display order. Copies and unknown panels never leak text.
#[test]
fn portable_titles_count_only_distinct_visible_block_kinds() {
    let mut p = definition(PresetMode::Manual, "manual_dock", "windows");
    let section = p.sections.get_mut("windows").unwrap();
    *section.pointer_mut("/windows/0/dock/center").unwrap() = json!({
        "kind":"split", "axis":"horizontal","children":[
            [{"kind":"tabs","panels":["News","Orders"],"active":"Orders"}, null],
            [{"kind":"panel","name":"Orders~aaaa"}, null],
            [{"kind":"panel","name":"Buttons"}, null],
            [{"kind":"panel","name":"Log~aaaa"}, null]
        ]
    });
    let text = to_export_json(&p);
    let imported = parse_preset(&text).unwrap();
    use sections::windows::WindowBlock::{Buttons, Panel};
    let windows = sections::windows::effective(&imported.sections, PresetMode::Manual)
        .unwrap()
        .unwrap();
    assert_eq!(
        windows.windows[0].visible_kinds(),
        [
            Panel(ids::BlockKind::Orders),
            Buttons,
            Panel(ids::BlockKind::Log)
        ]
    );
    // The local core list was widened exactly once, on the first transfer. Import consumes the
    // notice, so every other field must survive that boundary and later exports are byte-stable.
    let mut expected: Value = serde_json::from_str(&text).unwrap();
    let entry = expected
        .pointer_mut("/sections/blocks/entries/Orders")
        .unwrap()
        .as_object_mut()
        .unwrap();
    assert_eq!(entry.remove("cores_widened"), Some(json!(true)));
    let shared = to_export_json(&imported);
    assert_eq!(serde_json::from_str::<Value>(&shared).unwrap(), expected);
    assert_eq!(to_export_json(&parse_preset(&shared).unwrap()), shared);
}

/// A complete editor patch must override the last capture even when a shipped layout has windows.
/// Live partial captures without window information must still preserve the current decision.
#[test]
fn followup_disabling_remembered_windows_survives_switches_and_restart() {
    use crate::config::presets::edit::WindowOp;
    for (mode, dock, key) in MODES {
        for supplied in [false, true] {
            let mut state = PresetState::default();
            let mut p = definition(mode, dock, key);
            p.sections.remove("blocks");
            let id = PresetId::from("builtin.layout");
            let mut defaults = p.sections.clone();
            if !supplied {
                defaults.remove(key);
            }
            let factory = |which: &PresetId| {
                if which == &id {
                    defaults.clone()
                } else {
                    Sections::new()
                }
            };
            for group in ["A", "B"] {
                state.remember(group, &id, p.sections.clone());
                if mode == PresetMode::Auto {
                    state.remember(
                        group,
                        &id,
                        Sections::from([("windows".into(), p.sections[key].clone())]),
                    );
                }
                state.remember(
                    group,
                    &id,
                    Sections::from([(dock.into(), p.sections[dock].clone())]),
                );
                assert!(state.resolved(group, &id, factory).contains_key(key));
            }
            p.sections = state.resolved("A", &id, factory);
            let mut draft =
                Draft::open(p.clone(), &[], 42, Default::default(), Default::default()).unwrap();
            draft.apply_window(WindowOp::Disable, 6., 1.).unwrap();
            let mut merged = p.sections.clone();
            draft.sections().merge_into(&mut merged).unwrap();
            let file = to_json(&Preset {
                sections: merged.clone(),
                ..p
            });
            assert!(!file.contains("windows"));
            state.remember("A", &id, merged.clone());
            if mode == PresetMode::Manual {
                // A following MANUAL group gets the same patch. AUTO has one shared edit.
                state.remember("B", &id, merged);
            }
            let mut state: PresetState =
                serde_json::from_slice(&state.journal_bytes().unwrap()).unwrap();
            for group in ["A", "B"] {
                let restored = state.switch_plan(group, mode, &id, Sections::new(), factory);
                assert!(!restored.contains_key("windows"), "{mode:?} {group}");
                assert!(!restored.contains_key("auto_windows"), "{mode:?} {group}");
                assert_eq!(state.is_edited(group, &id, factory), supplied);
                assert_eq!(state.reset(group, &id, factory).contains_key(key), supplied);
                assert!(state.undo_reset(state.reset_generation).is_some());
                assert!(!state.resolved(group, &id, factory).contains_key(key));
            }
        }
    }
}

/// A rewritten AUTO definition cannot retain a stale local move in another terminal.
#[test]
fn followup_removed_auto_definition_cannot_be_revived_by_a_peer() {
    let mut state = PresetState::default();
    let mut p = definition(PresetMode::Auto, "auto_dock", "auto_windows");
    let id = p.id.clone();
    let previous = p.sections.remove("auto_windows").unwrap();
    state.remember("B", &id, Sections::from([("windows".into(), previous)]));
    state.users.push(p);
    let restored = state.resolved("B", &id, |_| unreachable!());
    assert!(!restored.contains_key("windows"));
    assert!(!state.is_edited("B", &id, |_| unreachable!()));
}

/// A stored false or null in an optional field is as valid as omitting the same field.
#[test]
fn followup_explicit_topology_defaults_are_valid_in_separate_docks() {
    for (mode, dock, key) in MODES {
        let mut p = definition(mode, dock, key);
        let explicit = json!({
            "center":{"kind":"panel","name":"News","fixed_px":null,"bare":false},
            "engine":null, "rail_width":null, "exchange_books":null,
            "left_closed":false,"right_closed":false,"bottom_closed":false,
            "left":null, "right":null, "bottom":null
        });
        codec(dock).unwrap().validate(&explicit, mode).unwrap();
        *p.sections
            .get_mut(key)
            .unwrap()
            .pointer_mut("/windows/0/dock")
            .unwrap() = explicit;
        assert_eq!(parse_local_preset(&to_json(&p)), Ok(p));
    }
}

/// Omitted names follow the visible blocks. A portable file must not freeze any localized text.
#[test]
fn delta_automatic_titles_survive_files_and_drafts_without_storing_labels() {
    for (mode, dock, key) in MODES {
        let p = definition(mode, dock, key);
        let wire: Value = serde_json::from_str(&to_export_json(&p)).unwrap();
        assert!(wire["sections"][key]["windows"][0].get("name").is_none());
        let mut automatic = p;
        automatic
            .sections
            .get_mut(key)
            .unwrap()
            .pointer_mut("/windows/0")
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove("name");
        assert_eq!(parse_local_preset(&to_json(&automatic)).unwrap(), automatic);
        let draft =
            Draft::open(automatic, &[], 23, Default::default(), Default::default()).unwrap();
        let restored: Draft = serde_json::from_slice(&serde_json::to_vec(&draft).unwrap()).unwrap();
        let set = restored.view().windows.as_ref().unwrap();
        assert!(json!(set)["windows"][0].get("name").is_none());
    }
}

/// A built-in definition does not live in the user catalogue or either memory layer.
#[test]
fn delta_dock_reset_resolves_the_built_in_definition() {
    for (mode, dock, key) in MODES {
        let mut state = PresetState::default();
        let mut p = definition(mode, dock, key);
        let id = PresetId::from("builtin.layout");
        *p.sections
            .get_mut(key)
            .unwrap()
            .pointer_mut("/windows/0/dock/center")
            .unwrap() = json!({"kind":"panel","name":"Buttons"});
        let main = Sections::from([(dock.into(), p.sections[dock].clone())]);
        let mut rows = json!(bars::derive(&|_| true, 6, 6));
        let items = json!([{"kind":"control","place":"trading.sell_buttons~abcd","key":"toolbar.sell_buttons","count":4}]);
        rows.as_object_mut()
            .unwrap()
            .insert("Buttons".into(), items.clone());
        let row_key = bars::for_mode(mode).key();
        state.remember("A", &id, Sections::from([(row_key.into(), rows)]));
        match mode {
            PresetMode::Manual => state.group_mut("A").active_manual = id.clone(),
            PresetMode::Auto => state.active_auto = id.clone(),
        }
        state.reconcile_dock_rows("A", mode, &main, |_| p.sections.clone());
        let memory = match mode {
            PresetMode::Manual => &state.groups["A"].memory,
            PresetMode::Auto => &state.auto_memory,
        };
        assert_eq!(memory[&id][row_key]["Buttons"], items);
    }
}
