//! Exercise the public journal, editor and file boundaries independently of the row operations.

use super::*;
use crate::config::presets::ids::BlockKind;

const AREA: Area = Area {
    size: [1600., 900.],
    gap: 8.,
};
const MODES: [(PresetMode, &str, &str); 2] = [
    (PresetMode::Manual, "bars", "manual_dock"),
    (PresetMode::Auto, "auto_bars", "auto_dock"),
];

/// A reset can add a synthetic marker to the live capture or remove one from a definition.
#[test]
fn reset_collapses_implicit_rows_in_both_directions() {
    for (mode, key, _) in MODES {
        for initially_marked in [false, true] {
            let mut preset = file(mode, "lite", json!({"cfg":{"on":true}}));
            let mut reset = preset.sections.clone();
            let marked = if initially_marked {
                &mut preset.sections
            } else {
                &mut reset
            };
            marked.insert(key.into(), json!("derive"));
            let mut draft =
                Draft::open(preset, &[], 12, Default::default(), Default::default()).unwrap();
            draft
                .apply(EditOp::Add(BlockKind::Figures), AREA)
                .expect("add");
            assert!(draft.is_changed());
            draft.apply(EditOp::Replace(reset), AREA).expect("reset");
            assert!(!draft.is_changed(), "{mode:?} marked={initially_marked}");
            assert_eq!(draft.section(key), draft.start().get(key));
            let saved = draft.save(AREA).unwrap();
            assert!(saved.changes.changed.is_empty() && saved.changes.removed.is_empty());
            assert!(draft.undo() && draft.is_changed());
            assert!(draft.redo() && !draft.is_changed());
        }
    }
}

/// A marker clears earlier overrides without turning into an override in its own right.
#[test]
fn remembering_a_reset_removes_stale_rows_from_the_journal() {
    for (mode, key, _) in MODES {
        let mut state = PresetState::default();
        let id = state.active("A", mode);
        let reset = Sections::from([(key.into(), json!("derive"))]);
        let empty = |_: &PresetId| Sections::new();
        assert!(!state.edited_after_capture("A", &id, empty, reset.clone(), |_, _| {}));
        state.remember("A", &id, Sections::from([(key.into(), rows())]));
        assert_eq!(state.wire_format(), 4);
        state.remember("A", &id, reset);
        let bytes = state.journal_bytes().unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("derive"));
        let saved: PresetState = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(saved.format, 1);
        assert!(saved.resolved("A", &id, empty).is_empty());
    }
}

/// Omitting Lite and rows means keep the old live state. A Lite definition requests inheritance.
#[test]
fn plans_distinguish_reset_from_partial_presets() {
    for (mode, key, _) in MODES {
        let mut state = PresetState::default();
        let preset = file(mode, "lite", json!({"cfg":{"on":true,"sell_buttons":2}}));
        let id = preset.id.clone();
        let mut expected = preset.sections.clone();
        expected.insert(key.into(), json!("derive"));
        state.users.push(preset);
        let blank = |_: &PresetId| Sections::new();
        assert_eq!(state.resolved("A", &id, blank), expected);
        let old = file(mode, key, rows()).sections;
        assert_eq!(
            state.switch_plan("A", mode, &id, old.clone(), blank),
            expected
        );
        state.remember("A", &id, old);
        assert_eq!(state.resolved("A", &id, blank)[key], rows());
        assert_eq!(state.reset("A", &id, blank), expected);
        let partial = file(mode, "mode", json!(mode));
        let other = partial.id.clone();
        let wanted = partial.sections.clone();
        state.users.push(partial);
        assert_eq!(
            state.switch_plan("A", mode, &other, Sections::new(), blank),
            wanted
        );
        assert_eq!(state.reset("A", &other, blank), wanted);
    }
}

/// A portable row belongs only to a panel in the matching dock, including an inactive tab.
#[test]
fn file_read_reconciles_panel_names_and_contents_for_both_modes() {
    for (mode, key, dock) in MODES {
        let mut preset = file(mode, key, rows());
        preset.sections.insert(
            dock.into(),
            json!({
                "engine":"editor", "center":{"kind":"tabs","panels":["Orders","Buttons~abcd"],"active":"Orders"}
            }),
        );
        let bytes = to_json(&preset);
        for parsed in [parse_local_preset(&bytes), parse_preset(&bytes)] {
            let parsed = parsed.expect("valid file");
            let section = &parsed.sections[key];
            assert!(section.get("Buttons").is_none());
            assert!(section.get("Orders").is_none());
            assert_eq!(section.get("Buttons~abcd"), Some(&json!([])));
        }
        preset.sections.remove(dock);
        assert!(
            parse_preset(&to_json(&preset)).unwrap().sections[key]
                .get("Buttons")
                .is_none()
        );
    }
}

/// Undo must restore the removed panel's exact buttons, not just its place in the dock.
#[test]
fn removing_a_dock_panel_and_undoing_it_moves_the_row_too() {
    let mut preset = file(PresetMode::Manual, "bars", rows());
    preset.sections.insert(
        "manual_dock".into(),
        json!({
            "center":{"kind":"tabs","panels":["Orders","Buttons"],"active":"Buttons"}
        }),
    );
    let mut draft = Draft::open(preset, &[], 7, Default::default(), Default::default()).unwrap();
    draft
        .apply(EditOp::Remove("Buttons".into()), AREA)
        .expect("remove");
    assert!(draft.section("bars").unwrap().get("Buttons").is_none());
    assert!(draft.undo());
    assert_eq!(draft.section("bars"), Some(&rows()));
    assert!(draft.redo());
    assert!(draft.section("bars").unwrap().get("Buttons").is_none());
}

/// Splitting copies among several rows cannot bypass the document-wide work bound.
#[test]
fn too_many_placements_are_refused_before_any_panel_is_dropped() {
    let mut value = rows();
    let used = value
        .as_object()
        .unwrap()
        .values()
        .map(|r| r.as_array().unwrap().len())
        .sum::<usize>();
    for i in used..512 {
        let list = if i % 2 == 0 { "trading" } else { "chart" };
        value
            .get_mut(list)
            .unwrap()
            .as_array_mut()
            .unwrap()
            .push(json!({
                "kind":"control", "key":"header.clock", "place":format!("header.clock~{i:08x}")
            }));
    }
    let read = |value| parse_local_preset(&to_json(&file(PresetMode::Manual, "bars", value)));
    assert!(read(value.clone()).is_ok());
    value
        .get_mut("chart")
        .unwrap()
        .as_array_mut()
        .unwrap()
        .push(json!({
            "kind":"control", "key":"header.clock", "place":"header.clock"
        }));
    assert!(matches!(read(value), Err(PresetError::InvalidSection { key, .. }) if key == "bars"));
}

/// A detached panel disappears from the editor projection, while its slot still owns the buttons.
#[test]
fn detached_button_panel_survives_an_edit_elsewhere_and_both_history_directions() {
    let mut preset = file(PresetMode::Manual, "bars", rows());
    preset.sections.insert("manual_dock".into(), json!({
        "engine":"editor", "center":{"kind":"tabs","panels":["Orders","Buttons"],"active":"Orders"}
    }));
    let mut draft = Draft::open(
        preset.clone(),
        &["Buttons".into()],
        7,
        Default::default(),
        Default::default(),
    )
    .expect("detached button panel");
    assert_eq!(draft.view().dock.panel_names(), ["Orders"]);
    assert_ne!(draft.issue_button_panel(), "Buttons");
    let check = |draft: &Draft| {
        assert_eq!(draft.section("bars"), Some(&rows()));
        let dock: PresetTopology =
            serde_json::from_value(draft.section("manual_dock").unwrap().clone()).unwrap();
        assert!(dock.panel_names().iter().any(|name| name == "Buttons"));
        assert!(
            !draft
                .view()
                .dock
                .panel_names()
                .iter()
                .any(|name| name == "Buttons")
        );
    };
    draft
        .apply(EditOp::Add(BlockKind::Figures), AREA)
        .expect("unrelated change");
    check(&draft);
    assert!(draft.undo());
    check(&draft);
    assert!(draft.redo());
    check(&draft);
    assert!(matches!(
        Draft::open(
            preset,
            &["Buttons~!".into()],
            7,
            Default::default(),
            Default::default()
        ),
        Err(EditError::InvalidDetached)
    ));
}

/// The live chart strip can already contain more tabs than a shipped definition requests.
#[test]
fn additive_reset_keeps_extra_tabs_and_still_closes_without_a_patch() {
    let mut preset = file(PresetMode::Manual, "lite", json!({"cfg":{"on":false}}));
    preset.sections.insert(
        "manual_dock".into(),
        json!({"center":{"kind":"panel","name":"ChartTabs"}}),
    );
    preset
        .sections
        .insert("chart_tabs".into(), json!(["main", "add"]));
    let mut reset = preset.sections.clone();
    reset.insert("chart_tabs".into(), json!(["main"]));
    reset.insert("bars".into(), json!("derive"));
    let mut draft = Draft::open(preset, &[], 7, Default::default(), Default::default()).unwrap();
    draft.apply(EditOp::Add(BlockKind::Figures), AREA).unwrap();
    draft.apply(EditOp::Replace(reset.clone()), AREA).unwrap();
    assert_eq!(draft.section("chart_tabs"), Some(&json!(["main", "add"])));
    assert!(!draft.is_changed());
    let saved = draft.save(AREA).unwrap();
    assert!(saved.changes.changed.is_empty() && saved.changes.removed.is_empty());
    reset.insert("chart_tabs".into(), json!(["main", "add", "custom"]));
    draft
        .apply(EditOp::Replace(reset), AREA)
        .expect("a genuinely missing tab");
    assert!(draft.is_changed());
}

/// A reset can supply the first explicit table choice before the live table has seeded its lists.
#[test]
fn reset_keeps_the_first_explicit_column_choice() {
    use crate::config::presets::sections::columns::ColumnsSection;

    let empty = ColumnsSection::default();
    let mut orders = empty.clone();
    orders.orders.visible.push("token".into());
    let mut report = empty.clone();
    report.report.visible.push("coin".into());
    let mut order = empty.clone();
    order.report.order.push("coin".into());
    for wanted in [orders, report, order] {
        let preset = file(PresetMode::Manual, "columns", json!(empty));
        let mut reset = preset.sections.clone();
        reset.insert("columns".into(), json!(wanted));
        reset.insert("bars".into(), json!("derive"));
        let mut draft =
            Draft::open(preset, &[], 12, Default::default(), Default::default()).unwrap();
        draft.apply(EditOp::Replace(reset), AREA).unwrap();
        assert!(draft.is_changed());
        assert_eq!(
            draft.sections().changed,
            Sections::from([("columns".into(), json!(wanted))])
        );
        assert!(draft.undo() && !draft.is_changed());
        assert!(draft.redo() && draft.is_changed());
    }
}

/// Resolve combined definitions and overrides against the selected dock without changing history.
#[test]
fn resolving_and_resetting_a_dock_reconciles_only_its_own_rows() {
    use crate::config::presets::sections::bars::{self, BarId};
    for (mode, key, dock) in MODES {
        let mut state = PresetState::default();
        let id = state.active("A", mode);
        let definition = Sections::from([(
            dock.into(),
            json!({
                "engine":"editor","center":{"kind":"panel","name":"Buttons~test"}
            }),
        )]);
        let old = rows();
        state.remember("A", &id, Sections::from([(key.into(), old.clone())]));
        let plan = state.resolved("A", &id, |_| definition.clone());
        let mut expected = old.clone();
        let object = expected.as_object_mut().unwrap();
        object.remove("Buttons");
        object.insert("Buttons~test".into(), json!([]));
        assert_eq!(plan[key], expected);
        let mut merged = definition.clone();
        merged.insert(key.into(), old.clone());
        let result = bars::effective(&merged, mode, None, &|_| false).expect("stored rows");
        assert!(result.stored);
        assert!(result.rows.row(&BarId::Panel("Buttons".into())).is_none());
        assert_eq!(json!(result.rows), expected);

        let previous = serde_json::from_value(old.clone()).unwrap();
        match mode {
            PresetMode::Manual => {
                assert_eq!(state.groups["A"].memory[&id][key], old);
                state.group_mut("A").live_manual.bars = Some(previous);
            }
            PresetMode::Auto => {
                assert_eq!(state.auto_memory[&id][key], old);
                state.live_auto.bars = Some(previous);
            }
        }
        state.reconcile_dock_rows("A", mode, &definition, |_| definition.clone());
        let (memory, live) = match mode {
            PresetMode::Manual => (&state.groups["A"].memory, &state.groups["A"].live_manual),
            PresetMode::Auto => (&state.auto_memory, &state.live_auto),
        };
        assert_eq!(memory[&id][key], expected);
        assert_eq!(json!(live.bars), expected);
    }
}
